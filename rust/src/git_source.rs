//! Offline, object-verified Git source admission. Never executes a checkout,
//! reads a worktree, follows tree symlinks/gitlinks, or fetches from a remote.
use crate::config::{self, Fallible, Source};
use rustix::process::geteuid;
use sha1::{Digest, Sha1};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, BufReader, Read, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

const MAX_OBJECT_FILES: usize = 8192;
const MAX_OBJECT_BYTES: u64 = 256 * 1024 * 1024;
const MAX_TREE_BYTES: usize = 1_048_576;
const MAX_TREE_WORK: usize = 8 * 1024 * 1024;
const MAX_TREE_ROWS: usize = 8192;
const MAX_WALK_STEPS: usize = 32768;
const MAX_DEPTH: usize = 16;
const MAX_FILES: usize = 1024;

fn hex_id(s: &str) -> bool {
    s.len() == 40
        && s.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}
fn hex_bytes(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn safe_git_path(s: &str) -> bool {
    config::safe_relative(s)
        && s.split('/').count() <= MAX_DEPTH
        && !s.split('/').any(|x| {
            matches!(
                x,
                ".gitmodules"
                    | ".env"
                    | ".ssh"
                    | ".aws"
                    | ".config"
                    | ".netrc"
                    | "credentials"
                    | "secrets"
            )
        })
        && !s.contains(['*', '?', '[', ']', '{', '}'])
}
pub fn validate_pin(source: &Source) -> Fallible<()> {
    if !source.public {
        return Err("Git source requires explicit public=true operator attestation");
    }
    if !source.revision.as_deref().is_some_and(hex_id) {
        return Err("Git revision requires an exact full lowercase 40-hex commit ID");
    }
    public_url(
        source
            .url
            .as_deref()
            .ok_or("Git source requires explicit HTTPS repository URL")?,
    )?;
    Ok(())
}
fn public_url(url: &str) -> Fallible<&str> {
    let rest = url
        .strip_prefix("https://github.com/")
        .ok_or("Git URL must be credential-free canonical HTTPS GitHub repository URL")?;
    let rest = rest.strip_suffix(".git").unwrap_or(rest);
    let (owner, repo) = rest
        .split_once('/')
        .ok_or("Git URL requires owner/repository")?;
    if !config::valid_name(owner)
        || !config::valid_name(repo)
        || repo.contains('/')
        || owner.starts_with('.')
        || repo.starts_with('.')
    {
        return Err("Git URL must be credential-free canonical HTTPS GitHub repository URL");
    }
    Ok(url.strip_suffix(".git").unwrap_or(url))
}
fn safe_meta(path: &Path, dir: bool) -> Fallible<fs::Metadata> {
    let m = fs::symlink_metadata(path).map_err(|_| "offline Git mirror entry unavailable")?;
    if m.uid() != geteuid().as_raw()
        || m.mode() & 0o022 != 0
        || m.file_type().is_symlink()
        || (dir && !m.is_dir())
        || (!dir && (!m.is_file() || m.nlink() != 1))
    {
        return Err("offline Git mirror must be owner-controlled, regular and free of links");
    }
    Ok(m)
}
fn object_store_layout(objects: &Path) -> Fallible<()> {
    safe_meta(objects, true)?;
    let mut files = 0usize;
    let mut bytes = 0u64;
    for e in fs::read_dir(objects).map_err(|_| "offline Git object store unavailable")? {
        let e = e.map_err(|_| "offline Git object entry unavailable")?;
        let name = e.file_name();
        let name = name.to_str().ok_or("non-UTF8 Git object directory")?;
        safe_meta(&e.path(), true)?;
        let loose = name.len() == 2
            && name
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'));
        if !loose && name != "pack" && name != "info" {
            return Err("unsupported Git object store layout");
        }
        for child in fs::read_dir(e.path()).map_err(|_| "Git object directory unavailable")? {
            let child = child.map_err(|_| "Git object entry unavailable")?;
            let cn = child.file_name();
            let cn = cn.to_str().ok_or("invalid Git object filename")?;
            let m = safe_meta(&child.path(), false)?;
            if name == "info" {
                return Err("Git object alternates/info extensions are not admitted");
            }
            let valid = if loose {
                hex_id(&format!("{name}{cn}"))
            } else {
                cn.strip_prefix("pack-")
                    .and_then(|x| x.split_once('.'))
                    .is_some_and(|(id, ext)| {
                        hex_id(id) && matches!(ext, "pack" | "idx" | "rev" | "bitmap")
                    })
            };
            if !valid {
                return Err("unsupported Git loose/pack object filename");
            }
            files = files.saturating_add(1);
            bytes = bytes.saturating_add(m.len());
            if files > MAX_OBJECT_FILES || bytes > MAX_OBJECT_BYTES {
                return Err("offline Git object store exceeds admission budget");
            }
        }
    }
    Ok(())
}
fn verify_origin(source: &Source) -> Fallible<()> {
    // The original repository config is never given to Git. Inspect only
    // its bounded text to establish exact local origin declaration.
    let config = config::read_rooted(source, "config")?;
    let mut section = "";
    let mut origin = None;
    let mut bare = false;
    let mut seen = BTreeSet::new();
    for line in config.lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with('#') || l.starts_with(';') {
            continue;
        }
        if l.starts_with('[') {
            section = match l {
                "[core]" => "core",
                "[remote \"origin\"]" => "origin",
                _ => return Err("unsafe or unsupported offline Git configuration section"),
            };
            continue;
        }
        let (key, value) = l
            .split_once('=')
            .ok_or("unsupported Git configuration syntax")?;
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        if !seen.insert((section, key.clone())) {
            return Err("duplicate Git configuration key");
        }
        match (section, key.as_str()) {
            ("core", "repositoryformatversion") if value == "0" => {}
            ("core", "bare") if value == "true" => {
                bare = true;
            }
            (
                "core",
                "filemode" | "logallrefupdates" | "ignorecase" | "precomposeunicode" | "symlinks",
            ) if matches!(value, "true" | "false") => {}
            ("origin", "url") => origin = Some(value),
            ("origin", "fetch")
                if matches!(
                    value,
                    "+refs/*:refs/*" | "+refs/heads/*:refs/remotes/origin/*"
                ) => {}
            ("origin", "mirror") if value == "true" => {}
            _ => return Err("unsafe or unsupported offline Git configuration option"),
        }
    }
    if !bare || origin != source.url.as_deref() {
        return Err("offline bare mirror origin does not equal declared public URL");
    }
    Ok(())
}

#[derive(Clone)]
struct TreeEntry {
    mode: String,
    name: String,
    id: String,
}
/// One isolated, sequential cat-file batch child per source. No new
/// executable per object. Each response is strictly framed and independently
/// hashed; any protocol, integrity, timeout or EOF error poisons/terminates
/// the child instead of risking resynchronization to attacker-controlled data.
struct GitBatch {
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    poisoned: bool,
}
const MAX_HEADER: usize = 128;
const OBJECT_TIMEOUT: Duration = Duration::from_secs(3);

fn parse_header(header: &[u8], kind: &str, id: &str, limit: usize) -> Fallible<usize> {
    let header = std::str::from_utf8(header).map_err(|_| "invalid Git batch header encoding")?;
    let header = header
        .strip_suffix('\n')
        .ok_or("unterminated Git batch header")?;
    let mut words = header.split(' ');
    if words.next() != Some(id) || words.next() != Some(kind) {
        return Err("pinned Git batch object ID or type mismatch");
    }
    let raw = words.next().ok_or("Git batch object size missing")?;
    let size = raw
        .parse::<usize>()
        .map_err(|_| "invalid Git batch object size")?;
    if words.next().is_some() || raw != size.to_string() || size > limit {
        return Err("noncanonical or excessive Git batch header");
    }
    Ok(size)
}
fn read_exact_bounded(
    reader: &mut impl Read,
    mut buffer: &mut [u8],
    deadline: Instant,
    cancel: &AtomicBool,
) -> Fallible<()> {
    while !buffer.is_empty() {
        if cancel.load(Ordering::Relaxed) || Instant::now() >= deadline {
            return Err("offline Git batch interrupted or exceeded budget");
        }
        match reader.read(buffer) {
            Ok(0) => return Err("unexpected EOF from Git batch"),
            Ok(n) => {
                buffer = &mut buffer[n..];
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(1))
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return Err("Git batch read failed"),
        }
    }
    Ok(())
}
fn read_object_frame(
    reader: &mut impl Read,
    kind: &str,
    id: &str,
    limit: usize,
    deadline: Instant,
    cancel: &AtomicBool,
) -> Fallible<Vec<u8>> {
    let mut header = Vec::with_capacity(64);
    while header.len() < MAX_HEADER {
        let mut b = [0u8; 1];
        read_exact_bounded(reader, &mut b, deadline, cancel)?;
        header.push(b[0]);
        if b[0] == b'\n' {
            break;
        }
    }
    let size = parse_header(&header, kind, id, limit)?;
    let mut bytes = vec![0u8; size];
    read_exact_bounded(reader, &mut bytes, deadline, cancel)?;
    let mut delimiter = [0u8; 1];
    read_exact_bounded(reader, &mut delimiter, deadline, cancel)?;
    if delimiter != [b'\n'] {
        return Err("invalid Git batch frame delimiter");
    }
    let mut h = Sha1::new();
    h.update(format!("{kind} {size}\0").as_bytes());
    h.update(&bytes);
    if format!("{:x}", h.finalize()) != id {
        return Err("Git object content does not match pinned object ID");
    }
    Ok(bytes)
}

impl GitBatch {
    fn start(context: &Path, objects: &Path) -> Fallible<Self> {
        use rustix::fs::{fcntl_getfl, fcntl_setfl, OFlags};
        let mut cmd = Command::new("/usr/bin/git");
        cmd.env_clear()
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_ALLOW_PROTOCOL", "")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_OBJECT_DIRECTORY", objects)
            .current_dir(context)
            .arg("--git-dir")
            .arg(context)
            .arg("--no-replace-objects")
            .arg("cat-file")
            .arg("--batch")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = cmd
            .spawn()
            .map_err(|_| "fixed local Git executable unavailable")?;
        let io_setup = (|| -> Fallible<(ChildStdin, ChildStdout)> {
            let input = child.stdin.take().ok_or("Git batch stdin unavailable")?;
            let output = child.stdout.take().ok_or("Git batch stdout unavailable")?;
            fcntl_setfl(
                &input,
                fcntl_getfl(&input).map_err(|_| "Git batch flags unavailable")? | OFlags::NONBLOCK,
            )
            .map_err(|_| "Git batch stdin mode unavailable")?;
            fcntl_setfl(
                &output,
                fcntl_getfl(&output).map_err(|_| "Git batch flags unavailable")? | OFlags::NONBLOCK,
            )
            .map_err(|_| "Git batch stdout mode unavailable")?;
            Ok((input, output))
        })();
        match io_setup {
            Ok((input, output)) => Ok(Self {
                child,
                input: Some(input),
                output: BufReader::new(output),
                poisoned: false,
            }),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                Err(e)
            }
        }
    }
    fn stop(&mut self) {
        self.poisoned = true;
        self.input.take();
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
    fn object(
        &mut self,
        kind: &str,
        id: &str,
        limit: usize,
        cancel: &AtomicBool,
    ) -> Fallible<Vec<u8>> {
        if self.poisoned {
            return Err("Git batch is closed after failed admission");
        }
        let result = (|| {
            let input = self.input.as_mut().ok_or("Git batch stdin closed")?;
            // Full SHA only; single short request, never user-controlled
            // command syntax or an unbounded stdin queue.
            input
                .write_all(format!("{id}\n").as_bytes())
                .map_err(|_| "Git batch write failed")?;
            read_object_frame(
                &mut self.output,
                kind,
                id,
                limit,
                Instant::now() + OBJECT_TIMEOUT,
                cancel,
            )
        })();
        if result.is_err() {
            self.stop();
        }
        result
    }
}
impl Drop for GitBatch {
    fn drop(&mut self) {
        self.stop();
    }
}

pub struct GitSource<'a> {
    source: &'a Source,
    objects: PathBuf,
    batch: RefCell<GitBatch>,
    root_id: (u64, u64),
    objects_id: (u64, u64),
    tree: String,
    trees: BTreeMap<String, Vec<TreeEntry>>,
    tree_work: usize,
    rows: usize,
    explored: usize,
    cancel: &'a AtomicBool,
    started: Instant,
    requests: Cell<usize>,
}
impl<'a> GitSource<'a> {
    pub fn admit(source: &'a Source, stage: &Path, cancel: &'a AtomicBool) -> Fallible<Self> {
        validate_pin(source)?;
        let root = safe_meta(&source.root, true)?;
        verify_origin(source)?;
        let objects = source.root.join("objects");
        let obj = safe_meta(&objects, true)?;
        object_store_layout(&objects)?;
        // Fixed, disposable Git config; no original hooks, includes,
        // promisor/filter settings, credentials, refs or repository config.
        let context = stage.join(format!("git-{}", source.name));
        fs::create_dir(&context).map_err(|_| "could not create isolated Git context")?;
        fs::create_dir(context.join("objects"))
            .map_err(|_| "could not create isolated Git object directory")?;
        fs::create_dir(context.join("refs"))
            .map_err(|_| "could not create isolated Git refs directory")?;
        fs::write(context.join("HEAD"), "ref: refs/heads/unused\n")
            .map_err(|_| "could not create isolated Git HEAD")?;
        fs::write(
            context.join("config"),
            "[core]\nrepositoryformatversion = 0\nbare = true\n",
        )
        .map_err(|_| "could not create isolated Git configuration")?;
        let batch = GitBatch::start(&context, &objects)?;
        let mut this = Self {
            source,
            objects,
            batch: RefCell::new(batch),
            root_id: (root.dev(), root.ino()),
            objects_id: (obj.dev(), obj.ino()),
            tree: String::new(),
            trees: BTreeMap::new(),
            tree_work: 0,
            rows: 0,
            explored: 0,
            cancel,
            started: Instant::now(),
            requests: Cell::new(0),
        };
        let commit = this.object(
            "commit",
            source.revision.as_deref().unwrap(),
            MAX_TREE_BYTES,
        )?;
        let line = commit
            .split(|b| *b == b'\n')
            .next()
            .ok_or("empty Git commit")?;
        let tree = std::str::from_utf8(line)
            .ok()
            .and_then(|s| s.strip_prefix("tree "))
            .filter(|s| hex_id(s))
            .ok_or("Git commit missing valid root tree")?;
        this.tree = tree.into();
        Ok(this)
    }
    fn verify_roots(&self) -> Fallible<()> {
        let a = safe_meta(&self.source.root, true)?;
        let b = safe_meta(&self.objects, true)?;
        if (a.dev(), a.ino()) != self.root_id || (b.dev(), b.ino()) != self.objects_id {
            return Err("offline Git source root changed since admission");
        }
        if self.cancel.load(Ordering::Relaxed) {
            return Err("index interrupted; unpublished staging snapshot discarded");
        }
        Ok(())
    }
    fn object(&self, kind: &str, id: &str, limit: usize) -> Fallible<Vec<u8>> {
        if !hex_id(id) {
            return Err("invalid Git object ID");
        }
        self.verify_roots()?;
        self.requests.set(self.requests.get() + 1);
        if self.requests.get() > 4096 || self.started.elapsed() > Duration::from_secs(30) {
            return Err("offline Git source exceeded object or wall budget");
        }
        let bytes = self
            .batch
            .borrow_mut()
            .object(kind, id, limit, self.cancel)?;
        self.verify_roots()?;
        Ok(bytes)
    }
    fn tree(&mut self, id: &str) -> Fallible<Vec<TreeEntry>> {
        if let Some(entries) = self.trees.get(id) {
            return Ok(entries.clone());
        }
        let bytes = self.object("tree", id, MAX_TREE_BYTES)?;
        self.tree_work = self.tree_work.saturating_add(bytes.len());
        if self.tree_work > MAX_TREE_WORK {
            return Err("Git tree exploration exceeds byte budget");
        }
        let mut entries = Vec::new();
        let mut seen = BTreeSet::new();
        let mut at = 0;
        while at < bytes.len() {
            let space = bytes[at..]
                .iter()
                .position(|b| *b == b' ')
                .map(|i| at + i)
                .ok_or("invalid Git tree mode")?;
            let nul = bytes[space + 1..]
                .iter()
                .position(|b| *b == 0)
                .map(|i| space + 1 + i)
                .ok_or("invalid Git tree name")?;
            let mode =
                std::str::from_utf8(&bytes[at..space]).map_err(|_| "invalid Git tree mode")?;
            let name = std::str::from_utf8(&bytes[space + 1..nul])
                .map_err(|_| "non-UTF8 Git tree name")?;
            if !config::safe_relative(name)
                || name.contains('/')
                || !seen.insert(name.to_owned())
                || !matches!(
                    mode,
                    "40000" | "040000" | "100644" | "100755" | "120000" | "160000"
                )
            {
                return Err("unsafe, duplicate or invalid Git tree entry");
            }
            let end = nul
                .checked_add(21)
                .filter(|e| *e <= bytes.len())
                .ok_or("truncated Git tree ID")?;
            entries.push(TreeEntry {
                mode: mode.into(),
                name: name.into(),
                id: hex_bytes(&bytes[nul + 1..end]),
            });
            at = end;
            self.rows += 1;
            if self.rows > MAX_TREE_ROWS {
                return Err("Git tree exploration exceeds row budget");
            }
        }
        self.trees.insert(id.into(), entries.clone());
        Ok(entries)
    }
    fn step(&mut self) -> Fallible<()> {
        self.explored = self.explored.saturating_add(1);
        if self.explored > MAX_WALK_STEPS
            || self.started.elapsed() > Duration::from_secs(30)
            || self.cancel.load(Ordering::Relaxed)
        {
            return Err("Git tree graph traversal interrupted or exceeded budget");
        }
        Ok(())
    }
    fn at_path(&mut self, path: &str) -> Fallible<TreeEntry> {
        if !safe_git_path(path) {
            return Err("unsafe literal Git path");
        }
        let mut tree = self.tree.clone();
        let mut pieces = path.split('/').peekable();
        while let Some(part) = pieces.next() {
            self.step()?;
            let entry = self
                .tree(&tree)?
                .into_iter()
                .find(|e| e.name == part)
                .ok_or("selected Git path absent from pinned commit")?;
            if pieces.peek().is_none() {
                return Ok(entry);
            }
            if !matches!(entry.mode.as_str(), "40000" | "040000") {
                return Err("Git path traverses non-tree, symlink or submodule");
            }
            tree = entry.id;
        }
        Err("invalid Git path")
    }
    fn discover(
        &mut self,
        tree: &str,
        prefix: &str,
        ext: &str,
        out: &mut Vec<(String, String)>,
    ) -> Fallible<()> {
        if prefix.split('/').count() > MAX_DEPTH {
            return Err("Git discovery exceeds depth budget");
        }
        for entry in self.tree(tree)? {
            self.step()?;
            let path = format!("{prefix}/{}", entry.name);
            if !safe_git_path(&path) {
                return Err("unsafe Git discovery path");
            }
            match entry.mode.as_str() {
                "40000" | "040000" => self.discover(&entry.id, &path, ext, out)?,
                "100644" | "100755" => {
                    if path.ends_with(ext) {
                        if out.len() >= MAX_FILES {
                            return Err("Git discovery exceeds file budget");
                        }
                        out.push((path, entry.id));
                    }
                }
                _ => return Err("Git discovery scope contains symlink or submodule"),
            }
        }
        Ok(())
    }
    pub fn files(&mut self) -> Fallible<Vec<(String, String)>> {
        let mut selected = Vec::new();
        let mut seen = BTreeSet::new();
        for include in &self.source.include {
            let mut paths = Vec::new();
            if let Some((prefix, ext)) = include.split_once("/**/*") {
                if !safe_git_path(prefix)
                    || !ext.starts_with('.')
                    || ext.len() > 16
                    || !ext[1..].bytes().all(|b| b.is_ascii_alphanumeric())
                {
                    return Err("Git glob must be literal directory/**/*.extension");
                }
                let entry = self.at_path(prefix)?;
                if !matches!(entry.mode.as_str(), "40000" | "040000") {
                    return Err("Git discovery prefix is not a tree");
                }
                self.discover(&entry.id, prefix, ext, &mut paths)?;
                paths.sort_by(|a, b| a.0.cmp(&b.0));
                if paths.is_empty() {
                    return Err("selected Git glob matches no regular files");
                }
            } else {
                let entry = self.at_path(include)?;
                if !matches!(entry.mode.as_str(), "100644" | "100755") {
                    return Err("selected Git file is not regular blob (symlink/submodule/tree)");
                }
                paths.push((include.clone(), entry.id));
            }
            for (path, id) in paths {
                if !seen.insert(path.clone()) || selected.len() >= MAX_FILES {
                    return Err("duplicate or excessive selected Git file");
                }
                selected.push((path, id));
            }
        }
        Ok(selected)
    }
    pub fn read(&self, id: &str) -> Fallible<String> {
        String::from_utf8(self.object("blob", id, config::MAX_FILE as usize)?)
            .map_err(|_| "Git blob is not UTF-8")
    }
    pub fn citation(&self, path: &str) -> Fallible<String> {
        let prefix = public_url(self.source.url.as_deref().ok_or("missing public URL")?)?;
        let mut encoded = String::new();
        for b in path.bytes() {
            if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
                encoded.push(b as char);
            } else {
                encoded.push_str(&format!("%{b:02X}"));
            }
        }
        let url = format!(
            "{prefix}/blob/{}/{encoded}",
            self.source.revision.as_deref().unwrap()
        );
        if url.len() > 2048 {
            return Err("Git citation URL exceeds limit");
        }
        Ok(url)
    }
}

#[cfg(test)]
mod batch_tests {
    use super::*;
    #[test]
    fn batch_header_and_framed_hash_refuse_malformed_truncated_or_oversize() {
        let data = b"fixture";
        let mut h = Sha1::new();
        h.update(b"blob 7\0");
        h.update(data);
        let id = format!("{:x}", h.finalize());
        let header = format!("{id} blob 7\n");
        assert_eq!(parse_header(header.as_bytes(), "blob", &id, 7).unwrap(), 7);
        for bad in [
            format!("{id} missing\n"),
            format!("{id} tree 7\n"),
            format!("{id} blob 07\n"),
            format!("{id} blob 8\n"),
            format!("{id} blob 7 extra\n"),
            format!("{id} blob -1\n"),
            format!("{id} blob 7"),
            format!("{} blob 7\n", "a".repeat(40)),
        ] {
            assert!(parse_header(bad.as_bytes(), "blob", &id, 7).is_err());
        }
        let cancel = AtomicBool::new(false);
        let good = [header.as_bytes(), data, b"\n"].concat();
        assert_eq!(
            read_object_frame(
                &mut io::Cursor::new(good.clone()),
                "blob",
                &id,
                7,
                Instant::now() + OBJECT_TIMEOUT,
                &cancel
            )
            .unwrap(),
            data
        );
        for bad in [
            &good[..good.len() - 1],
            &good[..header.len() + 3],
            &[header.as_bytes(), b"changed", b"\n"].concat(),
            &[header.as_bytes(), data, b"X"].concat(),
        ] {
            assert!(read_object_frame(
                &mut io::Cursor::new(bad),
                "blob",
                &id,
                7,
                Instant::now() + OBJECT_TIMEOUT,
                &cancel
            )
            .is_err());
        }
        assert!(read_object_frame(
            &mut io::Cursor::new(good.clone()),
            "blob",
            &id,
            7,
            Instant::now(),
            &cancel
        )
        .is_err());
        cancel.store(true, Ordering::Relaxed);
        assert!(read_object_frame(
            &mut io::Cursor::new(good),
            "blob",
            &id,
            7,
            Instant::now() + OBJECT_TIMEOUT,
            &cancel
        )
        .is_err());
    }
}
