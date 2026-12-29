use crate::config::{self, Corpus, Fallible, Settings, MAX_FILE};
use rusqlite::{limits::Limit, Connection, OpenFlags, OptionalExtension};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const MAX_DB_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const MAX_GROUPS: usize = 256;
const MAX_META: usize = 32_768;

pub enum Store {
    Missing,
    Invalid(&'static str),
    Open(Connection),
}

/// SQLite immutable URIs are only for an operator-selected sealed snapshot;
/// never point this candidate at a live writer. Encode every URI delimiter
/// from filesystem paths instead of accepting URI options from input.
fn snapshot_uri(path: &Path) -> Fallible<String> {
    let path = path.to_str().ok_or("dataset path is not UTF-8")?;
    let mut out = String::from("file:");
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"/:._-~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out.push_str("?mode=ro&immutable=1");
    Ok(out)
}

fn sidecars_absent(path: &Path) -> Fallible<()> {
    let name = path.file_name().ok_or("invalid dataset path")?;
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut other = name.to_os_string();
        other.push(suffix);
        match fs::symlink_metadata(path.with_file_name(other)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Err("dataset must be a sealed snapshot without SQLite sidecars"),
        }
    }
    Ok(())
}

fn set_budget(db: &mut Connection) -> Fallible<()> {
    let start = Instant::now();
    let mut checks = 0usize;
    db.progress_handler(
        1_000,
        Some(move || {
            checks += 1;
            checks > 4_000 || start.elapsed() > Duration::from_secs(2)
        }),
    )
    .map_err(|_| "could not establish query budget")
}

fn open_snapshot(path: &Path) -> Fallible<Connection> {
    let meta = fs::symlink_metadata(path).map_err(|_| "dataset missing or unreadable")?;
    if !meta.is_file() || meta.file_type().is_symlink() || meta.len() > MAX_DB_BYTES {
        return Err("dataset must be a bounded regular SQLite snapshot");
    }
    sidecars_absent(path)?;
    let path: PathBuf = fs::canonicalize(path).map_err(|_| "dataset path unavailable")?;
    sidecars_absent(&path)?;
    let mut db = Connection::open_with_flags(
        snapshot_uri(&path)?,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(|_| "could not open read-only snapshot")?;
    set_budget(&mut db)?;
    db.set_db_config(rusqlite::config::DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)
        .map_err(|_| "could not enable defensive SQLite settings")?;
    db.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF; PRAGMA temp_store=MEMORY;")
        .map_err(|_| "could not enable read-only settings")?;
    db.set_limit(Limit::SQLITE_LIMIT_LENGTH, 1_048_576)
        .map_err(|_| "could not bound SQL values")?;
    db.set_limit(Limit::SQLITE_LIMIT_SQL_LENGTH, 16_384)
        .map_err(|_| "could not bound SQL")?;
    db.set_limit(Limit::SQLITE_LIMIT_ATTACHED, 0)
        .map_err(|_| "could not disable attachments")?;
    for table in ["chunks", "meta"] {
        let kind: Option<String> = db
            .query_row(
                "SELECT type FROM sqlite_schema WHERE name=?1",
                [table],
                |r| r.get(0),
            )
            .optional()
            .map_err(|_| "invalid SQLite snapshot")?;
        if kind.as_deref() != Some("table") {
            return Err("required SQLite table missing or invalid");
        }
    }
    // Prepare exact public Python schema fields; missing columns fail
    // closed before the server claims a usable dataset.
    db.prepare(
        "SELECT chunk_id,project,source,path,kind,start_line,end_line,url,text FROM chunks LIMIT 0",
    )
    .map_err(|_| "incompatible chunks schema")?;
    db.prepare("SELECT key,value FROM meta LIMIT 0")
        .map_err(|_| "incompatible meta schema")?;
    Ok(db)
}

impl Store {
    pub fn open(settings: &Settings) -> Self {
        match fs::symlink_metadata(&settings.db) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::Missing,
            _ => match open_snapshot(&settings.db) {
                Ok(db) => Self::Open(db),
                Err(e) => Self::Invalid(e),
            },
        }
    }

    fn connection(&mut self) -> Fallible<&mut Connection> {
        match self {
            Self::Missing => Err("dataset missing; supply a sealed snapshot"),
            Self::Invalid(e) => Err(e),
            Self::Open(db) => {
                set_budget(db)?;
                Ok(db)
            }
        }
    }

    pub fn list_projects(&mut self) -> Fallible<Value> {
        let db = self.connection()?;
        let counts = grouped_counts(
            db,
            "SELECT project, COUNT(*) FROM chunks GROUP BY project ORDER BY project LIMIT 257",
        )?;
        Ok(json!(counts
            .into_iter()
            .map(|(project, chunks)| json!({"project":project,"chunks":chunks}))
            .collect::<Vec<_>>()))
    }

    pub fn status(&mut self, settings: &Settings) -> Value {
        let base = json!({"transport":"stdio", "read_only":true, "indexing_supported":false,
                          "embed_backend":"not-implemented", "vector_backend":"not-implemented",
                          "model":settings.model,"embed_dim":settings.dim});
        let db = match self.connection() {
            Ok(db) => db,
            Err(reason) => {
                let state = if matches!(self, Self::Missing) {
                    "missing"
                } else {
                    "invalid"
                };
                return merge(base, json!({"state":state,"error":reason}));
            }
        };
        match stats(db) {
            Ok(value) => merge(base, value),
            Err(reason) => merge(base, json!({"state":"invalid","error":reason})),
        }
    }

    pub fn read_document(
        &mut self,
        corpus: &Corpus,
        reference: &str,
        start: Option<u32>,
        end: Option<u32>,
    ) -> Fallible<Value> {
        if reference.is_empty() || reference.len() > 1152 {
            return Err("invalid document reference");
        }
        if start == Some(0) || end == Some(0) || matches!((start,end),(Some(a),Some(b)) if a>b) {
            return Err("invalid document line range");
        }
        let db = self.connection()?;
        if let Some((name, rel)) = reference.split_once('/') {
            let source = corpus.enabled_source(name)?;
            if !config::safe_relative(rel) {
                return Err("invalid document reference");
            }
            // Restrict the file read to a source/path actually present in
            // the selected index. This avoids exposing unindexed files,
            // even when an operator has authorized a broad source root.
            let indexed: i64 = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM chunks WHERE source=?1 AND path=?2 AND project=?3)",
                rusqlite::params![name,rel,source.project], |r| r.get(0)
            ).map_err(|_| "index lookup failed or exceeded query budget")?;
            if indexed != 1 {
                return Err("document is not present in the selected index");
            }
            let text = config::read_rooted(&source.root, rel)?;
            let lines: Vec<_> = text.lines().collect();
            let first = start.unwrap_or(1) as usize;
            let last = end
                .map(|n| n as usize)
                .unwrap_or(lines.len())
                .min(lines.len());
            if first > last {
                return Err("document line range is empty or outside file");
            }
            Ok(
                json!({"path":rel,"source":source.name,"lines":[first,last],"text":lines[first-1..last].join("\n")}),
            )
        } else {
            if start.is_some() || end.is_some() {
                return Err("line ranges require source/relative/path");
            }
            // Chunk IDs are opaque identifiers, never filesystem paths.
            if !config::valid_name(reference) {
                return Err("invalid chunk identifier");
            }
            let mut query = db.prepare(
                "SELECT source,project,path,start_line,end_line,url,text FROM chunks WHERE chunk_id=?1 LIMIT 1"
            ).map_err(|_| "index lookup failed")?;
            let row = query
                .query_row([reference], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, u32>(3)?,
                        r.get::<_, u32>(4)?,
                        r.get::<_, Option<String>>(5)?,
                        r.get::<_, String>(6)?,
                    ))
                })
                .optional()
                .map_err(|_| "invalid chunk or query budget exceeded")?
                .ok_or("chunk not found")?;
            let source = corpus.enabled_source(&row.0)?;
            if source.project != row.1
                || !config::safe_relative(&row.2)
                || row.3 == 0
                || row.4 < row.3
                || row.6.len() as u64 > MAX_FILE
                || row.5.as_ref().is_some_and(|u| u.len() > 2048)
            {
                return Err("chunk provenance or size is invalid");
            }
            Ok(json!({"path":row.2,"project":row.1,"lines":[row.3,row.4],"url":row.5,"text":row.6}))
        }
    }
}

fn merge(mut a: Value, b: Value) -> Value {
    if let (Some(a), Some(b)) = (a.as_object_mut(), b.as_object()) {
        for (k, v) in b {
            a.insert(k.clone(), v.clone());
        }
    }
    a
}

fn grouped_counts(db: &Connection, sql: &str) -> Fallible<BTreeMap<String, u64>> {
    let mut stmt = db
        .prepare(sql)
        .map_err(|_| "index statistics unavailable")?;
    let mut rows = stmt.query([]).map_err(|_| "index statistics unavailable")?;
    let mut map = BTreeMap::new();
    while let Some(row) = rows
        .next()
        .map_err(|_| "index statistics exceeded query budget")?
    {
        let key: String = row.get(0).map_err(|_| "invalid statistics key")?;
        let count: i64 = row.get(1).map_err(|_| "invalid statistics count")?;
        let count = u64::try_from(count).map_err(|_| "invalid statistics count")?;
        if !config::valid_name(&key) || map.len() >= MAX_GROUPS {
            return Err("index statistics exceed limits");
        }
        map.insert(key, count);
    }
    Ok(map)
}

fn meta(db: &Connection, key: &str) -> Fallible<Option<String>> {
    let value: Option<String> = db
        .query_row("SELECT value FROM meta WHERE key=?1 LIMIT 1", [key], |r| {
            r.get(0)
        })
        .optional()
        .map_err(|_| "index metadata unavailable or invalid")?;
    if value.as_ref().is_some_and(|v| v.len() > MAX_META) {
        return Err("index metadata exceeds limit");
    }
    Ok(value)
}

fn stats(db: &Connection) -> Fallible<Value> {
    let chunks: i64 = db
        .query_row("SELECT COUNT(*) FROM chunks", [], |r| r.get(0))
        .map_err(|_| "index statistics unavailable or query budget exceeded")?;
    let chunks = u64::try_from(chunks).map_err(|_| "invalid statistics count")?;
    let kinds = grouped_counts(
        db,
        "SELECT kind,COUNT(*) FROM chunks GROUP BY kind ORDER BY kind LIMIT 257",
    )?;
    let projects = grouped_counts(
        db,
        "SELECT project,COUNT(*) FROM chunks GROUP BY project ORDER BY project LIMIT 257",
    )?;
    let source_shas: Value = match meta(db, "source_shas")? {
        None => json!({}),
        Some(v) => serde_json::from_str(&v).map_err(|_| "invalid source provenance metadata")?,
    };
    if !source_shas.is_object() {
        return Err("invalid source provenance metadata");
    }
    Ok(
        json!({"state":if chunks == 0 {"empty"} else {"readable"}, "chunks":chunks,
              "by_kind":kinds,"by_project":projects,"last_indexed":meta(db,"last_indexed")?,
              "source_shas":source_shas}),
    )
}
