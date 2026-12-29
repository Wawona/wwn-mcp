use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

pub const MAX_FILE: u64 = 65_536;
const MAX_MANIFEST: u64 = 262_144;
const MAX_SOURCES: usize = 256;

pub type Fallible<T> = Result<T, &'static str>;

#[derive(Debug, Clone, Copy)]
pub enum Command {
    Serve,
    Info,
    Index,
}

#[derive(Debug)]
pub struct Settings {
    pub data_dir: PathBuf,
    pub db: PathBuf,
    pub corpus_dir: PathBuf,
    pub manifest: PathBuf,
    pub model: String,
    pub dim: usize,
}

fn absolute(path: PathBuf) -> Fallible<PathBuf> {
    if path.as_os_str().is_empty() {
        return Err("empty configured path");
    }
    if path.is_absolute() {
        Ok(path)
    } else {
        Ok(env::current_dir()
            .map_err(|_| "cannot resolve current directory")?
            .join(path))
    }
}

fn env_path(key: &str) -> Option<PathBuf> {
    env::var_os(key).map(PathBuf::from)
}

/// An inherited production WWN_MCP_DB/CORPUS_DIR override must not point
/// the explicitly selected migration snapshot at a different dataset.
fn contained_override(data: &Path, path: PathBuf) -> Fallible<PathBuf> {
    let path = absolute(path)?;
    if path
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err("dataset override must not traverse parents");
    }
    let parent = path
        .parent()
        .ok_or("dataset override missing parent")?
        .canonicalize()
        .map_err(|_| "dataset override parent unavailable")?;
    let target = parent.join(path.file_name().ok_or("dataset override missing name")?);
    if target == data || !target.starts_with(data) {
        return Err("dataset override is outside the selected data directory");
    }
    Ok(target)
}

impl Settings {
    /// Deliberately require an explicitly selected dataset and manifest
    /// while this separate binary is not a production replacement.
    pub fn load(args: impl IntoIterator<Item = String>) -> Fallible<(Command, Self)> {
        let mut args = args.into_iter();
        let mut data = env_path("WWN_MCP_DATA_DIR");
        let mut manifest = env_path("WWN_MCP_CORPUS_TOML");
        let mut command = None;
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--data-dir" => {
                    data = Some(PathBuf::from(
                        args.next().ok_or("missing --data-dir value")?,
                    ))
                }
                "--manifest" => {
                    manifest = Some(PathBuf::from(
                        args.next().ok_or("missing --manifest value")?,
                    ))
                }
                "serve" if command.is_none() => command = Some(Command::Serve),
                "info" if command.is_none() => command = Some(Command::Info),
                "index" if command.is_none() => command = Some(Command::Index),
                _ => {
                    return Err(
                        "unsupported command or option; this is the sealed snapshot candidate",
                    )
                }
            }
        }
        let data = absolute(data.ok_or("explicit --data-dir or WWN_MCP_DATA_DIR required")?)?
            .canonicalize()
            .map_err(|_| "selected data directory is unavailable")?;
        if !data.is_dir() {
            return Err("selected data directory is not a directory");
        }
        let manifest =
            absolute(manifest.ok_or("explicit --manifest or WWN_MCP_CORPUS_TOML required")?)?;
        let db = contained_override(
            &data,
            env_path("WWN_MCP_DB").unwrap_or_else(|| data.join("index.sqlite")),
        )?;
        let corpus_dir = contained_override(
            &data,
            env_path("WWN_MCP_CORPUS_DIR").unwrap_or_else(|| data.join("corpus")),
        )?;
        if std::fs::symlink_metadata(&corpus_dir)
            .is_ok_and(|meta| !meta.is_dir() || meta.file_type().is_symlink())
        {
            return Err("corpus directory is unsafe");
        }
        let model = env::var("WWN_MCP_MODEL").unwrap_or_else(|_| "BAAI/bge-small-en-v1.5".into());
        if model.is_empty() || model.len() > 128 {
            return Err("invalid model name");
        }
        let dim = env::var("WWN_MCP_EMBED_DIM")
            .unwrap_or_else(|_| "384".into())
            .parse::<usize>()
            .map_err(|_| "invalid embedding dimension")?;
        if !(1..=4096).contains(&dim) {
            return Err("invalid embedding dimension");
        }
        Ok((
            command.unwrap_or(Command::Serve),
            Self {
                data_dir: data,
                db,
                corpus_dir,
                manifest,
                model,
                dim,
            },
        ))
    }
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SourceKind {
    Git,
    WebMirror,
    Rustdoc,
    Local,
}
fn default_kind() -> SourceKind {
    SourceKind::Git
}
fn default_platform() -> Vec<String> {
    vec!["all".into()]
}
fn enabled() -> bool {
    true
}

#[derive(Debug, Deserialize)]
struct RawSource {
    name: Option<String>,
    project: Option<String>,
    #[serde(default = "default_kind")]
    kind: SourceKind,
    path: Option<PathBuf>,
    url: Option<String>,
    #[serde(rename = "ref")]
    revision: Option<String>,
    #[serde(default)]
    public: bool,
    #[serde(default)]
    include: Vec<String>,
    #[serde(default)]
    exclude: Vec<String>,
    #[serde(default = "default_platform")]
    platform: Vec<String>,
    stability: Option<String>,
    license: Option<String>,
    #[serde(default = "enabled")]
    enabled: bool,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Sources {
    Array(Vec<RawSource>),
    Table(BTreeMap<String, RawSource>),
}

#[derive(Debug, Deserialize)]
struct Manifest {
    source: Sources,
}

#[derive(Debug)]
pub struct Source {
    pub name: String,
    pub project: String,
    pub root: PathBuf,
    pub enabled: bool,
    pub kind: SourceKind,
    pub url: Option<String>,
    pub revision: Option<String>,
    pub public: bool,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub platform: Vec<String>,
    pub stability: Option<String>,
    pub license: Option<String>,
    #[cfg(unix)]
    root_handle: Option<File>,
}

pub struct Corpus {
    pub sources: BTreeMap<String, Source>,
}

pub fn valid_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value != "."
        && value != ".."
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
}

impl Corpus {
    pub fn load(settings: &Settings) -> Fallible<Self> {
        let meta = std::fs::symlink_metadata(&settings.manifest)
            .map_err(|_| "manifest missing or unreadable")?;
        if !meta.is_file() || meta.file_type().is_symlink() || meta.len() > MAX_MANIFEST {
            return Err("manifest must be a bounded regular file");
        }
        #[cfg(unix)]
        let file = {
            use rustix::fs::{open, Mode, OFlags};
            File::from(
                open(
                    &settings.manifest,
                    OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
                    Mode::empty(),
                )
                .map_err(|_| "manifest missing or unsafe")?,
            )
        };
        #[cfg(not(unix))]
        let file = File::open(&settings.manifest).map_err(|_| "manifest missing or unreadable")?;
        if !file
            .metadata()
            .map_err(|_| "manifest metadata unavailable")?
            .is_file()
        {
            return Err("manifest must be regular file");
        }
        let mut raw = Vec::new();
        file.take(MAX_MANIFEST + 1)
            .read_to_end(&mut raw)
            .map_err(|_| "manifest read failed")?;
        if raw.len() as u64 > MAX_MANIFEST {
            return Err("manifest size exceeds limit");
        }
        let manifest: Manifest =
            toml::from_str(std::str::from_utf8(&raw).map_err(|_| "manifest is not UTF-8")?)
                .map_err(|_| "invalid corpus manifest")?;
        let mut entries = match manifest.source {
            Sources::Array(v) => v
                .into_iter()
                .map(|s| (s.name.clone().unwrap_or_default(), s))
                .collect::<Vec<_>>(),
            Sources::Table(m) => m.into_iter().collect(),
        };
        if entries.is_empty() || entries.len() > MAX_SOURCES {
            return Err("invalid corpus source count");
        }
        let mut seen = BTreeSet::new();
        let mut result = BTreeMap::new();
        for (name, entry) in entries.drain(..) {
            if !valid_name(&name)
                || !seen.insert(name.clone())
                || entry.name.as_ref().is_some_and(|n| n != &name)
            {
                return Err("invalid or duplicate corpus source");
            }
            let project = entry.project.unwrap_or_else(|| name.clone());
            if !valid_name(&project) {
                return Err("invalid corpus project");
            }
            let root = match entry.kind {
                SourceKind::Local => {
                    let path = entry.path.unwrap_or_else(|| PathBuf::from("."));
                    if path.is_absolute() {
                        path
                    } else {
                        settings
                            .manifest
                            .parent()
                            .ok_or("manifest missing parent")?
                            .join(path)
                    }
                }
                _ => settings.corpus_dir.join(&name),
            };
            // Never admit an absent/moved root later in this session.
            #[cfg(unix)]
            let root_handle = if entry.enabled {
                admit_root(&root).ok()
            } else {
                None
            };
            result.insert(
                name.clone(),
                Source {
                    name,
                    project,
                    root,
                    enabled: entry.enabled,
                    kind: entry.kind,
                    url: entry.url,
                    revision: entry.revision,
                    public: entry.public,
                    include: entry.include,
                    exclude: entry.exclude,
                    platform: entry.platform,
                    stability: entry.stability,
                    license: entry.license,
                    #[cfg(unix)]
                    root_handle,
                },
            );
        }
        Ok(Self { sources: result })
    }

    pub fn enabled_source(&self, name: &str) -> Fallible<&Source> {
        self.sources
            .get(name)
            .filter(|s| s.enabled)
            .ok_or("unknown or disabled corpus source")
    }
}

/// Request path components are not operator paths. Reject even redundant
/// dot, separators, Windows-style separators and absolute names.
pub fn safe_relative(rel: &str) -> bool {
    !rel.is_empty()
        && rel.len() <= 1024
        && !rel.contains(['\\', '\0', ':'])
        && !rel.chars().any(char::is_control)
        && rel
            .split('/')
            .all(|p| !p.is_empty() && p != "." && p != ".." && p != ".git")
}

#[cfg(unix)]
fn admit_root(root: &Path) -> Fallible<File> {
    use rustix::fs::{open, openat, Mode, OFlags};
    use std::os::unix::fs::MetadataExt;
    use std::path::Component;

    // The configured source root is operator-owned; its final entry must
    // not be a symlink. Canonicalize its ancestry (e.g. macOS /var alias).
    let meta = std::fs::symlink_metadata(root).map_err(|_| "corpus root unavailable")?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err("unsafe corpus root");
    }
    let root = root.canonicalize().map_err(|_| "corpus root unavailable")?;
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut dir = open("/", flags, Mode::empty()).map_err(|_| "corpus root unavailable")?;
    // Walk from a held directory fd, not a check-then-open string. Every
    // intermediate and terminal request component is opened NOFOLLOW.
    for part in root.components() {
        match part {
            Component::RootDir => {}
            Component::Normal(name) => {
                dir = openat(&dir, name, flags, Mode::empty()).map_err(|_| "unsafe corpus root")?;
            }
            _ => return Err("unsafe corpus root"),
        }
    }
    let dir = File::from(dir);
    let opened = dir
        .metadata()
        .map_err(|_| "corpus root metadata unavailable")?;
    if opened.dev() != meta.dev() || opened.ino() != meta.ino() {
        return Err("corpus root changed during admission");
    }
    Ok(dir)
}

#[cfg(unix)]
pub fn read_rooted(source: &Source, rel: &str) -> Fallible<String> {
    use rustix::fs::{openat, Mode, OFlags};
    use std::os::unix::fs::MetadataExt;
    if !safe_relative(rel) {
        return Err("invalid document reference");
    }
    let root = source
        .root_handle
        .as_ref()
        .ok_or("corpus root not admitted at startup")?;
    let expected = root
        .metadata()
        .map_err(|_| "corpus root metadata unavailable")?;
    let current = std::fs::symlink_metadata(&source.root).map_err(|_| "corpus root unavailable")?;
    if !current.is_dir() || current.dev() != expected.dev() || current.ino() != expected.ino() {
        return Err("corpus root changed since admission");
    }
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut dir = root.try_clone().map_err(|_| "corpus root unavailable")?;
    let mut pieces = rel.split('/').peekable();
    loop {
        let part = pieces.next().ok_or("invalid document reference")?;
        if pieces.peek().is_some() {
            dir = File::from(
                openat(&dir, part, flags, Mode::empty())
                    .map_err(|_| "document path unavailable or unsafe")?,
            );
        } else {
            // NONBLOCK avoids hanging on malicious FIFOs; a regular file
            // descriptor is required before any read.
            let fd = openat(
                &dir,
                part,
                OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
                Mode::empty(),
            )
            .map_err(|_| "document path unavailable or unsafe")?;
            let mut file = File::from(fd);
            let meta = file
                .metadata()
                .map_err(|_| "document metadata unavailable")?;
            if !meta.is_file() || meta.nlink() != 1 || meta.len() > MAX_FILE {
                return Err("document must be a bounded regular file with one hard link");
            }
            let mut bytes = Vec::new();
            (&mut file)
                .take(MAX_FILE + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| "document read failed")?;
            if bytes.len() as u64 > MAX_FILE {
                return Err("document size exceeds limit");
            }
            let after = file
                .metadata()
                .map_err(|_| "document metadata unavailable")?;
            if (
                meta.dev(),
                meta.ino(),
                meta.len(),
                meta.mtime(),
                meta.mtime_nsec(),
                meta.ctime(),
                meta.ctime_nsec(),
                meta.nlink(),
            ) != (
                after.dev(),
                after.ino(),
                after.len(),
                after.mtime(),
                after.mtime_nsec(),
                after.ctime(),
                after.ctime_nsec(),
                after.nlink(),
            ) {
                return Err("document changed during read");
            }
            return String::from_utf8(bytes).map_err(|_| "document is not UTF-8");
        }
    }
}

#[cfg(not(unix))]
pub fn read_rooted(_: &Source, _: &str) -> Fallible<String> {
    Err("rooted file reads are not yet implemented safely on this host")
}
