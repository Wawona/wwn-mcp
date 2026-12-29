//! Actual subprocess writer, no private corpus, no network or live data.
#![cfg(any(target_os = "macos", target_os = "linux"))]
use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};
use tempfile::TempDir;

struct Fixture {
    root: TempDir,
}
impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("source")).unwrap();
        fs::create_dir(root.path().join("snapshot")).unwrap();
        Self { root }
    }
    fn path(&self, s: &str) -> PathBuf {
        self.root.path().join(s)
    }
    fn manifest(&self, files: &[&str]) {
        let includes = files
            .iter()
            .map(|p| format!("'{}'", p))
            .collect::<Vec<_>>()
            .join(",");
        fs::write(self.path("corpus.toml"),format!("[[source]]\nname='fixture'\nproject='wawona'\nkind='local'\npath='source'\ninclude=[{includes}]\nplatform=['all']\nstability='stable'\nlicense='MIT'\n")).unwrap();
    }
    fn command(&self, out: &str, command: &str) -> Command {
        let mut p = Command::new(env!("CARGO_BIN_EXE_wwn-mcp-rust"));
        p.env_clear()
            .current_dir(self.root.path())
            .arg("--data-dir")
            .arg(self.path(out))
            .arg("--manifest")
            .arg(self.path("corpus.toml"))
            .arg(command);
        p
    }
    fn index(&self, out: &str) -> Output {
        self.command(out, "index").output().unwrap()
    }
    fn success(&self, out: &str) -> Value {
        let result = self.index(out);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        serde_json::from_slice(&result.stdout).unwrap()
    }
    fn fail(&self, out: &str) {
        let v = self.index(out);
        assert!(
            !v.status.success(),
            "unexpected success: {:?}",
            String::from_utf8_lossy(&v.stdout)
        );
        assert!(v.stdout.is_empty());
    }
    fn clean(&self, out: &str) {
        let items: Vec<_> = fs::read_dir(self.path(out))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert!(
            !items
                .iter()
                .any(|n| n.to_string_lossy().starts_with(".wwn-index-stage-")),
            "staging remains: {items:?}"
        );
        assert!(!items
            .iter()
            .any(|n| n.to_string_lossy().ends_with("-journal")));
    }
    fn serve(&self, out: &str, calls: &[Value]) -> Vec<Value> {
        let mut child = self
            .command(out, "serve")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        writeln!(input,"{}",json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"writer-fixture","version":"1"}}})).unwrap();
        writeln!(
            input,
            "{}",
            json!({"jsonrpc":"2.0","method":"notifications/initialized"})
        )
        .unwrap();
        for v in calls {
            writeln!(input, "{v}").unwrap();
        }
        drop(input);
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }
}
fn tool(id: u32, name: &str, args: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":args}})
}
fn value(frames: &[Value], id: u32) -> Value {
    let row = frames.iter().find(|v| v["id"] == id).unwrap();
    assert_eq!(row["result"]["isError"], false, "{row}");
    serde_json::from_str(row["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
}
fn db_ids(path: &Path) -> Vec<(String, String, String)> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let result = db
        .prepare("SELECT chunk_id,path,content_hash FROM chunks ORDER BY path,chunk_id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    result
}
#[test]
fn actual_index_serve_rebuild_and_preserve_existing_snapshot() {
    let f = Fixture::new();
    f.manifest(&["guide.md", "main.rs", "wl.xml", "gone.txt"]);
    fs::write(f.path("source/guide.md"), "# Guide\nalpha\n").unwrap();
    fs::write(f.path("source/main.rs"), "fn alpha() {}\n").unwrap();
    fs::write(f.path("source/wl.xml"),"<protocol name='wayland'><interface name='wl_surface' version='1'><request name='commit'/></interface></protocol>\n").unwrap();
    fs::write(f.path("source/gone.txt"), "to be removed\n").unwrap();
    fs::write(f.path("source/unlisted.md"), "PRIVATE-UNLISTED-SENTINEL").unwrap();
    let receipt = f.success("snapshot");
    assert_eq!(receipt["chunks"], 4);
    assert_eq!(receipt["mode"], "full-rebuild-no-replacement");
    f.clean("snapshot");
    let original = fs::read(f.path("snapshot/index.sqlite")).unwrap();
    let ids = db_ids(&f.path("snapshot/index.sqlite"));
    let frames = f.serve(
        "snapshot",
        &[
            tool(2, "search_docs", json!({"query":"alpha"})),
            tool(3, "find_symbol", json!({"name":"alpha"})),
            tool(4, "get_protocol", json!({"name":"wayland"})),
            tool(5, "read_document", json!({"ref":"fixture/guide.md"})),
            tool(6, "list_projects", json!({})),
        ],
    );
    assert_eq!(value(&frames, 2)[0]["path"], "guide.md");
    assert_eq!(value(&frames, 3)[0]["path"], "main.rs");
    assert_eq!(value(&frames, 4)[0]["title"], "wl_surface");
    assert_eq!(value(&frames, 5)["text"], "# Guide\nalpha");
    assert_eq!(value(&frames, 6), json!([{"project":"wawona","chunks":4}]));
    assert!(!serde_json::to_string(&frames)
        .unwrap()
        .contains("PRIVATE-UNLISTED-SENTINEL"));
    // Same destination must refuse, even unchanged. New snapshot yields
    // deterministic IDs/content hashes; this is an explicit rebuild.
    f.fail("snapshot");
    assert_eq!(fs::read(f.path("snapshot/index.sqlite")).unwrap(), original);
    fs::create_dir(f.path("unchanged")).unwrap();
    f.success("unchanged");
    assert_eq!(db_ids(&f.path("unchanged/index.sqlite")), ids);
    fs::write(f.path("source/guide.md"), "# Guide\nbeta\n").unwrap();
    fs::remove_file(f.path("source/gone.txt")).unwrap();
    f.manifest(&["guide.md", "main.rs", "wl.xml"]);
    fs::create_dir(f.path("changed")).unwrap();
    f.success("changed");
    let changed = db_ids(&f.path("changed/index.sqlite"));
    assert_eq!(changed.len(), 3);
    assert!(!changed.iter().any(|r| r.1 == "gone.txt"));
    assert_ne!(
        changed.iter().find(|r| r.1 == "guide.md"),
        ids.iter().find(|r| r.1 == "guide.md")
    );
    assert_eq!(
        changed.iter().find(|r| r.1 == "main.rs"),
        ids.iter().find(|r| r.1 == "main.rs")
    );
    assert_eq!(fs::read(f.path("snapshot/index.sqlite")).unwrap(), original);
    let frames = f.serve(
        "changed",
        &[tool(2, "search_docs", json!({"query":"beta"}))],
    );
    assert_eq!(value(&frames, 2)[0]["snippet"], "# Guide\nbeta");
}
#[test]
fn failed_stage_rollback_refuses_missing_duplicate_glob_links_and_unsafe_destinations() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let f = Fixture::new();
    fs::write(f.path("source/ok.md"), "# Good\nalpha\n").unwrap();
    fs::write(
        f.path("source/dup.xml"),
        "<protocol name='x'><interface name='same'/><interface name='same'/></protocol>",
    )
    .unwrap();
    fs::write(f.path("outside.txt"), "SYNTHETIC-OUTSIDE").unwrap();
    symlink(f.path("outside.txt"), f.path("source/link.txt")).unwrap();
    fs::hard_link(f.path("outside.txt"), f.path("source/hard.txt")).unwrap();
    rustix::fs::mknodat(
        rustix::fs::CWD,
        f.path("source/fifo"),
        rustix::fs::FileType::Fifo,
        rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
        0,
    )
    .unwrap();
    for bad in [
        "missing.txt",
        "dup.xml",
        "link.txt",
        "hard.txt",
        "fifo",
        "../outside.txt",
        "*.txt",
        "ok.md",
    ] {
        f.manifest(&["ok.md", bad]);
        f.fail("snapshot");
        f.clean("snapshot");
        assert!(!f.path("snapshot/index.sqlite").exists(), "bad={bad}");
    }
    f.manifest(&["ok.md"]);
    fs::set_permissions(f.path("snapshot"), fs::Permissions::from_mode(0o777)).unwrap();
    f.fail("snapshot");
    assert!(!f.path("snapshot/index.sqlite").exists());
    fs::set_permissions(f.path("snapshot"), fs::Permissions::from_mode(0o700)).unwrap();
    symlink(f.path("outside.txt"), f.path("snapshot/index.sqlite")).unwrap();
    f.fail("snapshot");
    assert_eq!(
        fs::read_to_string(f.path("outside.txt")).unwrap(),
        "SYNTHETIC-OUTSIDE"
    );
    fs::remove_file(f.path("snapshot/index.sqlite")).unwrap();
    fs::write(f.path("snapshot/index.sqlite-wal"), "prior").unwrap();
    f.fail("snapshot");
    assert_eq!(
        fs::read_to_string(f.path("snapshot/index.sqlite-wal")).unwrap(),
        "prior"
    );
    fs::remove_file(f.path("snapshot/index.sqlite-wal")).unwrap();
    let dir = fs::File::open(f.path("snapshot")).unwrap();
    rustix::fs::flock(&dir, rustix::fs::FlockOperation::NonBlockingLockExclusive).unwrap();
    f.fail("snapshot");
    drop(dir);
    f.success("snapshot");
}

#[test]
fn cooperative_sigterm_discards_unpublished_stage() {
    let f = Fixture::new();
    let mut paths = Vec::new();
    for i in 0..400 {
        let name = format!("doc-{i:04}.md");
        fs::write(
            f.path(&format!("source/{name}")),
            format!("# File {i}\n{}", "alpha beta gamma ".repeat(1200)),
        )
        .unwrap();
        paths.push(name);
    }
    f.manifest(&paths.iter().map(String::as_str).collect::<Vec<_>>());
    let mut child = f
        .command("snapshot", "index")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let start = Instant::now();
    loop {
        if fs::read_dir(f.path("snapshot")).unwrap().any(|e| {
            e.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".wwn-index-stage-")
        }) {
            break;
        }
        assert!(
            child.try_wait().unwrap().is_none(),
            "index exited before interrupt fixture"
        );
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(1));
    }
    rustix::process::kill_process(
        rustix::process::Pid::from_raw(child.id() as i32).unwrap(),
        rustix::process::Signal::TERM,
    )
    .unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("interrupted"),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(!f.path("snapshot/index.sqlite").exists());
    f.clean("snapshot");
}
