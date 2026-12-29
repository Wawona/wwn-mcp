use crate::config::{self, Corpus, Fallible, Settings, MAX_FILE};
use rusqlite::{functions::FunctionFlags, limits::Limit, Connection, OpenFlags, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const MAX_DB_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const MAX_GROUPS: usize = 256;
const MAX_META: usize = 32_768;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LexicalArgs {
    pub(crate) query: String,
    pub(crate) kind: Option<String>,
    pub(crate) project: Option<String>,
    pub(crate) lang: Option<String>,
    #[serde(default = "default_top_k")]
    pub(crate) top_k: u32,
}
fn default_top_k() -> u32 {
    8
}

// Public Python Store._fts_search tokenization: [A-Za-z0-9_]+,
// quotes each token and joins with OR; no FTS syntax from caller input.
pub(crate) fn lexical_match(query: &str) -> Fallible<String> {
    if query.len() > 4096 {
        return Err("search query exceeds limit");
    }
    let tokens: Vec<_> = query
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|s| !s.is_empty())
        .collect();
    if tokens.len() > 128 {
        return Err("search token count exceeds limit");
    }
    Ok(tokens
        .iter()
        .map(|s| format!("\"{s}\""))
        .collect::<Vec<_>>()
        .join(" OR "))
}

#[derive(Default)]
pub(crate) struct Admission {
    fts: bool,
    hashing: bool,
}

pub enum Store {
    Missing,
    Invalid(&'static str),
    Open(Connection, SnapshotIdentity, Admission),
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

pub(crate) struct SnapshotIdentity {
    path: PathBuf,
    metadata: fs::Metadata,
}
impl SnapshotIdentity {
    fn capture(path: &Path) -> Fallible<Self> {
        let metadata = fs::symlink_metadata(path).map_err(|_| "dataset missing or unreadable")?;
        if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() > MAX_DB_BYTES
        {
            return Err("dataset must be a bounded regular SQLite snapshot");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if metadata.nlink() != 1 {
                return Err("dataset snapshot must have exactly one hard link");
            }
        }
        sidecars_absent(path)?;
        Ok(Self {
            path: path.to_owned(),
            metadata,
        })
    }
    fn verify(&self) -> Fallible<()> {
        let current = Self::capture(&self.path)?;
        let a = &self.metadata;
        let b = &current.metadata;
        if a.len() != b.len() || a.modified().ok() != b.modified().ok() {
            return Err("dataset snapshot changed since admission");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if (a.dev(), a.ino(), a.ctime(), a.ctime_nsec())
                != (b.dev(), b.ino(), b.ctime(), b.ctime_nsec())
            {
                return Err("dataset snapshot changed since admission");
            }
        }
        Ok(())
    }
}

// A single predicate, used before any operation discloses a row or aggregate.
// Explicit binary equality and typed reads prevent SQLite coercions authorizing
// a malformed row. The manifest is the sole authority, not index metadata.
const VISIBLE: &str =
    "wwn_visible(chunk_id,source,project,path,kind,start_line,end_line,url,text,title,lang)=1";
fn install_visibility(db: &Connection, corpus: &Corpus) -> Fallible<()> {
    let allowed: BTreeMap<_, _> = corpus
        .sources
        .values()
        .filter(|s| s.enabled)
        .map(|s| (s.name.clone(), s.project.clone()))
        .collect();
    db.create_scalar_function(
        "wwn_visible",
        11,
        FunctionFlags::SQLITE_UTF8
            | FunctionFlags::SQLITE_DETERMINISTIC
            | FunctionFlags::SQLITE_DIRECTONLY,
        move |ctx| {
            let valid = (|| {
                let id = ctx.get_raw(0).as_str().ok()?;
                let source = ctx.get_raw(1).as_str().ok()?;
                let project = ctx.get_raw(2).as_str().ok()?;
                let path = ctx.get_raw(3).as_str().ok()?;
                let kind = ctx.get_raw(4).as_str().ok()?;
                let start = ctx.get::<u32>(5).ok()?;
                let end = ctx.get::<u32>(6).ok()?;
                let url = ctx.get_raw(7).as_str_or_null().ok()?;
                let text = ctx.get_raw(8).as_str().ok()?;
                let title = ctx.get_raw(9).as_str().ok()?;
                let lang = ctx.get_raw(10).as_str_or_null().ok()?;
                Some(
                    config::valid_name(id)
                        && allowed.get(source).map(String::as_str) == Some(project)
                        && config::safe_relative(path)
                        && matches!(kind, "docs" | "code" | "protocol" | "patch" | "text")
                        && start > 0
                        && end >= start
                        && url.as_ref().is_none_or(|u| u.len() <= 2048)
                        && text.len() as u64 <= MAX_FILE
                        && !title.is_empty()
                        && title.len() <= 1024
                        && lang.as_ref().is_none_or(|v| config::valid_name(v)),
                )
            })()
            .unwrap_or(false);
            Ok(i64::from(valid))
        },
    )
    .map_err(|_| "could not install manifest visibility guard")
}

fn open_snapshot(path: &Path, corpus: &Corpus) -> Fallible<(Connection, SnapshotIdentity)> {
    let identity = SnapshotIdentity::capture(path)?;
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
        "SELECT chunk_id,project,source,path,kind,start_line,end_line,url,text,title,lang FROM chunks LIMIT 0",
    )
    .map_err(|_| "incompatible chunks schema")?;
    db.prepare("SELECT key,value FROM meta LIMIT 0")
        .map_err(|_| "incompatible meta schema")?;
    // Every public chunk id is unique. Reject an incompatible schema that
    // could otherwise select an arbitrary duplicate or inflate counts.
    let unique: i64 = db.query_row(
        r#"SELECT EXISTS(SELECT 1 FROM pragma_index_list('chunks') i WHERE i."unique"=1 AND i.partial=0 AND (SELECT count(*) FROM pragma_index_xinfo(i.name) WHERE key=1)=1 AND EXISTS(SELECT 1 FROM pragma_index_xinfo(i.name) WHERE key=1 AND name='chunk_id' AND coll='BINARY'))"#,
        [], |r|r.get(0)).map_err(|_| "incompatible chunk uniqueness schema")?;
    if unique != 1 {
        return Err("chunk identifiers require a unique binary index");
    }
    install_visibility(&db, corpus)?;
    identity.verify()?;
    Ok((db, identity))
}

/// Writer admission uses the exact same immutable reader and proofs before
/// publication, so it cannot seal a database the candidate would refuse.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn verify_candidate(path: &Path, settings: &Settings, corpus: &Corpus) -> Fallible<()> {
    let (mut db, identity) = open_snapshot(path, corpus)?;
    set_budget(&mut db)?;
    verify_fts(&db)?;
    set_budget(&mut db)?;
    crate::hybrid::admit_hashing(&db, settings)?;
    identity.verify()?;
    Ok(())
}

impl Store {
    pub fn open(settings: &Settings, corpus: &Corpus) -> Self {
        match fs::symlink_metadata(&settings.db) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::Missing,
            _ => match open_snapshot(&settings.db, corpus) {
                Ok((db, identity)) => Self::Open(db, identity, Admission::default()),
                Err(e) => Self::Invalid(e),
            },
        }
    }

    fn connection(&mut self) -> Fallible<&mut Connection> {
        match self {
            Self::Missing => Err("dataset missing; supply a sealed snapshot"),
            Self::Invalid(e) => Err(e),
            Self::Open(db, identity, _) => {
                identity.verify()?;
                set_budget(db)?;
                Ok(db)
            }
        }
    }

    fn admitted_fts(&mut self) -> Fallible<&mut Connection> {
        match self {
            Self::Open(db, identity, admission) => {
                identity.verify()?;
                set_budget(db)?;
                if !admission.fts {
                    verify_fts(db)?;
                    identity.verify()?;
                    admission.fts = true;
                }
                Ok(db)
            }
            _ => self.connection(),
        }
    }

    pub fn search_hybrid(&mut self, settings: &Settings, args: LexicalArgs) -> Fallible<Value> {
        self.hybrid_query(settings, args, false)
    }

    pub fn search_architecture(
        &mut self,
        settings: &Settings,
        args: LexicalArgs,
    ) -> Fallible<Value> {
        self.hybrid_query(settings, args, true)
    }

    fn hybrid_query(
        &mut self,
        settings: &Settings,
        args: LexicalArgs,
        architecture: bool,
    ) -> Fallible<Value> {
        validate_search(&args)?;
        let pattern = lexical_match(&args.query)?;
        crate::hybrid::check_metadata(self.connection()?, settings)?;
        self.admitted_fts()?;
        match self {
            Self::Open(db, identity, admission) => {
                if !admission.hashing {
                    set_budget(db)?;
                    crate::hybrid::admit_hashing(db, settings)?;
                    identity.verify()?;
                    admission.hashing = true;
                }
                set_budget(db)?;
                let result = if architecture {
                    crate::hybrid::architecture(db, settings, args, &pattern)?
                } else {
                    crate::hybrid::search(db, settings, args, &pattern)?
                };
                identity.verify()?;
                Ok(result)
            }
            _ => Err("dataset unavailable"),
        }
    }

    pub fn list_protocols(
        &mut self,
        family: Option<String>,
        stability: Option<String>,
    ) -> Fallible<Value> {
        crate::catalog::list_protocols(self.connection()?, family, stability, VISIBLE)
    }
    pub fn get_protocol(&mut self, name: &str) -> Fallible<Value> {
        crate::catalog::get_protocol(self.connection()?, name, VISIBLE)
    }

    pub fn list_projects(&mut self) -> Fallible<Value> {
        let db = self.connection()?;
        let counts = grouped_counts(
            db,
            &format!("SELECT project, COUNT(*) FROM chunks WHERE {VISIBLE} GROUP BY project COLLATE BINARY ORDER BY project COLLATE BINARY LIMIT 257"),
        )?;
        Ok(json!(counts
            .into_iter()
            .map(|(project, chunks)| json!({"project":project,"chunks":chunks}))
            .collect::<Vec<_>>()))
    }

    pub fn status(&mut self, settings: &Settings, corpus: &Corpus) -> Value {
        let hashing_admitted = matches!(self, Self::Open(_,_,admission) if admission.hashing);
        let base = json!({"transport":"stdio", "read_only":true, "indexing_supported":false, "local_index_cli_supported":cfg!(any(target_os="macos",target_os="linux")),
                          "embed_backend":if hashing_admitted {"hashing"} else {"not-admitted"}, "vector_backend":if hashing_admitted {"bruteforce"} else {"not-admitted"},
                          "lexical_backend":"fts5-requires-authorized-consistent-snapshot", "hybrid_search_supported":hashing_admitted,
                          "model":Value::Null, "requested_model_metadata":settings.model, "requested_embed_dim":settings.dim,
                          "embed_dim":if hashing_admitted {json!(settings.dim)} else {Value::Null},
                          "admitted_embedding":if hashing_admitted {json!({"backend":"hashing", "algorithm":crate::hybrid::VERSION, "format":crate::hybrid::FORMAT, "model_metadata":settings.model, "dimension":settings.dim})} else {Value::Null}});
        let db = match self.connection() {
            Ok(db) => db,
            Err(reason) => {
                let state = if matches!(self, Self::Missing) {
                    "missing"
                } else {
                    "invalid"
                };
                return merge(
                    base,
                    json!({"state":state,"error":reason,"hybrid_search_supported":false,"embed_backend":"not-admitted","vector_backend":"not-admitted","embed_dim":Value::Null,"admitted_embedding":Value::Null,"hybrid_state":"unavailable"}),
                );
            }
        };
        let hybrid_state = if hashing_admitted {
            "admitted-hashing"
        } else if crate::hybrid::check_metadata(db, settings).is_ok() {
            "pending-vector-admission"
        } else {
            "unsupported-or-unproven-embedding"
        };
        let base = merge(base, json!({"hybrid_state":hybrid_state}));
        match stats(db, corpus) {
            Ok(value) => merge(base, value),
            Err(reason) => merge(
                base,
                json!({"state":"invalid","error":reason,"hybrid_search_supported":false,"embed_backend":"not-admitted","vector_backend":"not-admitted","embed_dim":Value::Null,"admitted_embedding":Value::Null,"hybrid_state":"unavailable"}),
            ),
        }
    }

    /// Deliberately separate from the public hybrid APIs. Do not expose
    /// BM25 scores from mixed/invalid/duplicate FTS rows: document-frequency
    /// statistics are global and can indirectly disclose excluded content.
    pub fn search_lexical(&mut self, args: LexicalArgs) -> Fallible<Value> {
        validate_search(&args)?;
        let pattern = lexical_match(&args.query)?;
        let db = self.admitted_fts()?;
        if pattern.is_empty() {
            return Ok(json!([]));
        }
        let mut stmt = db.prepare(
            "SELECT c.chunk_id,c.project,c.source,c.path,c.kind,c.lang,c.title,c.text,c.start_line,c.end_line,c.url,bm25(chunks_fts) AS rank FROM chunks_fts JOIN chunks c ON c.chunk_id=chunks_fts.chunk_id COLLATE BINARY WHERE chunks_fts MATCH ?1 AND (?2 IS NULL OR c.kind=?2 COLLATE BINARY) AND (?3 IS NULL OR c.project=?3 COLLATE BINARY) AND (?4 IS NULL OR c.lang=?4 COLLATE BINARY) ORDER BY rank,c.chunk_id COLLATE BINARY LIMIT ?5"
        ).map_err(|_|"FTS query unavailable")?;
        let mut rows = stmt
            .query(rusqlite::params![
                pattern,
                args.kind,
                args.project,
                args.lang,
                args.top_k
            ])
            .map_err(|_| "FTS query failed")?;
        let mut result = Vec::new();
        while let Some(row) = rows
            .next()
            .map_err(|_| "FTS query failed or exceeded budget")?
        {
            let id: String = row.get(0).map_err(|_| "invalid FTS row")?;
            let project: String = row.get(1).map_err(|_| "invalid FTS row")?;
            let source: String = row.get(2).map_err(|_| "invalid FTS row")?;
            let path: String = row.get(3).map_err(|_| "invalid FTS row")?;
            let kind: String = row.get(4).map_err(|_| "invalid FTS row")?;
            let lang: Option<String> = row.get(5).map_err(|_| "invalid FTS row")?;
            let title: String = row.get(6).map_err(|_| "invalid FTS row")?;
            let text: String = row.get(7).map_err(|_| "invalid FTS row")?;
            let start: u32 = row.get(8).map_err(|_| "invalid FTS row")?;
            let end: u32 = row.get(9).map_err(|_| "invalid FTS row")?;
            let url: Option<String> = row.get(10).map_err(|_| "invalid FTS row")?;
            let rank: f64 = row.get(11).map_err(|_| "invalid FTS rank")?;
            if !rank.is_finite() {
                return Err("invalid FTS rank");
            }
            let snippet: String = text.chars().take(1200).collect();
            result.push(json!({"chunk_id":id,"project":project,"source":source,"path":path,"kind":kind,"lang":lang,
                "title":title,"snippet":snippet,"lines":[start,end],"url":url,"bm25":rank}));
        }
        Ok(json!(result))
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
            if matches!(source.kind, config::SourceKind::Git) && source.public {
                return Err("pinned bare Git source: read indexed chunk ID, not mirror files");
            }
            if !config::safe_relative(rel) {
                return Err("invalid document reference");
            }
            // Restrict the file read to a source/path actually present in
            // the selected index. This avoids exposing unindexed files,
            // even when an operator has authorized a broad source root.
            let indexed: i64 = db.query_row(
                &format!("SELECT EXISTS(SELECT 1 FROM chunks WHERE source=?1 COLLATE BINARY AND path=?2 COLLATE BINARY AND project=?3 COLLATE BINARY AND {VISIBLE})"),
                rusqlite::params![name,rel,source.project], |r| r.get(0)
            ).map_err(|_| "index lookup failed or exceeded query budget")?;
            if indexed != 1 {
                return Err("document is not present in the selected index");
            }
            let text = config::read_rooted(source, rel)?;
            let lines: Vec<_> = text.lines().collect();
            let first = start.unwrap_or(1) as usize;
            let last = end
                .map(|n| n as usize)
                .unwrap_or(lines.len())
                .min(lines.len());
            if first > last {
                return Err("document line range is empty or outside file");
            }
            // The sealed file may contain changed/unindexed material. Only
            // return lines corroborated exactly by an authorized indexed chunk.
            // Transformed HTML/XML or truncated chunks can instead be read by id.
            let mut verified = vec![false; last - first + 1];
            let mut stmt = db.prepare(&format!("SELECT start_line,end_line,text FROM chunks WHERE source=?1 COLLATE BINARY AND path=?2 COLLATE BINARY AND project=?3 COLLATE BINARY AND {VISIBLE} AND start_line<=?4 AND end_line>=?5"))
                .map_err(|_|"index line verification unavailable")?;
            let mut rows = stmt
                .query(rusqlite::params![
                    name,
                    rel,
                    source.project,
                    last as u32,
                    first as u32
                ])
                .map_err(|_| "index line verification failed")?;
            while let Some(row) = rows
                .next()
                .map_err(|_| "index line verification exceeded budget")?
            {
                let begin = row.get::<_, u32>(0).map_err(|_| "invalid indexed line")? as usize;
                let end = row.get::<_, u32>(1).map_err(|_| "invalid indexed line")? as usize;
                let body: String = row.get(2).map_err(|_| "invalid indexed body")?;
                let indexed: Vec<_> = body.lines().collect();
                if end > lines.len()
                    || end - begin + 1 != indexed.len()
                    || indexed.as_slice() != &lines[begin - 1..end]
                {
                    continue;
                }
                for n in begin.max(first)..=end.min(last) {
                    verified[n - first] = true;
                }
            }
            if verified.iter().any(|v| !v) {
                return Err("source lines not corroborated by selected snapshot; read indexed chunk instead");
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
                &format!("SELECT source,project,path,start_line,end_line,url,text FROM chunks WHERE chunk_id=?1 COLLATE BINARY AND {VISIBLE} LIMIT 1")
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

pub(crate) fn meta(db: &Connection, key: &str) -> Fallible<Option<String>> {
    let count: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM meta WHERE key=?1 COLLATE BINARY",
            [key],
            |r| r.get(0),
        )
        .map_err(|_| "index metadata unavailable")?;
    if count > 1 {
        return Err("duplicate index metadata");
    }
    let value: Option<String> = db
        .query_row(
            "SELECT value FROM meta WHERE key=?1 COLLATE BINARY LIMIT 1",
            [key],
            |r| r.get(0),
        )
        .optional()
        .map_err(|_| "index metadata unavailable or invalid")?;
    if value.as_ref().is_some_and(|v| v.len() > MAX_META) {
        return Err("index metadata exceeds limit");
    }
    Ok(value)
}

fn stats(db: &Connection, corpus: &Corpus) -> Fallible<Value> {
    // One pass over admitted rows, not four. Source/project/kind
    // counts are derived from the same bounded typed visibility predicate.
    let mut stmt=db.prepare(&format!("SELECT source,project,kind,COUNT(*) FROM chunks WHERE {VISIBLE} GROUP BY source COLLATE BINARY,project COLLATE BINARY,kind COLLATE BINARY"))
        .map_err(|_|"index statistics unavailable")?;
    let mut rows = stmt.query([]).map_err(|_| "index statistics unavailable")?;
    let mut chunks = 0u64;
    let mut kinds = BTreeMap::<String, u64>::new();
    let mut projects = BTreeMap::<String, u64>::new();
    let mut sources = BTreeMap::<String, u64>::new();
    let mut groups = 0usize;
    while let Some(row) = rows
        .next()
        .map_err(|_| "index statistics exceeded query budget")?
    {
        groups += 1;
        if groups > MAX_GROUPS * 5 {
            return Err("index statistics exceed group limits");
        }
        let source: String = row.get(0).map_err(|_| "invalid statistics source")?;
        let project: String = row.get(1).map_err(|_| "invalid statistics project")?;
        let kind: String = row.get(2).map_err(|_| "invalid statistics kind")?;
        let count = u64::try_from(
            row.get::<_, i64>(3)
                .map_err(|_| "invalid statistics count")?,
        )
        .map_err(|_| "invalid statistics count")?;
        chunks = chunks
            .checked_add(count)
            .ok_or("invalid statistics count")?;
        for (map, key) in [
            (&mut sources, source),
            (&mut projects, project),
            (&mut kinds, kind),
        ] {
            let total = map.entry(key).or_default();
            *total = total.checked_add(count).ok_or("invalid statistics count")?;
            if map.len() > MAX_GROUPS {
                return Err("index statistics exceed limits");
            }
        }
    }
    let source_shas: Value = match meta(db, "source_shas")? {
        None => json!({}),
        Some(v) => serde_json::from_str(&v).map_err(|_| "invalid source provenance metadata")?,
    };
    let source_shas: BTreeMap<String, String> = source_shas
        .as_object()
        .ok_or("invalid source provenance metadata")?
        .iter()
        .filter_map(|(name, value)| {
            let sha = value.as_str()?;
            if sources.contains_key(name)
                && corpus.enabled_source(name).is_ok()
                && matches!(sha.len(), 40 | 64)
                && sha.bytes().all(|b| b.is_ascii_hexdigit())
            {
                Some((name.clone(), sha.to_owned()))
            } else {
                None
            }
        })
        .collect();
    // Global timestamp could describe excluded sources; do not expose
    // arbitrary metadata bytes or make a scoped freshness claim.
    let last_indexed: Option<String> = None;
    Ok(
        json!({"state":if chunks == 0 {"empty"} else {"readable"}, "chunks":chunks,
              "by_kind":kinds,"by_project":projects,"last_indexed":last_indexed,
              "source_shas":source_shas}),
    )
}

fn validate_search(args: &LexicalArgs) -> Fallible<()> {
    if !(1..=32).contains(&args.top_k)
        || args
            .kind
            .as_ref()
            .is_some_and(|k| !matches!(k.as_str(), "docs" | "code" | "protocol" | "patch" | "text"))
        || args
            .project
            .as_ref()
            .is_some_and(|p| !config::valid_name(p))
        || args.lang.as_ref().is_some_and(|p| !config::valid_name(p))
    {
        return Err("invalid search filters or result limit");
    }
    Ok(())
}

fn verify_fts(db: &Connection) -> Fallible<()> {
    // FTS5 virtual-table reads are genuine SQLite BM25. Require the
    // public schema and one exact FTS entry per visible chunk before
    // allowing any scores; stale rows, unknown IDs and duplicates fail.
    let fts_sql: Option<String> = db
        .query_row(
            "SELECT sql FROM sqlite_schema WHERE type='table' AND name='chunks_fts'",
            [],
            |r| r.get(0),
        )
        .optional()
        .map_err(|_| "FTS schema unavailable")?;
    let normalized = fts_sql
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_ascii_lowercase();
    if !matches!(
        normalized.as_str(),
        "createvirtualtablechunks_ftsusingfts5(chunk_idunindexed,title,text)"
            | "createvirtualtableifnotexistschunks_ftsusingfts5(chunk_idunindexed,title,text)"
    ) {
        return Err("canonical FTS5 schema unavailable");
    }
    let clean: i64 = db.query_row(&format!(
            "SELECT NOT EXISTS(SELECT 1 FROM chunks WHERE NOT ({VISIBLE})) AND (SELECT COUNT(*) FROM chunks)=(SELECT COUNT(*) FROM chunks_fts) AND NOT EXISTS(SELECT 1 FROM chunks_fts f LEFT JOIN chunks c ON c.chunk_id=f.chunk_id COLLATE BINARY WHERE c.chunk_id IS NULL OR f.title IS NOT c.title COLLATE BINARY OR f.text IS NOT c.text COLLATE BINARY) AND NOT EXISTS(SELECT 1 FROM chunks_fts GROUP BY chunk_id HAVING COUNT(*)<>1)"
        ), [], |r|r.get(0)).map_err(|_|"FTS admission failed or exceeded query budget")?;
    if clean != 1 {
        return Err(
            "FTS snapshot contains excluded, malformed, missing, stale or duplicate entries",
        );
    }
    Ok(())
}
