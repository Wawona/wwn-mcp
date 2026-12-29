//! New sealed local snapshot writer. Only explicit literal manifest includes;
//! never discovers files, overwrites existing output, or fetches network data.
use crate::config::{Corpus, Fallible, Settings};
use serde_json::Value;

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod owned {
    use super::*;
    use crate::{
        chunk,
        config::{self, Source, SourceKind},
        hybrid,
    };
    use rusqlite::{params, Connection, OpenFlags, TransactionBehavior};
    use rustix::{
        fs::{self as rfs, FlockOperation, Mode, OFlags, RenameFlags},
        process::geteuid,
    };
    use serde_json::json;
    use std::{
        collections::{BTreeMap, BTreeSet},
        fs,
        os::unix::fs::MetadataExt,
        path::Path,
        sync::{
            atomic::{AtomicBool, Ordering},
            Arc,
        },
    };

    const MAX_FILES: usize = 1024;
    const MAX_SOURCE_BYTES: usize = 16 * 1024 * 1024;
    const DB_NAME: &str = "index.sqlite";

    fn absent(path: &Path) -> Fallible<()> {
        match fs::symlink_metadata(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            _ => Err("new snapshot destination or SQLite sidecar already exists"),
        }
    }
    fn empty_destination(settings: &Settings) -> Fallible<()> {
        if settings.db != settings.data_dir.join(DB_NAME) {
            return Err("index requires default index.sqlite in new selected data directory");
        }
        for name in [
            DB_NAME,
            "index.sqlite-wal",
            "index.sqlite-shm",
            "index.sqlite-journal",
        ] {
            absent(&settings.data_dir.join(name))?;
        }
        // The patch inventory is a distinct sealed source. Do not implicitly
        // carry old metadata into a newly generated snapshot.
        absent(&settings.data_dir.join("patch_inventory.json"))?;
        Ok(())
    }
    fn identity(dir: &fs::File, path: &Path) -> Fallible<()> {
        let pinned = dir
            .metadata()
            .map_err(|_| "output directory metadata unavailable")?;
        let now = fs::symlink_metadata(path).map_err(|_| "output directory unavailable")?;
        if !now.is_dir()
            || now.dev() != pinned.dev()
            || now.ino() != pinned.ino()
            || now.uid() != geteuid().as_raw()
            || now.mode() & 0o022 != 0
        {
            return Err("output directory changed or is not owner-controlled");
        }
        Ok(())
    }
    // TempDir cleanup is path-based. Do not let an unexpected rename /
    // replacement turn cleanup into deletion of somebody else's directory.
    struct Stage {
        temp: Option<tempfile::TempDir>,
        dir: fs::File,
    }
    impl Stage {
        fn new(parent: &Path) -> Fallible<Self> {
            let temp = tempfile::Builder::new()
                .prefix(".wwn-index-stage-")
                .tempdir_in(parent)
                .map_err(|_| "could not create private staging directory")?;
            let dir = match rfs::open(
                temp.path(),
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            ) {
                Ok(fd) => fs::File::from(fd),
                Err(_) => {
                    let _ = temp.keep();
                    return Err("staging directory unavailable");
                }
            };
            if identity(&dir, temp.path()).is_err() {
                let _ = temp.keep();
                return Err("staging directory identity unavailable");
            }
            Ok(Self {
                temp: Some(temp),
                dir,
            })
        }
        fn path(&self) -> &Path {
            self.temp.as_ref().expect("owned stage").path()
        }
    }
    impl Drop for Stage {
        fn drop(&mut self) {
            if let Some(temp) = self.temp.take() {
                if identity(&self.dir, temp.path()).is_ok() {
                    drop(temp);
                } else {
                    let _ = temp.keep();
                }
            }
        }
    }
    fn check_interrupt(cancelled: &AtomicBool) -> Fallible<()> {
        if cancelled.load(Ordering::Relaxed) {
            Err("index interrupted; unpublished staging snapshot discarded")
        } else {
            Ok(())
        }
    }
    fn validate_source(source: &Source) -> Fallible<()> {
        match source.kind {
            SourceKind::Local => {}
            SourceKind::Git => crate::git_source::validate_pin(source)?,
            _ => return Err(
                "index candidate supports explicit local/offline pinned Git snapshot sources only",
            ),
        }
        if source.include.is_empty()
            || source.include.len() > MAX_FILES
            || !source.exclude.is_empty()
        {
            return Err("index requires explicit include paths; local/exclude glob discovery not implemented");
        }
        let mut seen = BTreeSet::new();
        for path in &source.include {
            if !config::safe_relative(path)
                || (matches!(source.kind, SourceKind::Local)
                    && path.contains(['*', '?', '[', ']', '{', '}']))
                || !seen.insert(path)
            {
                return Err("invalid, repeated or nonliteral source include");
            }
        }
        if source.platform.len() > 32
            || source.platform.iter().any(|v| !config::valid_name(v))
            || source.platform.join(",").len() > 1024
            || source
                .stability
                .as_ref()
                .is_some_and(|s| !config::valid_name(s))
            || source
                .license
                .as_ref()
                .is_some_and(|s| s.len() > 256 || s.chars().any(char::is_control))
        {
            return Err("source provenance metadata exceeds bounds or is malformed");
        }
        Ok(())
    }

    pub fn build(settings: &Settings, corpus: &Corpus) -> Fallible<Value> {
        let cancel = Arc::new(AtomicBool::new(false));
        signal_hook::flag::register(signal_hook::consts::SIGINT, cancel.clone())
            .map_err(|_| "interrupt handler unavailable")?;
        signal_hook::flag::register(signal_hook::consts::SIGTERM, cancel.clone())
            .map_err(|_| "termination handler unavailable")?;
        let dir = fs::File::from(
            rfs::open(
                &settings.data_dir,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|_| "output directory unavailable")?,
        );
        identity(&dir, &settings.data_dir)?;
        rfs::flock(&dir, FlockOperation::NonBlockingLockExclusive)
            .map_err(|_| "another writer owns the selected output directory")?;
        empty_destination(settings)?;
        let sources: Vec<_> = corpus.sources.values().filter(|s| s.enabled).collect();
        if sources.is_empty() {
            return Err("no enabled local index sources");
        }
        let mut declared = 0usize;
        for source in &sources {
            validate_source(source)?;
            declared = declared.saturating_add(source.include.len());
        }
        if declared > MAX_FILES {
            return Err("source include count exceeds writer budget");
        }

        // Private stage on the same filesystem as the output. Drop owns
        // only this newly created directory, not any preexisting path.
        let stage = Stage::new(&settings.data_dir)?;
        let stage_dir = &stage.dir;
        let stage_path = stage.path().join(DB_NAME);
        identity(stage_dir, stage.path())?;
        let stage_file = fs::File::from(
            rfs::openat(
                &stage_dir,
                DB_NAME,
                OFlags::CREATE | OFlags::EXCL | OFlags::RDWR | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::RUSR | Mode::WUSR,
            )
            .map_err(|_| "could not create private staging database")?,
        );
        let mut db = Connection::open_with_flags(
            &stage_path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_NOFOLLOW
                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|_| "could not open staging database")?;
        db.execute_batch("PRAGMA journal_mode=DELETE; PRAGMA synchronous=FULL; PRAGMA trusted_schema=OFF; PRAGMA temp_store=MEMORY;")
            .map_err(|_|"could not configure staged SQLite database")?;

        let mut file_count = 0usize;
        let mut source_bytes = 0usize;
        let mut chunk_count = 0usize;
        let mut indexed_text = 0usize;
        let mut source_shas = BTreeMap::new();
        let transaction = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| "could not begin index transaction")?;
        transaction.execute_batch("
            CREATE TABLE chunks(rowid INTEGER PRIMARY KEY AUTOINCREMENT, chunk_id TEXT UNIQUE NOT NULL,
                project TEXT,source TEXT,path TEXT,kind TEXT,lang TEXT,title TEXT,text TEXT,
                start_line INTEGER,end_line INTEGER,url TEXT,license TEXT,tags TEXT,content_hash TEXT,embedding BLOB);
            CREATE INDEX idx_chunks_source ON chunks(source);
            CREATE INDEX idx_chunks_kind ON chunks(kind);
            CREATE INDEX idx_chunks_project ON chunks(project);
            CREATE TABLE meta(key TEXT PRIMARY KEY,value TEXT);
            CREATE VIRTUAL TABLE chunks_fts USING fts5(chunk_id UNINDEXED,title,text);
        ").map_err(|_|"could not create public index schema")?;

        {
            let mut chunk_insert=transaction.prepare("INSERT INTO chunks(chunk_id,project,source,path,kind,lang,title,text,start_line,end_line,url,license,tags,content_hash,embedding) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)")
                .map_err(|_|"could not prepare chunk write")?;
            let mut fts_insert = transaction
                .prepare("INSERT INTO chunks_fts(chunk_id,title,text) VALUES(?1,?2,?3)")
                .map_err(|_| "could not prepare FTS write")?;
            let mut expected = vec![0.0; settings.dim];
            let mut vector = Vec::with_capacity(settings.dim * 4);
            for source in sources {
                let mut git = if matches!(source.kind, SourceKind::Git) {
                    Some(crate::git_source::GitSource::admit(
                        source,
                        stage.path(),
                        &cancel,
                    )?)
                } else {
                    None
                };
                let files: Vec<(String, Option<String>)> = if let Some(g) = git.as_mut() {
                    source_shas.insert(
                        source.name.clone(),
                        source.revision.clone().expect("admitted full pin"),
                    );
                    g.files()?
                        .into_iter()
                        .map(|(rel, id)| (rel, Some(id)))
                        .collect()
                } else {
                    source
                        .include
                        .iter()
                        .cloned()
                        .map(|rel| (rel, None))
                        .collect()
                };
                for (rel, id) in files {
                    check_interrupt(&cancel)?;
                    if file_count >= MAX_FILES {
                        return Err("expanded source file count exceeds writer budget");
                    }
                    let (text, url) = if let Some(g) = git.as_ref() {
                        (
                            g.read(id.as_deref().ok_or("missing pinned Git blob ID")?)?,
                            Some(g.citation(&rel)?),
                        )
                    } else {
                        (config::read_rooted(source, &rel)?, None)
                    };
                    source_bytes = source_bytes.saturating_add(text.len());
                    if source_bytes > MAX_SOURCE_BYTES {
                        return Err("source bytes exceed writer budget");
                    }
                    file_count += 1;
                    for chunk in chunk::chunk_file(source, &rel, &text)? {
                        check_interrupt(&cancel)?;
                        chunk_count += 1;
                        indexed_text = indexed_text.saturating_add(chunk.text.len());
                        if !hybrid::within_vector_budget(chunk_count, settings.dim)
                            || indexed_text > hybrid::MAX_TEXT_WORK
                        {
                            return Err("index would exceed proven hashing admission budget");
                        }
                        hybrid::hash_embed_into(&chunk.text, &mut expected);
                        vector.clear();
                        for value in &expected {
                            vector.extend_from_slice(&(*value as f32).to_le_bytes());
                        }
                        let tags = serde_json::to_string(&chunk.tags)
                            .map_err(|_| "could not encode chunk provenance")?;
                        chunk_insert
                            .execute(params![
                                chunk.id,
                                source.project,
                                source.name,
                                rel,
                                chunk.kind,
                                chunk.lang,
                                chunk.title,
                                chunk.text,
                                chunk.start,
                                chunk.end,
                                url,
                                source.license,
                                tags,
                                chunk.content_hash,
                                vector
                            ])
                            .map_err(|_| {
                                "chunk write failed (duplicate identifier or invalid index row)"
                            })?;
                        fts_insert
                            .execute(params![chunk.id, chunk.title, chunk.text])
                            .map_err(|_| "FTS write failed")?;
                    }
                }
            }
        }
        let dim = settings.dim.to_string();
        let source_shas = serde_json::to_string(&source_shas)
            .map_err(|_| "could not encode verified revision metadata")?;
        for (k, v) in [
            ("embed_backend", "hashing"),
            ("embed_model", &settings.model),
            ("embed_dim", &dim),
            ("embed_version", hybrid::VERSION),
            ("embed_format", hybrid::FORMAT),
            ("source_shas", &source_shas),
            (
                "index_mode",
                "explicit-local-or-offline-git-full-rebuild-new-snapshot",
            ),
        ] {
            transaction
                .execute("INSERT INTO meta VALUES(?1,?2)", params![k, v])
                .map_err(|_| "index metadata write failed")?;
        }
        check_interrupt(&cancel)?;
        transaction
            .commit()
            .map_err(|_| "index transaction commit failed")?;
        let integrity: String = db
            .query_row("PRAGMA integrity_check(1)", [], |r| r.get(0))
            .map_err(|_| "SQLite integrity check failed")?;
        if integrity != "ok" {
            return Err("staged SQLite database failed integrity check");
        }
        db.execute(
            "INSERT INTO chunks_fts(chunks_fts) VALUES('integrity-check')",
            [],
        )
        .map_err(|_| "staged FTS integrity check failed")?;
        let count: i64 = db
            .query_row("SELECT COUNT(*) FROM chunks", [], |r| r.get(0))
            .map_err(|_| "staged chunk count unavailable")?;
        let fts_count: i64 = db
            .query_row("SELECT COUNT(*) FROM chunks_fts", [], |r| r.get(0))
            .map_err(|_| "staged FTS count unavailable")?;
        if count != chunk_count as i64 || fts_count != count {
            return Err("staged count mismatch");
        }
        db.close().map_err(|_| "staged database close failed")?;
        check_interrupt(&cancel)?;
        identity(stage_dir, stage.path())?;
        crate::store::verify_candidate(&stage_path, settings, corpus)?;
        identity(stage_dir, stage.path())?;
        let file_now = rfs::openat(
            &stage_dir,
            DB_NAME,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|_| "staged database unavailable")?;
        let file_now = fs::File::from(file_now);
        let a = stage_file
            .metadata()
            .map_err(|_| "staged database metadata unavailable")?;
        let b = file_now
            .metadata()
            .map_err(|_| "staged database metadata unavailable")?;
        if a.dev() != b.dev() || a.ino() != b.ino() || b.nlink() != 1 {
            return Err("staged database identity changed");
        }
        file_now
            .sync_all()
            .map_err(|_| "staged database flush failed")?;
        stage_dir
            .sync_all()
            .map_err(|_| "staged directory flush failed")?;
        identity(&dir, &settings.data_dir)?;
        identity(stage_dir, stage.path())?;
        empty_destination(settings)?;
        check_interrupt(&cancel)?;
        // Atomic no-replace rename on macOS/Linux. If another process created
        // the output after the absence check, the kernel still refuses.
        rfs::renameat_with(&stage_dir, DB_NAME, &dir, DB_NAME, RenameFlags::NOREPLACE)
            .map_err(|_| "atomic no-replace publication failed")?;
        // Once renamed, report publication truthfully even if directory fsync
        // is unsupported or fails; never remove an already published snapshot.
        let durability = if dir.sync_all().is_ok() {
            "synced"
        } else {
            "directory-sync-failed"
        };
        Ok(
            json!({"state":"published-new-sealed-snapshot","mode":"full-rebuild-no-replacement","files":file_count,
            "chunks":chunk_count,"embed_backend":"hashing","dim":settings.dim,"durability":durability,"patch_inventory":"not-generated"}),
        )
    }
}
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub use owned::build;
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn build(_: &Settings, _: &Corpus) -> Fallible<Value> {
    Err("safe atomic local index writer not yet qualified on this host")
}
