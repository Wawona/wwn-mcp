use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use tempfile::TempDir;

struct Fixture {
    root: TempDir,
}
impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("checkout")).unwrap();
        fs::write(
            root.path().join("corpus.toml"),
            r#"
[[source]]
name = "fixture"
project = "wawona"
kind = "local"
path = "checkout"
platform = ["all"]
[[source]]
name = "disabled"
project = "wawona"
kind = "git"
enabled = false
"#,
        )
        .unwrap();
        Self { root }
    }
    fn path(&self, rel: &str) -> PathBuf {
        self.root.path().join(rel)
    }
    fn db(&self) -> Connection {
        let db = Connection::open(self.path("index.sqlite")).unwrap();
        db.execute_batch("
            CREATE TABLE chunks (rowid INTEGER PRIMARY KEY AUTOINCREMENT,chunk_id TEXT UNIQUE NOT NULL,project TEXT,source TEXT,path TEXT,kind TEXT,lang TEXT,title TEXT,text TEXT,start_line INTEGER,end_line INTEGER,url TEXT,license TEXT,tags TEXT,content_hash TEXT,embedding BLOB);
            CREATE VIRTUAL TABLE chunks_fts USING fts5(chunk_id UNINDEXED,title,text);
            CREATE TABLE meta (key TEXT PRIMARY KEY,value TEXT);
            INSERT INTO meta VALUES ('last_indexed','fixture-only');
            INSERT INTO meta VALUES ('source_shas','{\"fixture\":\"0123456789abcdef\"}');
        ").unwrap();
        db
    }
    fn add_document(db: &Connection, id: &str, source: &str, path: &str, text: &str) {
        db.execute("INSERT INTO chunks(chunk_id,project,source,path,kind,text,start_line,end_line,url) VALUES(?1,'wawona',?2,?3,'docs',?4,1,3,'https://example.invalid/public-fixture')",
            params![id,source,path,text]).unwrap();
    }
    fn process(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_wwn-mcp-rust"));
        cmd.env_clear()
            .current_dir(self.root.path())
            .arg("--data-dir")
            .arg(self.root.path())
            .arg("--manifest")
            .arg(self.path("corpus.toml"));
        cmd
    }
    fn run(&self, messages: &[Value]) -> Vec<Value> {
        let lines = messages
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        self.run_raw(lines.as_bytes()).1
    }
    fn run_raw(&self, bytes: &[u8]) -> (Output, Vec<Value>) {
        let mut child = self
            .process()
            .arg("serve")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(bytes).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "server failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let frames = std::str::from_utf8(&out.stdout)
            .unwrap()
            .lines()
            .map(|line| {
                let v: Value = serde_json::from_str(line).expect("stdout must be JSON-RPC only");
                assert_eq!(v["jsonrpc"], "2.0");
                v
            })
            .collect();
        (out, frames)
    }
}

fn request(id: u32, method: &str, params: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
}
fn init(version: &str) -> Value {
    request(
        1,
        "initialize",
        json!({"protocolVersion":version,"capabilities":{},"clientInfo":{"name":"fixture","version":"1"}}),
    )
}
fn initialized() -> Value {
    json!({"jsonrpc":"2.0","method":"notifications/initialized"})
}
fn tool(id: u32, name: &str, args: Value) -> Value {
    request(id, "tools/call", json!({"name":name,"arguments":args}))
}
fn status(id: u32) -> Value {
    request(id, "resources/read", json!({"uri":"wwn://status"}))
}
fn frame(frames: &[Value], id: u32) -> &Value {
    frames
        .iter()
        .find(|v| v["id"] == id)
        .unwrap_or_else(|| panic!("missing response {id}"))
}
fn tool_json(frames: &[Value], id: u32) -> Value {
    let result = &frame(frames, id)["result"];
    assert_eq!(result["isError"], false);
    serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
}
fn status_json(frames: &[Value], id: u32) -> Value {
    serde_json::from_str(
        frame(frames, id)["result"]["contents"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap()
}
fn tool_error(frames: &[Value], id: u32) {
    assert_eq!(frame(frames, id)["result"]["isError"], true);
}

#[test]
fn public_host_handshake_and_actual_read_only_tools() {
    let f = Fixture::new();
    fs::write(f.path("checkout/guide.md"), "alpha\nbeta\ngamma\n").unwrap();
    let db = f.db();
    Fixture::add_document(&db, "chunk-1", "fixture", "guide.md", "alpha\nbeta\ngamma");
    drop(db);
    let before = fs::read(f.path("index.sqlite")).unwrap();
    let frames = f.run(&[
        init("2024-11-05"),
        initialized(),
        request(2, "ping", json!({})),
        request(3, "tools/list", json!({})),
        request(4, "resources/list", json!({})),
        status(5),
        tool(6, "list_projects", json!({})),
        tool(7, "read_document", json!({"ref":"chunk-1"})),
        tool(
            8,
            "read_document",
            json!({"ref":"fixture/guide.md","start":2,"end":3}),
        ),
        tool(9, "search", json!({"query":"alpha"})),
        request(10, "resources/read", json!({"uri":"wwn://patches"})),
        request(11, "resources/templates/list", json!({})),
    ]);
    assert_eq!(frames.len(), 11);
    assert_eq!(frame(&frames, 1)["result"]["serverInfo"]["name"], "wwn-mcp");
    assert_eq!(frame(&frames, 1)["result"]["protocolVersion"], "2024-11-05");
    assert_eq!(frame(&frames, 2)["result"], json!({}));
    let tools = frame(&frames, 3)["result"]["tools"].as_array().unwrap();
    let names: Vec<_> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["list_projects", "read_document"]);
    assert_eq!(tools[1]["inputSchema"]["required"], json!(["ref"]));
    assert_eq!(
        frame(&frames, 4)["result"]["resources"][0]["uri"],
        "wwn://status"
    );
    let status = status_json(&frames, 5);
    assert_eq!(status["state"], "readable");
    assert_eq!(status["chunks"], 1);
    assert_eq!(status["by_project"], json!({"wawona":1}));
    assert_eq!(status["read_only"], true);
    assert_eq!(status["embed_backend"], "not-implemented");
    assert_eq!(status["last_indexed"], "fixture-only");
    assert_eq!(
        tool_json(&frames, 6),
        json!([{"project":"wawona","chunks":1}])
    );
    assert_eq!(tool_json(&frames, 7)["text"], "alpha\nbeta\ngamma");
    assert_eq!(tool_json(&frames, 7)["lines"], json!([1, 3]));
    assert_eq!(
        tool_json(&frames, 8),
        json!({"path":"guide.md","source":"fixture","lines":[2,3],"text":"beta\ngamma"})
    );
    assert_eq!(frame(&frames, 9)["error"]["code"], -32602);
    assert_eq!(frame(&frames, 10)["error"]["code"], -32002);
    assert_eq!(frame(&frames, 11)["result"]["resourceTemplates"], json!([]));
    assert_eq!(fs::read(f.path("index.sqlite")).unwrap(), before);
    for suffix in ["-wal", "-shm", "-journal"] {
        assert!(!f.path(&format!("index.sqlite{suffix}")).exists());
    }
}

#[cfg(unix)]
#[test]
fn indexed_document_path_cannot_escape_or_follow_links() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    fs::write(f.path("outside.txt"), "SYNTHETIC-OUTSIDE-SENTINEL").unwrap();
    fs::create_dir(f.path("outside")).unwrap();
    fs::write(f.path("outside/marker.txt"), "SYNTHETIC-OUTSIDE-SENTINEL").unwrap();
    fs::write(
        f.path("checkout/unindexed.txt"),
        "SYNTHETIC-UNINDEXED-SENTINEL",
    )
    .unwrap();
    fs::write(f.path("checkout/good.txt"), "inside").unwrap();
    symlink(f.path("outside.txt"), f.path("checkout/link.txt")).unwrap();
    symlink(f.path("outside"), f.path("checkout/link-dir")).unwrap();
    symlink(
        f.path("checkout/good.txt"),
        f.path("checkout/inside-link.txt"),
    )
    .unwrap();
    fs::hard_link(f.path("outside.txt"), f.path("checkout/hard.txt")).unwrap();
    let db = f.db();
    for (i, path) in [
        "link.txt",
        "link-dir/marker.txt",
        "inside-link.txt",
        "hard.txt",
        "../outside.txt",
        "good.txt",
    ]
    .iter()
    .enumerate()
    {
        Fixture::add_document(
            &db,
            &format!("chunk-{i}"),
            "fixture",
            path,
            "indexed-fixture",
        );
    }
    Fixture::add_document(
        &db,
        "disabled-chunk",
        "disabled",
        "good.txt",
        "SYNTHETIC-DISABLED",
    );
    drop(db);
    let mut reqs = vec![init("2025-11-25"), initialized()];
    let bad = [
        "fixture/../outside.txt",
        "fixture//good.txt",
        "fixture/./good.txt",
        "fixture/link.txt",
        "fixture/link-dir/marker.txt",
        "fixture/inside-link.txt",
        "fixture/hard.txt",
        "fixture/unindexed.txt",
        "fixture/..\\outside.txt",
        "fixture/.git/config",
        "disabled-chunk",
        "chunk-4",
    ];
    for (i, r) in bad.iter().enumerate() {
        reqs.push(tool(i as u32 + 2, "read_document", json!({"ref":r})));
    }
    reqs.push(tool(20, "read_document", json!({"ref":"fixture/good.txt"})));
    let (raw, frames) = f.run_raw(
        (reqs
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n")
            + "\n")
            .as_bytes(),
    );
    for i in 0..bad.len() {
        tool_error(&frames, i as u32 + 2);
    }
    assert_eq!(tool_json(&frames, 20)["text"], "inside");
    let stdout = String::from_utf8(raw.stdout).unwrap();
    assert!(!stdout.contains("SYNTHETIC-OUTSIDE-SENTINEL"));
    assert!(!stdout.contains("SYNTHETIC-UNINDEXED-SENTINEL"));
    assert!(!stdout.contains("SYNTHETIC-DISABLED"));
}

#[cfg(unix)]
#[test]
fn symlink_root_and_fifo_are_rejected_without_reading() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    let db = f.db();
    Fixture::add_document(&db, "fifo", "fixture", "fifo", "synthetic");
    Fixture::add_document(&db, "file", "fixture", "good.txt", "synthetic");
    drop(db);
    let fifo = f.path("checkout/fifo");
    rustix::fs::mknodat(
        rustix::fs::CWD,
        &fifo,
        rustix::fs::FileType::Fifo,
        rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
        0,
    )
    .unwrap();
    let data = f.run(&[
        init("2025-11-25"),
        initialized(),
        tool(2, "read_document", json!({"ref":"fixture/fifo"})),
    ]);
    tool_error(&data, 2);
    fs::rename(f.path("checkout"), f.path("elsewhere")).unwrap();
    fs::write(f.path("elsewhere/good.txt"), "SYNTHETIC-ROOT-SENTINEL").unwrap();
    symlink(f.path("elsewhere"), f.path("checkout")).unwrap();
    let data = f.run(&[
        init("2025-11-25"),
        initialized(),
        tool(2, "read_document", json!({"ref":"fixture/good.txt"})),
    ]);
    tool_error(&data, 2);
    assert!(!data[1].to_string().contains("SYNTHETIC-ROOT-SENTINEL"));
}

#[test]
fn missing_invalid_and_empty_datasets_have_honest_status() {
    let f = Fixture::new();
    let request = [
        init("2025-11-25"),
        initialized(),
        status(2),
        tool(3, "list_projects", json!({})),
    ];
    let data = f.run(&request);
    assert_eq!(status_json(&data, 2)["state"], "missing");
    assert!(status_json(&data, 2).get("chunks").is_none());
    tool_error(&data, 3);
    assert!(!f.path("index.sqlite").exists());

    let invalid = b"not a sqlite database";
    fs::write(f.path("index.sqlite"), invalid).unwrap();
    let data = f.run(&request);
    assert_eq!(status_json(&data, 2)["state"], "invalid");
    tool_error(&data, 3);
    assert_eq!(fs::read(f.path("index.sqlite")).unwrap(), invalid);

    fs::remove_file(f.path("index.sqlite")).unwrap();
    drop(f.db());
    let data = f.run(&request);
    assert_eq!(status_json(&data, 2)["state"], "empty");
    assert_eq!(status_json(&data, 2)["chunks"], 0);
    assert_eq!(tool_json(&data, 3), json!([]));

    fs::write(f.path("index.sqlite-wal"), b"synthetic sidecar").unwrap();
    let data = f.run(&request);
    assert_eq!(status_json(&data, 2)["state"], "invalid");
    tool_error(&data, 3);
    assert_eq!(
        fs::read(f.path("index.sqlite-wal")).unwrap(),
        b"synthetic sidecar"
    );
}

#[test]
fn invalid_manifest_and_incompatible_schema_are_not_admitted() {
    let f = Fixture::new();
    let db = Connection::open(f.path("index.sqlite")).unwrap();
    db.execute_batch("CREATE VIEW chunks AS SELECT 1; CREATE TABLE meta(key,value);")
        .unwrap();
    drop(db);
    let data = f.run(&[init("2025-11-25"), initialized(), status(2)]);
    assert_eq!(status_json(&data, 2)["state"], "invalid");

    fs::write(
        f.path("corpus.toml"),
        "[[source]]\nname='..'\nkind='local'\n",
    )
    .unwrap();
    let out = f.process().arg("info").output().unwrap();
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
}

#[test]
fn lifecycle_errors_and_stdin_frame_limits() {
    let f = Fixture::new();
    let frames = f.run(&[
        request(0, "tools/list", json!({})),
        init("unknown-version"),
        request(2, "tools/list", json!({})),
        initialized(),
        request(3, "initialize", json!({})),
        request(4, "tools/list", json!({"cursor":"foreign"})),
        tool(5, "read_document", json!({"ref":"x","start":-1})),
        request(6, "ping", json!({"_meta":{"progressToken":"fixture"}})),
        request(7, "ping", json!({"_meta":"invalid"})),
    ]);
    assert_eq!(frame(&frames, 0)["error"]["code"], -32000);
    assert_eq!(frame(&frames, 1)["result"]["protocolVersion"], "2025-11-25");
    assert_eq!(frame(&frames, 2)["error"]["code"], -32000);
    assert_eq!(frame(&frames, 3)["error"]["code"], -32600);
    assert_eq!(frame(&frames, 4)["error"]["code"], -32602);
    assert_eq!(frame(&frames, 5)["error"]["code"], -32602);
    assert_eq!(frame(&frames, 6)["result"], json!({}));
    assert_eq!(frame(&frames, 7)["error"]["code"], -32602);
    let (_, data) = f.run_raw(b"\n{broken\n[]\n");
    assert_eq!(data.len(), 2);
    assert_eq!(data[0]["error"]["code"], -32700);
    assert_eq!(data[1]["error"]["code"], -32600);
    let mut over = vec![b'x'; 65536];
    over.push(b'\n');
    let (_, data) = f.run_raw(&over);
    assert_eq!(data[0]["error"]["code"], -32700);
    let (_, data) = f.run_raw(b"{}");
    assert_eq!(data[0]["error"]["code"], -32700);
}

#[test]
fn output_and_file_size_limits_do_not_emit_partial_or_fake_content() {
    let f = Fixture::new();
    let db = f.db();
    Fixture::add_document(&db, "too-large", "fixture", "big.txt", "synthetic");
    Fixture::add_document(&db, "escaped", "fixture", "escaped.txt", "synthetic");
    drop(db);
    fs::write(f.path("checkout/big.txt"), vec![b'a'; 65_537]).unwrap();
    fs::write(f.path("checkout/escaped.txt"), vec![1u8; 65_536]).unwrap();
    let data = f.run(&[
        init("2025-11-25"),
        initialized(),
        tool(2, "read_document", json!({"ref":"fixture/big.txt"})),
        tool(3, "read_document", json!({"ref":"fixture/escaped.txt"})),
        request(4, "ping", json!({})),
    ]);
    tool_error(&data, 2);
    assert_eq!(frame(&data, 3)["error"]["code"], -32000);
    assert_eq!(frame(&data, 4)["result"], json!({}));
}

#[test]
fn inherited_dataset_override_cannot_escape_selected_snapshot() {
    let f = Fixture::new();
    let outside = tempfile::tempdir().unwrap();
    // Synthetic sentinel only. Never read any private or ambient data.
    let outside_db = outside.path().join("other.sqlite");
    fs::write(&outside_db, "SYNTHETIC-OTHER-DATASET").unwrap();
    let out = f
        .process()
        .env("WWN_MCP_DB", &outside_db)
        .arg("info")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    assert_eq!(
        fs::read_to_string(outside_db).unwrap(),
        "SYNTHETIC-OTHER-DATASET"
    );
}

#[cfg(unix)]
#[test]
fn sqlite_uri_metacharacters_are_literal_snapshot_path() {
    let f = Fixture::new();
    let db = f.db();
    Fixture::add_document(&db, "chunk-1", "fixture", "guide.md", "synthetic");
    drop(db);
    let special = f.path("snapshot?mode=rw&x=%23.sqlite");
    fs::rename(f.path("index.sqlite"), &special).unwrap();
    let before = fs::read(&special).unwrap();
    let out = f
        .process()
        .env("WWN_MCP_DB", &special)
        .arg("info")
        .output()
        .unwrap();
    assert!(out.status.success());
    let status: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(status["state"], "readable");
    assert_eq!(status["chunks"], 1);
    assert_eq!(fs::read(special).unwrap(), before);
    assert!(!f.path("snapshot").exists());
}

#[test]
fn explicit_config_required_and_public_manifest_parses_without_index_access() {
    let f = Fixture::new();
    let out = Command::new(env!("CARGO_BIN_EXE_wwn-mcp-rust"))
        .env_clear()
        .current_dir(f.root.path())
        .arg("info")
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    let public = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("corpus.toml");
    let out = Command::new(env!("CARGO_BIN_EXE_wwn-mcp-rust"))
        .env_clear()
        .current_dir(f.root.path())
        .arg("--data-dir")
        .arg(f.root.path())
        .arg("--manifest")
        .arg(public)
        .arg("info")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["state"],
        "missing"
    );
    assert!(!f.path("index.sqlite").exists());
}
