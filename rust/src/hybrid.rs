//! Read-only parity with the public Python hashing fallback, not BGE.
//! MD5 is used exclusively to reproduce deterministic feature hashing.
use crate::catalog::{parse_tags, SearchRow, RESULT_COLUMNS};
use crate::config::{Fallible, Settings};
use crate::store::{meta, LexicalArgs};
use md5::{Digest, Md5};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

// Bound actual streamed vector bytes, not resident allocation; no
// whole-vector cache. The independent row/text/wall limits still apply.
pub(crate) const MAX_VECTOR_SCAN_BYTES: usize = 64 * 1024 * 1024;
pub(crate) const MAX_VECTOR_ROWS: usize = 65_536;
pub(crate) fn within_vector_budget(rows: usize, dim: usize) -> bool {
    rows <= MAX_VECTOR_ROWS && rows.saturating_mul(dim).saturating_mul(4) <= MAX_VECTOR_SCAN_BYTES
}
pub(crate) const MAX_TEXT_WORK: usize = 16 * 1024 * 1024;
pub(crate) const VERSION: &str = "python-md5-ascii-lower-l2-v1";
pub(crate) const FORMAT: &str = "f32-le";

pub(crate) fn hash_embed(text: &str, dim: usize) -> Vec<f64> {
    let mut vector = vec![0.0; dim];
    hash_embed_into(text, &mut vector);
    vector
}
pub(crate) fn hash_embed_into(text: &str, vector: &mut [f64]) {
    vector.fill(0.0);
    let dim = vector.len();
    let lower = text.to_lowercase();
    for token in lower
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|s| !s.is_empty())
    {
        let hash = u128::from_be_bytes(Md5::digest(token.as_bytes()).into());
        vector[(hash % dim as u128) as usize] += if (hash >> 8) & 1 == 1 { 1.0 } else { -1.0 };
    }
    let norm = vector.iter().map(|v| v * v).sum::<f64>().sqrt();
    if norm != 0.0 {
        for n in vector {
            *n /= norm;
        }
    }
}

fn verify_vector(blob: &[u8], expected: &[f64]) -> Fallible<()> {
    if blob.len() != expected.len() * 4 {
        return Err("hash embedding dimension or blob format mismatch");
    }
    for (bytes, expected) in blob.chunks_exact(4).zip(expected) {
        let actual = f32::from_le_bytes(bytes.try_into().expect("bounded four-byte chunk"));
        if !actual.is_finite() {
            return Err("nonfinite embedding rejected");
        }
        if actual != *expected as f32 {
            return Err("stored embedding does not reproduce indexed hashing text");
        }
    }
    Ok(())
}

pub(crate) fn check_metadata(db: &Connection, settings: &Settings) -> Fallible<()> {
    if meta(db, "embed_backend")?.as_deref() != Some("hashing") {
        return Err("hybrid retrieval requires explicitly proven hashing backend; BGE/fastembed and legacy snapshots are unsupported");
    }
    let dim = settings.dim.to_string();
    for (key, value) in [
        ("embed_model", settings.model.as_str()),
        ("embed_dim", dim.as_str()),
        ("embed_version", VERSION),
        ("embed_format", FORMAT),
    ] {
        if meta(db, key)?.as_deref() != Some(value) {
            return Err(
                "hybrid snapshot embedding provenance, model, dimension or format not proven",
            );
        }
    }
    Ok(())
}

/// Do not trust metadata alone: every stored vector must reproduce the actual
/// Python hash embedding of its indexed text after float32 rounding. This
/// rejects mixed backends, stale vectors, corrupt/NaN values and wrong order.
pub fn admit_hashing(db: &Connection, settings: &Settings) -> Fallible<()> {
    check_metadata(db, settings)?;
    let start = Instant::now();
    let mut work = 0usize;
    let mut expected = vec![0.0; settings.dim];
    let mut text_work = 0usize;
    let mut stmt = db
        .prepare("SELECT text,embedding,license,tags FROM chunks ORDER BY rowid")
        .map_err(|_| "embedding schema unavailable")?;
    let mut rows = stmt.query([]).map_err(|_| "embedding admission failed")?;
    while let Some(row) = rows
        .next()
        .map_err(|_| "embedding admission query failed or exceeded budget")?
    {
        let text = row
            .get_ref(0)
            .map_err(|_| "invalid indexed embedding text")?
            .as_str()
            .map_err(|_| "invalid indexed embedding text")?;
        let blob = row
            .get_ref(1)
            .map_err(|_| "missing or malformed embedding")?
            .as_blob()
            .map_err(|_| "missing or malformed embedding")?;
        let license: Option<String> = row.get(2).map_err(|_| "malformed result license")?;
        let tags: Option<String> = row.get(3).map_err(|_| "malformed result tags")?;
        parse_tags(tags.as_deref(), license.as_deref())?;
        work = work.saturating_add(1);
        text_work = text_work.saturating_add(text.len());
        if !within_vector_budget(work, settings.dim)
            || text_work > MAX_TEXT_WORK
            || start.elapsed() > Duration::from_secs(2)
        {
            return Err("hash embedding admission exceeds work budget");
        }
        hash_embed_into(text, &mut expected);
        verify_vector(blob, &expected)?;
    }
    Ok(())
}

fn cosine_blob(query: &[f64], query_norm: f64, blob: &[u8]) -> Fallible<f64> {
    if blob.len() != query.len() * 4 {
        return Err("hash embedding dimension or blob format mismatch");
    }
    let mut dot = 0.0;
    let mut b_norm = 0.0;
    for (a, bytes) in query.iter().zip(blob.chunks_exact(4)) {
        let v = f32::from_le_bytes(bytes.try_into().expect("bounded four-byte chunk"));
        if !v.is_finite() {
            return Err("nonfinite embedding rejected");
        }
        let b = f64::from(v);
        dot += a * b;
        b_norm += b * b;
    }
    let b_norm = b_norm.sqrt();
    Ok(dot / (query_norm * if b_norm == 0.0 { 1.0 } else { b_norm }))
}

fn path_boost(path: &str, source: &str) -> f64 {
    if path.contains("knowledge/") || source.starts_with("wwn-knowledge") {
        0.15
    } else if path.contains("docs/agent-rules/")
        || path.ends_with(".mdc")
        || path.contains("AGENTS.md")
    {
        0.12
    } else if path.starts_with("docs/") && matches!(source, "wawona" | "wawona-git") {
        0.08
    } else {
        0.0
    }
}

fn rank(
    db: &Connection,
    settings: &Settings,
    args: &LexicalArgs,
    pattern: &str,
) -> Fallible<Vec<(String, f64)>> {
    let started = Instant::now();
    let pool = (args.top_k * 6).max(40) as usize;
    let mut fts = Vec::<String>::new();
    if !pattern.is_empty() {
        let mut stmt=db.prepare("SELECT chunk_id,bm25(chunks_fts) AS rank FROM chunks_fts WHERE chunks_fts MATCH ?1 ORDER BY rank,rowid LIMIT ?2").map_err(|_|"hybrid FTS query unavailable")?;
        let mut rows = stmt
            .query(rusqlite::params![pattern, pool as u32])
            .map_err(|_| "hybrid FTS query failed")?;
        while let Some(row) = rows
            .next()
            .map_err(|_| "hybrid FTS query exceeded budget")?
        {
            fts.push(row.get(0).map_err(|_| "invalid FTS identifier")?);
        }
    }
    let query = hash_embed(&args.query, settings.dim);
    let query_norm = query.iter().map(|v| v * v).sum::<f64>().sqrt();
    let query_norm = if query_norm == 0.0 { 1.0 } else { query_norm };
    // Bounded top-pool, no whole-vector cache. Stable tie order mirrors
    // Python's brute-force scan in rowid order (its SQL order is implicit).
    let mut vec_rank: Vec<(String, f64, u64)> = Vec::with_capacity(pool + 1);
    let mut stmt = db
        .prepare("SELECT chunk_id,embedding FROM chunks ORDER BY rowid")
        .map_err(|_| "hybrid vector query unavailable")?;
    let mut rows = stmt.query([]).map_err(|_| "hybrid vector query failed")?;
    let mut ordinal = 0u64;
    while let Some(row) = rows
        .next()
        .map_err(|_| "hybrid vector query exceeded budget")?
    {
        ordinal += 1;
        if !within_vector_budget(ordinal as usize, settings.dim)
            || started.elapsed() > Duration::from_secs(2)
        {
            return Err("hybrid vector query exceeds work budget");
        }
        let id = row
            .get_ref(0)
            .map_err(|_| "invalid vector identifier")?
            .as_str()
            .map_err(|_| "invalid vector identifier")?;
        let blob = row
            .get_ref(1)
            .map_err(|_| "invalid stored embedding")?
            .as_blob()
            .map_err(|_| "invalid stored embedding")?;
        let score = -cosine_blob(&query, query_norm, blob)?;
        let at = vec_rank.partition_point(|(_, s, o)| *s < score || (*s == score && *o < ordinal));
        if at < pool {
            vec_rank.insert(at, (id.to_owned(), score, ordinal));
            if vec_rank.len() > pool {
                vec_rank.pop();
            }
        }
    }

    // RRF k=60; preserve first insertion order for fused-score ties.
    let mut scores: Vec<(String, f64)> = Vec::new();
    let mut index = BTreeMap::new();
    for ranking in [fts, vec_rank.into_iter().map(|r| r.0).collect()] {
        for (rank, id) in ranking.into_iter().enumerate() {
            let score = 1.0 / (61.0 + rank as f64);
            if let Some(&at) = index.get(&id) {
                let at: usize = at;
                scores[at].1 += score;
            } else {
                index.insert(id.clone(), scores.len());
                scores.push((id, score));
            }
        }
    }
    scores.sort_by(|a, b| b.1.total_cmp(&a.1));
    Ok(scores)
}

fn format_ranked(
    db: &Connection,
    args: &LexicalArgs,
    scores: &[(String, f64)],
) -> Fallible<Vec<(Value, f64)>> {
    let mut results = Vec::<(Value, f64)>::new();
    let mut stmt = db
        .prepare(&format!(
            "SELECT {RESULT_COLUMNS} FROM chunks WHERE chunk_id=?1 COLLATE BINARY"
        ))
        .map_err(|_| "hybrid result schema unavailable")?;
    for (id, score) in scores {
        let row = stmt
            .query_row([id], SearchRow::read)
            .map_err(|_| "hybrid result row invalid")?;
        if args.kind.as_ref().is_some_and(|v| *v != row.kind)
            || args.project.as_ref().is_some_and(|v| *v != row.project)
            || args
                .lang
                .as_ref()
                .is_some_and(|v| Some(v) != row.lang.as_ref())
        {
            continue;
        }
        let score = score + path_boost(&row.path, &row.source);
        results.push((row.format(score)?, score));
        if results.len() >= args.top_k as usize * 2 {
            break;
        }
    }
    results.sort_by(|a, b| b.1.total_cmp(&a.1));
    results.truncate(args.top_k as usize);
    Ok(results)
}
pub fn search(
    db: &Connection,
    settings: &Settings,
    args: LexicalArgs,
    pattern: &str,
) -> Fallible<Value> {
    let scores = rank(db, settings, &args, pattern)?;
    Ok(json!(format_ranked(db, &args, &scores)?
        .into_iter()
        .map(|r| r.0)
        .collect::<Vec<_>>()))
}

/// Matches the public get_architecture project order and per-project pool;
/// all branches have the same query and pool, so rank once, not nine times.
/// Final sorting uses unrounded scores, not the formatted 4-decimal value.
pub fn architecture(
    db: &Connection,
    settings: &Settings,
    mut args: LexicalArgs,
    pattern: &str,
) -> Fallible<Value> {
    const PROJECTS: [&str; 9] = [
        "wawona",
        "ios-shell",
        "weston",
        "iland",
        "waypipe",
        "coreutils",
        "niri",
        "kmscube",
        "ssh",
    ];
    let limit = args.top_k as usize;
    args.top_k = ((args.top_k + 4) / 5).max(2);
    args.kind = Some("docs".into());
    let scores = rank(db, settings, &args, pattern)?;
    let mut combined = Vec::<(Value, f64)>::new();
    let mut seen = std::collections::BTreeSet::new();
    for project in PROJECTS {
        args.project = Some(project.into());
        for (value, score) in format_ranked(db, &args, &scores)? {
            let citation = value["citation"]
                .as_str()
                .ok_or("missing result citation")?;
            if seen.insert(citation.to_owned()) {
                combined.push((value, score));
            }
        }
    }
    combined.sort_by(|a, b| b.1.total_cmp(&a.1));
    Ok(json!(combined
        .into_iter()
        .take(limit)
        .map(|r| r.0)
        .collect::<Vec<_>>()))
}

#[cfg(test)]
mod budget_tests {
    use super::*;
    #[test]
    fn vector_budget_bounds_rows_and_actual_scan_bytes() {
        assert!(within_vector_budget(30_240, 384));
        assert!(within_vector_budget(MAX_VECTOR_SCAN_BYTES / (384 * 4), 384));
        assert!(!within_vector_budget(
            MAX_VECTOR_SCAN_BYTES / (384 * 4) + 1,
            384
        ));
        assert!(!within_vector_budget(MAX_VECTOR_ROWS + 1, 1));
        assert!(!within_vector_budget(usize::MAX, 4096));
    }
}
