//! Actual offline Git fixtures. Neither fixture commands nor product index
//! commands access the network or the user's Git configuration.
#![cfg(any(target_os = "macos", target_os = "linux"))]
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};
use tempfile::TempDir;
const URL: &str = "https://github.com/fixture/public.git";

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("/usr/bin/git")
        .env_clear()
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_ALLOW_PROTOCOL", "file")
        .env("GIT_TERMINAL_PROMPT", "0")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "fixture git failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}
struct Fixture {
    root: TempDir,
    first: String,
    second: String,
    blob: String,
    other_blob: String,
}
impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let base = root.path();
        let work = base.join("work");
        fs::create_dir(&work).unwrap();
        fs::create_dir_all(work.join("docs/deep")).unwrap();
        fs::create_dir_all(base.join("out/corpus")).unwrap();
        git(&work, &["init", "-q"]);
        git(&work, &["config", "user.name", "Fixture"]);
        git(&work, &["config", "user.email", "fixture@example.invalid"]);
        fs::write(work.join("docs/guide.md"), "# Guide\nPINNED-FIRST alpha\n").unwrap();
        fs::write(work.join("docs/deep/other.md"), "# Other\npublic beta\n").unwrap();
        fs::write(work.join("docs/skip.txt"), "NOT-SELECTED-SENTINEL").unwrap();
        fs::write(work.join("code.rs"), "fn alpha() {}\n").unwrap();
        git(&work, &["add", "."]);
        git(&work, &["commit", "--no-gpg-sign", "-qm", "first"]);
        let first = git(&work, &["rev-parse", "HEAD"]);
        let blob = git(&work, &["rev-parse", "HEAD:docs/guide.md"]);
        fs::write(
            work.join("docs/guide.md"),
            "# Guide\nMUTABLE-HEAD-SENTINEL\n",
        )
        .unwrap();
        fs::write(base.join("outside.txt"), "PRIVATE-OUTSIDE-SENTINEL").unwrap();
        symlink(base.join("outside.txt"), work.join("docs/link.md")).unwrap();
        git(&work, &["add", "."]);
        git(
            &work,
            &[
                "update-index",
                "--add",
                "--cacheinfo",
                &format!("160000,{first},docs/gitlink"),
            ],
        );
        git(&work, &["commit", "--no-gpg-sign", "-qm", "second"]);
        let second = git(&work, &["rev-parse", "HEAD"]);
        let other_blob = git(&work, &["rev-parse", "HEAD:docs/guide.md"]);
        git(
            base,
            &[
                "clone",
                "--bare",
                "--no-hardlinks",
                "-q",
                "work",
                "out/corpus/public",
            ],
        );
        let bare = base.join("out/corpus/public");
        git(&bare, &["config", "remote.origin.url", URL]);
        Self {
            root,
            first,
            second,
            blob,
            other_blob,
        }
    }
    fn path(&self, s: &str) -> PathBuf {
        self.root.path().join(s)
    }
    fn manifest(&self, rev: &str, url: &str, public: bool, paths: &[&str]) {
        let paths = serde_json::to_string(paths).unwrap();
        fs::write(self.path("manifest.toml"),format!("[[source]]\nname='public'\nproject='wawona'\nkind='git'\npublic={public}\nurl={url:?}\nref={rev:?}\ninclude={paths}\n")).unwrap();
    }
    fn command(&self, command: &str) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_wwn-mcp-rust"));
        cmd.env_clear()
            .arg("--data-dir")
            .arg(self.path("out"))
            .arg("--manifest")
            .arg(self.path("manifest.toml"))
            .arg(command);
        cmd
    }
    fn index(&self) -> Output {
        self.command("index").output().unwrap()
    }
    fn fail(&self) {
        let out = self.index();
        assert!(
            !out.status.success(),
            "unexpected index success: {}",
            String::from_utf8_lossy(&out.stdout)
        );
        assert!(out.stdout.is_empty());
        let s = String::from_utf8_lossy(&out.stderr);
        assert!(
            !s.contains("PRIVATE-OUTSIDE-SENTINEL")
                && !s.contains("MUTABLE-HEAD-SENTINEL")
                && !s.contains("secret-token")
                && !s.contains(self.root.path().to_str().unwrap())
        );
        assert!(!self.path("out/index.sqlite").exists());
        assert!(!fs::read_dir(self.path("out")).unwrap().any(|e| e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".wwn-index-stage-")));
    }
    fn succeed(&self) -> Value {
        let out = self.index();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }
}

#[test]
fn pinned_git_objects_glob_and_citations_ignore_mutable_head() {
    let f = Fixture::new();
    // A malicious replacement ref in the original mirror must not affect
    // admission; its refs/config are not used by the isolated Git context.
    let replacement = f.path("out/corpus/public/refs/replace");
    fs::create_dir_all(&replacement).unwrap();
    fs::write(replacement.join(&f.first), format!("{}\n", f.second)).unwrap();
    f.manifest(&f.first, URL, true, &["docs/**/*.md", "code.rs"]);
    let receipt = f.succeed();
    assert_eq!(receipt["files"], 3);
    let db = rusqlite::Connection::open_with_flags(
        f.path("out/index.sqlite"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let rows: Vec<(String, String, String)> = db
        .prepare("SELECT path,text,url FROM chunks ORDER BY rowid")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        rows.iter().map(|r| r.0.as_str()).collect::<Vec<_>>(),
        ["docs/deep/other.md", "docs/guide.md", "code.rs"]
    );
    assert!(rows[1].1.contains("PINNED-FIRST"));
    assert!(!rows[1].1.contains("MUTABLE-HEAD"));
    assert_eq!(
        rows[1].2,
        format!(
            "https://github.com/fixture/public/blob/{}/docs/guide.md",
            f.first
        )
    );
    let sha: String = db
        .query_row("SELECT value FROM meta WHERE key='source_shas'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&sha).unwrap(),
        json!({"public":f.first})
    );
    let chunk: String = db
        .query_row(
            "SELECT chunk_id FROM chunks WHERE path='docs/guide.md'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    drop(db);
    let mut child = f
        .command("serve")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for frame in [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"pinned","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"search_docs","arguments":{"query":"alpha"}}}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"read_document","arguments":{"ref":chunk}}}),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"read_document","arguments":{"ref":"public/config"}}}),
    ] {
        writeln!(input, "{frame}").unwrap();
    }
    drop(input);
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let frames: Vec<Value> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(frames[1]["result"]["isError"], false);
    assert_eq!(frames[2]["result"]["isError"], false);
    assert_eq!(frames[3]["result"]["isError"], true);
    let all = serde_json::to_string(&frames).unwrap();
    assert!(all.contains("PINNED-FIRST"));
    assert!(
        !all.contains("MUTABLE-HEAD")
            && !all.contains("PRIVATE-OUTSIDE")
            && !all.contains("NOT-SELECTED")
            && !all.contains(f.root.path().to_str().unwrap())
    );
}

#[test]
fn rejects_unpinned_or_private_origin_paths_gitlinks_mirror_extensions_and_corrupt_objects() {
    let f = Fixture::new();
    for (rev, url, public, paths) in [
        ("HEAD".to_owned(), URL, true, vec!["docs/guide.md"]),
        (f.first[..7].to_owned(), URL, true, vec!["docs/guide.md"]),
        ("a".repeat(40), URL, true, vec!["docs/guide.md"]),
        (f.blob.clone(), URL, true, vec!["docs/guide.md"]),
        (f.first.clone(), URL, true, vec!["docs/**/*.xml"]),
        (f.first.clone(), URL, false, vec!["docs/guide.md"]),
        (
            f.first.clone(),
            "https://github.com/fixture/public.git?secret-token=x",
            true,
            vec!["docs/guide.md"],
        ),
        (
            f.first.clone(),
            "https://github.com/fixture/public.git#secret-token",
            true,
            vec!["docs/guide.md"],
        ),
        (
            f.first.clone(),
            "https://secret-token@github.com/fixture/public.git",
            true,
            vec!["docs/guide.md"],
        ),
        (
            f.first.clone(),
            "file:///private/path",
            true,
            vec!["docs/guide.md"],
        ),
        (
            f.first.clone(),
            "https://github.com/fixture/other.git",
            true,
            vec!["docs/guide.md"],
        ),
        (f.first.clone(), URL, true, vec!["../outside.txt"]),
        (
            f.first.clone(),
            URL,
            true,
            vec!["docs/**/*.md", "docs/guide.md"],
        ),
        (f.first.clone(), URL, true, vec!["docs/*.md"]),
        (f.second.clone(), URL, true, vec!["docs/link.md"]),
        (f.second.clone(), URL, true, vec!["docs/gitlink"]),
        (f.second.clone(), URL, true, vec!["docs/gitlink/file.md"]),
        (f.second.clone(), URL, true, vec!["docs/**/*.md"]),
    ] {
        f.manifest(&rev, url, public, &paths);
        f.fail();
    }
    f.manifest(&f.first, URL, true, &["docs/guide.md"]);
    let config = f.path("out/corpus/public/config");
    let original = fs::read(&config).unwrap();
    fs::OpenOptions::new()
        .append(true)
        .open(&config)
        .unwrap()
        .write_all(b"\n[include]\npath=/tmp/secret-token\n")
        .unwrap();
    f.fail();
    fs::write(&config, &original).unwrap();
    let alternates = f.path("out/corpus/public/objects/info/alternates");
    fs::write(
        &alternates,
        f.path("outside.txt").to_string_lossy().as_bytes(),
    )
    .unwrap();
    f.fail();
    fs::remove_file(&alternates).unwrap();
    let blob = f.path(&format!(
        "out/corpus/public/objects/{}/{}",
        &f.blob[..2],
        &f.blob[2..]
    ));
    let saved = fs::read(&blob).unwrap();
    let other = f.path(&format!(
        "out/corpus/public/objects/{}/{}",
        &f.other_blob[..2],
        &f.other_blob[2..]
    ));
    fs::remove_file(&blob).unwrap();
    symlink(&other, &blob).unwrap();
    f.fail();
    fs::remove_file(&blob).unwrap();
    fs::hard_link(&other, &blob).unwrap();
    f.fail();
    fs::remove_file(&blob).unwrap();
    // A different valid compressed object at the pinned blob pathname
    // cannot pass independent object identity verification.
    fs::copy(&other, &blob).unwrap();
    f.fail();
    fs::remove_file(&blob).unwrap();
    fs::write(&blob, saved).unwrap();
    f.succeed();
}
#[test]
fn pinned_git_pack_objects_are_read_without_network_or_workspace() {
    let f = Fixture::new();
    let bare = f.path("out/corpus/public");
    git(&bare, &["repack", "-ad", "-n"]);
    assert!(fs::read_dir(bare.join("objects/pack")).unwrap().any(|e| e
        .unwrap()
        .file_name()
        .to_string_lossy()
        .ends_with(".pack")));
    f.manifest(&f.first, URL, true, &["docs/guide.md"]);
    let result = f.succeed();
    assert_eq!(result["chunks"], 1);
}

fn raw_object(bare: &Path, kind: &str, bytes: &[u8]) -> String {
    let mut child = Command::new("/usr/bin/git")
        .env_clear()
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_ALLOW_PROTOCOL", "")
        .current_dir(bare)
        .args(["hash-object", "-t", kind, "--literally", "-w", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(bytes).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}
fn raw_sha(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}
#[test]
fn malformed_duplicate_tree_and_glob_expansion_cap_fail_closed() {
    let f = Fixture::new();
    let bare = f.path("out/corpus/public");
    let blob = raw_sha(&f.blob);
    let mut duplicate = Vec::new();
    for _ in 0..2 {
        duplicate.extend_from_slice(b"100644 same.md\0");
        duplicate.extend_from_slice(&blob);
    }
    let tree = raw_object(&bare, "tree", &duplicate);
    let commit=raw_object(&bare,"commit",format!("tree {tree}\nauthor Fixture <fixture@example.invalid> 1000 +0000\ncommitter Fixture <fixture@example.invalid> 1000 +0000\n\nfixture\n").as_bytes());
    f.manifest(&commit, URL, true, &["same.md"]);
    f.fail();

    // 1,025 references to a single actual blob: inexpensive to construct,
    // genuinely exceeds the deterministic discovery budget.
    let mut oversized = Vec::new();
    for n in 0..1025 {
        oversized.extend_from_slice(format!("100644 doc-{n:04}.md\0").as_bytes());
        oversized.extend_from_slice(&blob);
    }
    let subtree = raw_object(&bare, "tree", &oversized);
    let mut parent = b"40000 docs\0".to_vec();
    parent.extend_from_slice(&raw_sha(&subtree));
    let tree = raw_object(&bare, "tree", &parent);
    let commit=raw_object(&bare,"commit",format!("tree {tree}\nauthor Fixture <fixture@example.invalid> 1000 +0000\ncommitter Fixture <fixture@example.invalid> 1000 +0000\n\nfixture cap\n").as_bytes());
    f.manifest(&commit, URL, true, &["docs/**/*.md"]);
    f.fail();
}
