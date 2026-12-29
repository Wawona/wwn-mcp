//! Explicit sealed patch inventory ingestion. The legacy scanner is not used:
//! no fallback to sibling repositories, no file-path resolution from entries,
//! no arbitrary live corpus traversal.
use crate::config::{self, Corpus, Fallible, Settings};
use serde::{
    de::{MapAccess, Visitor},
    Deserialize, Serialize,
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt, fs,
    io::Read,
    path::{Path, PathBuf},
};

const MAX_INVENTORY: u64 = 262_144;
const MAX_ENTRIES: usize = 512;
const MAX_PATHS: usize = 512;
const PATCH_SOURCES: [&str; 8] = [
    "wawona",
    "wawona-git",
    "wwn-toolchain",
    "wwn-zsh",
    "iLand",
    "wwn-waypipe",
    "wwn-coreutils",
    "wwn-apt",
];
const PLATFORMS: [&str; 9] = [
    "ios", "ipados", "tvos", "watchos", "visionos", "macos", "android", "wearos", "linux",
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatchArgs {
    pub software: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    repo: String,
    key: String,
    software: String,
    category: String,
    name: String,
    platforms: Vec<String>,
    patch_files: Vec<String>,
    inline_patches: Vec<String>,
    recipes: Vec<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawInventory {
    count: usize,
    entries: Entries,
}
struct Entries(Vec<(String, Entry)>);
impl<'de> Deserialize<'de> for Entries {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct EntryMap;
        impl<'de> Visitor<'de> for EntryMap {
            type Value = Entries;
            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("unique bounded patch inventory entries")
            }
            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Entries, M::Error> {
                let mut seen = BTreeSet::new();
                let mut entries = Vec::new();
                while let Some((key, value)) = map.next_entry::<String, Entry>()? {
                    if entries.len() >= MAX_ENTRIES || !seen.insert(key.clone()) {
                        return Err(serde::de::Error::custom(
                            "duplicate or excessive inventory entries",
                        ));
                    }
                    entries.push((key, value));
                }
                Ok(Entries(entries))
            }
        }
        deserializer.deserialize_map(EntryMap)
    }
}

pub struct Inventory {
    state: State,
}
enum State {
    Missing,
    Invalid(&'static str),
    Ready(Identity, Vec<Entry>),
}
struct Identity {
    path: PathBuf,
    metadata: fs::Metadata,
}
impl Identity {
    fn capture(path: &Path) -> Fallible<Self> {
        let metadata =
            fs::symlink_metadata(path).map_err(|_| "patch inventory missing or unreadable")?;
        if !metadata.is_file()
            || metadata.file_type().is_symlink()
            || metadata.len() > MAX_INVENTORY
        {
            return Err("patch inventory must be a bounded regular file");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if metadata.nlink() != 1 {
                return Err("patch inventory must have one hard link");
            }
        }
        Ok(Self {
            path: path.to_owned(),
            metadata,
        })
    }
    fn matches(&self, other: &fs::Metadata) -> bool {
        if !other.is_file()
            || self.metadata.len() != other.len()
            || self.metadata.modified().ok() != other.modified().ok()
        {
            return false;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let a = &self.metadata;
            if (a.dev(), a.ino(), a.ctime(), a.ctime_nsec(), a.nlink())
                != (
                    other.dev(),
                    other.ino(),
                    other.ctime(),
                    other.ctime_nsec(),
                    other.nlink(),
                )
            {
                return false;
            }
        }
        true
    }
    fn verify(&self) -> Fallible<()> {
        let now = Self::capture(&self.path)?;
        if !self.matches(&now.metadata) {
            return Err("patch inventory changed since admission");
        }
        Ok(())
    }
}

fn patch_filename(path: &str) -> bool {
    let filename = path.rsplit('/').next().unwrap_or_default();
    filename.ends_with(".patch")
        || filename.ends_with("-patched-src.nix")
        || filename.ends_with("Cargo.lock.patched")
        || (filename.starts_with("patch-")
            && (filename.ends_with(".sh") || filename.ends_with(".py")))
}
impl Entry {
    fn validate(&self, key: &str) -> Fallible<()> {
        if !config::valid_name(&self.repo)
            || !config::valid_name(&self.name)
            || !matches!(self.category.as_str(), "libs" | "clients" | "wawona")
            || self.software != format!("{}/{}", self.category, self.name)
            || self.key != format!("{}/{}", self.repo, self.software)
            || self.key != key
        {
            return Err("invalid patch entry identity");
        }
        if self.platforms.len() > PLATFORMS.len()
            || self.platforms.windows(2).any(|p| p[0] >= p[1])
            || self
                .platforms
                .iter()
                .any(|p| !PLATFORMS.contains(&p.as_str()))
        {
            return Err("invalid patch platform metadata");
        }
        let expected = format!("{}/dependencies/{}", self.repo, self.software);
        let valid_path = |p: &str| {
            config::safe_relative(p)
                && (p == expected
                    || p.strip_prefix(&expected)
                        .is_some_and(|tail| tail.starts_with('/')))
        };
        for paths in [&self.patch_files, &self.inline_patches, &self.recipes] {
            if paths.len() > MAX_PATHS
                || paths.iter().any(|p| !valid_path(p))
                || paths.iter().collect::<BTreeSet<_>>().len() != paths.len()
            {
                return Err("invalid patch artifact path or duplicate");
            }
        }
        if self.patch_files.is_empty() && self.inline_patches.is_empty()
            || self.patch_files.iter().any(|p| !patch_filename(p))
            || self.recipes.iter().any(|p| !p.ends_with(".nix"))
            || self
                .inline_patches
                .iter()
                .any(|p| !p.ends_with(".nix") || !self.recipes.contains(p))
            || self
                .patch_files
                .iter()
                .any(|p| p.ends_with(".nix") && !self.recipes.contains(p))
            || self
                .patch_files
                .iter()
                .any(|p| self.inline_patches.contains(p))
        {
            return Err("invalid patch artifact classification");
        }
        Ok(())
    }
    fn listed(&self) -> Value {
        json!({"repo":self.repo,"key":self.key,"software":self.software,"category":self.category,"name":self.name,
            "platforms":self.platforms,"patch_files":self.patch_files,"inline_patches":self.inline_patches})
    }
    fn matched(&self) -> Value {
        json!({"repo":self.repo,"key":self.key,"name":self.name,"platforms":self.platforms})
    }
}

/// Legacy repo keys omit '-git'. If an enabled and disabled known source
/// alias normalize to the same repo, the legacy inventory cannot prove
/// which source produced the entry, so withhold that repo too.
fn authorized_repos(corpus: &Corpus) -> BTreeSet<String> {
    let mut enabled = BTreeSet::new();
    let mut disabled = BTreeSet::new();
    for source in corpus.sources.values() {
        if !PATCH_SOURCES.contains(&source.name.as_str()) {
            continue;
        }
        let repo = source
            .name
            .strip_suffix("-git")
            .unwrap_or(&source.name)
            .to_owned();
        if source.enabled {
            enabled.insert(repo);
        } else {
            disabled.insert(repo);
        }
    }
    enabled.retain(|repo| !disabled.contains(repo));
    enabled
}

#[cfg(unix)]
fn read_inventory(identity: &Identity) -> Fallible<Vec<u8>> {
    use rustix::fs::{open, Mode, OFlags};
    let fd = open(
        &identity.path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|_| "patch inventory unavailable or unsafe")?;
    let mut file = fs::File::from(fd);
    let meta = file
        .metadata()
        .map_err(|_| "patch inventory metadata unavailable")?;
    if !identity.matches(&meta) {
        return Err("patch inventory changed during admission");
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take(MAX_INVENTORY + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "patch inventory read failed")?;
    if bytes.len() as u64 > MAX_INVENTORY
        || !identity.matches(
            &file
                .metadata()
                .map_err(|_| "patch inventory metadata unavailable")?,
        )
    {
        return Err("patch inventory exceeded limit or changed");
    }
    identity.verify()?;
    Ok(bytes)
}
#[cfg(not(unix))]
fn read_inventory(_: &Identity) -> Fallible<Vec<u8>> {
    Err("safe native patch inventory read unavailable on this host")
}

impl Inventory {
    pub fn load(settings: &Settings, corpus: &Corpus) -> Self {
        let path = settings.data_dir.join("patch_inventory.json");
        if fs::symlink_metadata(&path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
            return Self {
                state: State::Missing,
            };
        }
        let load = || -> Fallible<(Identity, Vec<Entry>)> {
            let identity = Identity::capture(&path)?;
            let bytes = read_inventory(&identity)?;
            let raw: RawInventory =
                serde_json::from_slice(&bytes).map_err(|_| "malformed sealed patch inventory")?;
            if raw.count != raw.entries.0.len() {
                return Err("patch inventory count mismatch");
            }
            let allowed = authorized_repos(corpus);
            let mut entries = Vec::new();
            for (key, entry) in raw.entries.0 {
                if !allowed.contains(&entry.repo) {
                    continue;
                }
                entry.validate(&key)?;
                entries.push(entry);
            }
            identity.verify()?;
            Ok((identity, entries))
        };
        Self {
            state: match load() {
                Ok((identity, entries)) => State::Ready(identity, entries),
                Err(reason) => State::Invalid(reason),
            },
        }
    }
    fn entries(&self) -> Fallible<&[Entry]> {
        match &self.state{
            State::Missing=>Err("sealed patch inventory missing; supply patch_inventory.json in selected data directory"),
            State::Invalid(reason)=>Err(reason),
            State::Ready(identity,entries)=>{identity.verify()?;Ok(entries)}
        }
    }
    pub fn status(&self) -> Value {
        match self.entries() {
            Ok(entries) => {
                json!({"state":if entries.is_empty(){"empty"}else{"readable"},"count":entries.len(),"source":"operator-selected-sealed-inventory","runtime_support_claim":false})
            }
            Err(reason) => {
                json!({"state":if matches!(self.state,State::Missing){"missing"}else{"invalid"},"error":reason})
            }
        }
    }
    pub fn resource(&self) -> Fallible<Value> {
        let entries = self.entries()?;
        let values: BTreeMap<&str, &Entry> = entries.iter().map(|e| (e.key.as_str(), e)).collect();
        Ok(json!({"count":entries.len(),"entries":values}))
    }
    pub fn list(&self) -> Fallible<Value> {
        Ok(json!(self
            .entries()?
            .iter()
            .map(Entry::listed)
            .collect::<Vec<_>>()))
    }
    pub fn get(&self, software: &str) -> Fallible<Value> {
        if software.is_empty()
            || software.len() > 384
            || software.split('/').count() > 3
            || !software.split('/').all(config::valid_name)
        {
            return Err("invalid patched software reference");
        }
        let entries = self.entries()?;
        if let Some(entry) = entries.iter().find(|e| e.key == software) {
            return serde_json::to_value(entry).map_err(|_| "patch entry unavailable");
        }
        let qualified = software
            .split_once('/')
            .filter(|(repo, _)| !matches!(*repo, "libs" | "clients" | "wawona"));
        let matches: Vec<_> = if let Some((repo, tail)) = qualified {
            entries
                .iter()
                .filter(|e| e.repo == repo && (e.name == tail || e.software == tail))
                .collect()
        } else {
            entries
                .iter()
                .filter(|e| e.name == software || e.software == software)
                .collect()
        };
        match matches.as_slice() {
            [entry] => serde_json::to_value(entry).map_err(|_| "patch entry unavailable"),
            [] => {
                let mut available: Vec<_> = entries
                    .iter()
                    .map(|e| format!("{}/{}", e.repo, e.name))
                    .collect();
                available.sort();
                Ok(
                    json!({"error":format!("no patched software named '{software}'"),"available":available}),
                )
            }
            _ => Ok(
                json!({"ambiguous":true,"software":software,"matches":matches.iter().map(|e|e.matched()).collect::<Vec<_>>()}),
            ),
        }
    }
}
