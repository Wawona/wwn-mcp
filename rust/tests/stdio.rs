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
        db.execute("INSERT INTO chunks(chunk_id,project,source,path,kind,title,text,start_line,end_line,url) VALUES(?1,'wawona',?2,?3,'docs',?3,?4,1,3,'https://example.invalid/public-fixture')",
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
        self.run_with(bytes, self.process())
    }
    fn run_with(&self, bytes: &[u8], mut command: Command) -> (Output, Vec<Value>) {
        let mut child = command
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
    assert_eq!(
        names,
        [
            "list_projects",
            "read_document",
            "search_lexical",
            "search",
            "search_docs",
            "search_code",
            "find_symbol",
            "get_architecture",
            "list_protocols",
            "get_protocol",
            "list_patches",
            "get_patch"
        ]
    );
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
    assert_eq!(status["embed_backend"], "not-admitted");
    assert_eq!(status["model"], Value::Null);
    assert_eq!(status["admitted_embedding"], Value::Null);
    assert_eq!(status["embed_dim"], Value::Null);
    assert_eq!(status["requested_model_metadata"], "BAAI/bge-small-en-v1.5");
    assert_eq!(status["last_indexed"], Value::Null);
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
    tool_error(&frames, 9);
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
            if *path == "good.txt" {
                "inside"
            } else {
                "indexed-fixture"
            },
        );
    }
    Fixture::add_document(
        &db,
        "disabled-chunk",
        "disabled",
        "good.txt",
        "SYNTHETIC-DISABLED",
    );
    db.execute("UPDATE chunks SET end_line=1 WHERE path='good.txt'", [])
        .unwrap();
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
    Fixture::add_document(
        &db,
        "escaped",
        "fixture",
        "escaped.txt",
        &"\u{1}".repeat(65_536),
    );
    db.execute("UPDATE chunks SET end_line=1 WHERE chunk_id='escaped'", [])
        .unwrap();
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

#[test]
fn scoped_counts_and_metadata_exclude_invalid_rows() {
    let f = Fixture::new();
    let db = f.db();
    Fixture::add_document(&db, "good", "fixture", "guide.md", "public");
    for (id, source, path, text) in [
        (
            "disabled-secret",
            "disabled",
            "secret.txt",
            "DISABLED-SENTINEL",
        ),
        (
            "unknown-secret",
            "not-listed",
            "secret.txt",
            "UNKNOWN-SENTINEL",
        ),
        ("wrong-project", "fixture", "secret.txt", "PROJECT-SENTINEL"),
        ("traversal", "fixture", "../outside", "TRAVERSAL-SENTINEL"),
        ("malformed", "fixture", "wrong.txt", "MALFORMED-SENTINEL"),
        ("oversize", "fixture", "huge.txt", &"x".repeat(65_537)),
    ] {
        Fixture::add_document(&db, id, source, path, text);
    }
    db.execute(
        "UPDATE chunks SET project='private-project' WHERE chunk_id='wrong-project'",
        [],
    )
    .unwrap();
    db.execute(
        "UPDATE chunks SET start_line=-1 WHERE chunk_id='malformed'",
        [],
    )
    .unwrap();
    db.execute("UPDATE meta SET value=?1 WHERE key='source_shas'", [json!({"fixture":"a".repeat(40),"disabled":"b".repeat(40),"not-listed":"c".repeat(40),"private-project":"PRIVATE-METADATA"}).to_string()]).unwrap();
    drop(db);
    let frames = f.run(&[
        init("2025-11-25"),
        initialized(),
        status(2),
        tool(3, "list_projects", json!({})),
        tool(4, "read_document", json!({"ref":"good"})),
        tool(5, "read_document", json!({"ref":"disabled-secret"})),
        tool(6, "read_document", json!({"ref":"unknown-secret"})),
        tool(7, "read_document", json!({"ref":"wrong-project"})),
        tool(8, "read_document", json!({"ref":"traversal"})),
        tool(9, "read_document", json!({"ref":"malformed"})),
        tool(10, "read_document", json!({"ref":"oversize"})),
    ]);
    let status = status_json(&frames, 2);
    assert_eq!(status["chunks"], 1);
    assert_eq!(status["by_kind"], json!({"docs":1}));
    assert_eq!(status["by_project"], json!({"wawona":1}));
    assert_eq!(status["source_shas"], json!({"fixture":"a".repeat(40)}));
    assert_eq!(
        tool_json(&frames, 3),
        json!([{"project":"wawona","chunks":1}])
    );
    assert_eq!(tool_json(&frames, 4)["text"], "public");
    for id in 5..=10 {
        tool_error(&frames, id);
    }
    let all = serde_json::to_string(&frames).unwrap();
    for secret in [
        "DISABLED-SENTINEL",
        "UNKNOWN-SENTINEL",
        "PROJECT-SENTINEL",
        "TRAVERSAL-SENTINEL",
        "MALFORMED-SENTINEL",
        "PRIVATE-METADATA",
        "private-project",
    ] {
        assert!(!all.contains(secret));
    }
}

#[test]
fn duplicate_chunk_schema_is_refused() {
    let f = Fixture::new();
    let db = f.db();
    db.execute_batch(
        "ALTER TABLE chunks RENAME TO old_chunks; CREATE TABLE chunks AS SELECT * FROM old_chunks;",
    )
    .unwrap();
    for _ in 0..2 {
        db.execute("INSERT INTO chunks(chunk_id,project,source,path,kind,text,start_line,end_line) VALUES('duplicate','wawona','fixture','a','docs','duplicate',1,1)",[]).unwrap();
    }
    drop(db);
    let rows = f.run(&[
        init("2025-11-25"),
        initialized(),
        status(2),
        tool(3, "read_document", json!({"ref":"duplicate"})),
    ]);
    assert_eq!(status_json(&rows, 2)["state"], "invalid");
    tool_error(&rows, 3);
}

#[cfg(unix)]
#[test]
fn source_line_mutation_and_root_replacement_are_refused_in_session() {
    use std::io::{BufRead, BufReader};
    let f = Fixture::new();
    let db = f.db();
    Fixture::add_document(&db, "good", "fixture", "guide.md", "alpha\nbeta\ngamma");
    drop(db);
    fs::write(f.path("checkout/guide.md"), "alpha\nbeta\ngamma\n").unwrap();
    let mut child = f
        .process()
        .arg("serve")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    fn call(input: &mut impl Write, output: &mut impl BufRead, value: Value) -> Value {
        writeln!(input, "{value}").unwrap();
        input.flush().unwrap();
        let mut line = String::new();
        assert!(output.read_line(&mut line).unwrap() > 0);
        serde_json::from_str(&line).unwrap()
    }
    call(&mut input, &mut output, init("2025-11-25"));
    writeln!(input, "{}", initialized()).unwrap();
    let good = call(
        &mut input,
        &mut output,
        tool(2, "read_document", json!({"ref":"fixture/guide.md"})),
    );
    assert_eq!(good["result"]["isError"], false);
    fs::write(
        f.path("checkout/guide.md"),
        "alpha\nCHANGED-FILE-SENTINEL\ngamma\n",
    )
    .unwrap();
    let bad = call(
        &mut input,
        &mut output,
        tool(3, "read_document", json!({"ref":"fixture/guide.md"})),
    );
    assert_eq!(bad["result"]["isError"], true);
    assert!(!bad.to_string().contains("CHANGED-FILE-SENTINEL"));
    fs::rename(f.path("checkout"), f.path("original")).unwrap();
    fs::create_dir(f.path("checkout")).unwrap();
    fs::write(f.path("checkout/guide.md"), "alpha\nbeta\ngamma\n").unwrap();
    let bad = call(
        &mut input,
        &mut output,
        tool(4, "read_document", json!({"ref":"fixture/guide.md"})),
    );
    assert_eq!(bad["result"]["isError"], true);
    // A source root never affects the independently sealed chunk reads.
    let chunk = call(
        &mut input,
        &mut output,
        tool(5, "read_document", json!({"ref":"good"})),
    );
    assert_eq!(chunk["result"]["isError"], false);
    fs::write(f.path("index.sqlite-wal"), "SIDE-CAR-SENTINEL").unwrap();
    let bad = call(&mut input, &mut output, status(6));
    assert_eq!(status_json(&[bad], 6)["state"], "invalid");
    fs::remove_file(f.path("index.sqlite-wal")).unwrap();
    fs::rename(f.path("index.sqlite"), f.path("original.sqlite")).unwrap();
    fs::copy(f.path("original.sqlite"), f.path("index.sqlite")).unwrap();
    let changed = call(&mut input, &mut output, status(7));
    assert_eq!(status_json(&[changed], 7)["state"], "invalid");
    drop(input);
    assert!(child.wait().unwrap().success());
}

#[cfg(unix)]
#[test]
fn dataset_hardlink_rejected() {
    let f = Fixture::new();
    drop(f.db());
    fs::hard_link(f.path("index.sqlite"), f.path("other.sqlite")).unwrap();
    let frames = f.run(&[init("2025-11-25"), initialized(), status(2)]);
    assert_eq!(status_json(&frames, 2)["state"], "invalid");
}

fn add_fts_fixture(db: &Connection) {
    for (id, kind, lang, title, body) in [
        (
            "alpha-strong",
            "docs",
            "markdown",
            "Alpha",
            "alpha alpha alpha guide",
        ),
        ("beta", "code", "rust", "Beta", "beta code"),
        (
            "alpha-weak",
            "code",
            "rust",
            "Other",
            "alpha code with longer description",
        ),
        (
            "unicode",
            "docs",
            "markdown",
            "Unicode",
            "café façade alpha",
        ),
    ] {
        Fixture::add_document(db, id, "fixture", &format!("{id}.txt"), body);
        db.execute(
            "UPDATE chunks SET kind=?1,lang=?2,title=?3 WHERE chunk_id=?4",
            params![kind, lang, title, id],
        )
        .unwrap();
        db.execute(
            "INSERT INTO chunks_fts(chunk_id,title,text) VALUES(?1,?2,?3)",
            params![id, title, body],
        )
        .unwrap();
    }
}
#[test]
fn lexical_bm25_matches_sqlite_filtered_and_literal() {
    let f = Fixture::new();
    let db = f.db();
    add_fts_fixture(&db);
    let expected:Vec<String>=db.prepare(r#"SELECT chunk_id FROM chunks_fts WHERE chunks_fts MATCH '"alpha"' ORDER BY bm25(chunks_fts),chunk_id"#).unwrap().query_map([],|r|r.get(0)).unwrap().map(Result::unwrap).collect();
    drop(db);
    let frames = f.run(&[
        init("2025-11-25"),
        initialized(),
        tool(2, "search_lexical", json!({"query":"alpha"})),
        tool(
            3,
            "search_lexical",
            json!({"query":"alpha","kind":"code","project":"wawona","lang":"rust","top_k":1}),
        ),
        tool(
            4,
            "search_lexical",
            json!({"query":"alpha\" NEAR( beta) *"}),
        ),
        tool(5, "search_lexical", json!({"query":"東京☃"})),
        tool(6, "search_lexical", json!({"query":"café"})),
        tool(7, "search_lexical", json!({"query":"alpha","top_k":33})),
        tool(8, "search", json!({"query":"alpha"})),
        tool(9, "search_lexical", json!({"query":"alpha"})),
    ]);
    let actual = tool_json(&frames, 2);
    let ids: Vec<_> = actual
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["chunk_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, expected.iter().map(String::as_str).collect::<Vec<_>>());
    assert_eq!(actual, tool_json(&frames, 9));
    assert_eq!(tool_json(&frames, 3)[0]["chunk_id"], "alpha-weak");
    assert!(tool_json(&frames, 4)
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v["chunk_id"] == "beta"));
    assert_eq!(tool_json(&frames, 5), json!([]));
    // Python tokenization splits café to "caf", not unicode prefix matching.
    assert_eq!(tool_json(&frames, 6), json!([]));
    tool_error(&frames, 7);
    tool_error(&frames, 8);
}

#[test]
fn lexical_mixed_or_stale_fts_cannot_leak_bm25_statistics() {
    for fault in ["stale", "duplicate", "missing", "hidden", "oversize"] {
        let f = Fixture::new();
        let db = f.db();
        add_fts_fixture(&db);
        match fault {
            "stale" => {
                db.execute(
                    "UPDATE chunks_fts SET text='STALE-SENTINEL' WHERE chunk_id='beta'",
                    [],
                )
                .unwrap();
            }
            "duplicate" => {
                db.execute(
                    "INSERT INTO chunks_fts SELECT * FROM chunks_fts WHERE chunk_id='beta'",
                    [],
                )
                .unwrap();
            }
            "missing" => {
                db.execute("DELETE FROM chunks_fts WHERE chunk_id='beta'", [])
                    .unwrap();
            }
            "hidden" => {
                Fixture::add_document(&db, "hidden", "disabled", "secret.txt", "HIDDEN-SENTINEL");
                db.execute(
                    "UPDATE chunks SET title='hidden' WHERE chunk_id='hidden'",
                    [],
                )
                .unwrap();
                db.execute(
                    "INSERT INTO chunks_fts VALUES('hidden','hidden','HIDDEN-SENTINEL')",
                    [],
                )
                .unwrap();
            }
            "oversize" => {
                db.execute(
                    "UPDATE chunks SET title=?1 WHERE chunk_id='beta'",
                    ["x".repeat(1025)],
                )
                .unwrap();
            }
            _ => unreachable!(),
        }
        drop(db);
        let frames = f.run(&[
            init("2025-11-25"),
            initialized(),
            tool(2, "search_lexical", json!({"query":"alpha"})),
            status(3),
        ]);
        tool_error(&frames, 2);
        assert!(!frames[1].to_string().contains("SENTINEL"));
        assert_eq!(
            status_json(&frames, 3)["chunks"],
            if fault == "oversize" { 3 } else { 4 }
        );
    }
}

fn hashing_fixture(f: &Fixture) -> Connection {
    let db = f.db();
    for (key, value) in [
        ("embed_backend", "hashing"),
        ("embed_model", "BAAI/bge-small-en-v1.5"),
        ("embed_dim", "8"),
        ("embed_version", "python-md5-ascii-lower-l2-v1"),
        ("embed_format", "f32-le"),
    ] {
        db.execute("INSERT INTO meta VALUES(?1,?2)", params![key, value])
            .unwrap();
    }
    // Independent Python hashlib MD5 bucket/sign at dim=8:
    // alpha => +1 idx 1, beta => -1 idx 2, code => +1 idx 3.
    for (id, path, kind, lang, title, body, vector) in [
        (
            "one",
            "knowledge/one.md",
            "docs",
            "markdown",
            "Alpha",
            "alpha",
            [0., 1., 0., 0., 0., 0., 0., 0.],
        ),
        (
            "two",
            "two.rs",
            "code",
            "rust",
            "Beta",
            "beta",
            [0., 0., -1., 0., 0., 0., 0., 0.],
        ),
        (
            "three",
            "three.rs",
            "code",
            "rust",
            "Alpha Code",
            "alpha code",
            [0., 0.70710677, 0., 0.70710677, 0., 0., 0., 0.],
        ),
        (
            "zero", "zero.md", "docs", "markdown", "Zero", "東京", [0.; 8],
        ),
    ] {
        Fixture::add_document(&db, id, "fixture", path, body);
        let bytes: Vec<u8> = vector.iter().flat_map(|v: &f32| v.to_le_bytes()).collect();
        db.execute("UPDATE chunks SET kind=?1,lang=?2,title=?3,embedding=?4,license='MIT',tags='{}' WHERE chunk_id=?5",params![kind,lang,title,bytes,id]).unwrap();
        db.execute(
            "INSERT INTO chunks_fts VALUES(?1,?2,?3)",
            params![id, title, body],
        )
        .unwrap();
    }
    db
}

fn run_hashing(f: &Fixture, args: &[Value], dim: &str) -> Vec<Value> {
    let mut all = vec![init("2025-11-25"), initialized()];
    all.extend_from_slice(args);
    let text = all
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let mut cmd = f.process();
    cmd.env("WWN_MCP_EMBED_DIM", dim);
    f.run_with(text.as_bytes(), cmd).1
}

#[test]
fn admitted_hashing_hybrid_real_rrf_citations_filters_and_cache() {
    let f = Fixture::new();
    drop(hashing_fixture(&f));
    let frames = run_hashing(
        &f,
        &[
            status(2),
            tool(3, "search", json!({"query":"alpha","top_k":2})),
            tool(
                4,
                "search",
                json!({"query":"alpha","kind":"code","lang":"rust","top_k":2}),
            ),
            tool(5, "search", json!({"query":"alpha","top_k":2})),
            tool(6, "search", json!({"query":"", "top_k":4})),
            status(7),
        ],
        "8",
    );
    let pending = status_json(&frames, 2);
    assert_eq!(pending["hybrid_search_supported"], false);
    assert_eq!(pending["model"], Value::Null);
    assert_eq!(pending["embed_dim"], Value::Null);
    assert_eq!(pending["admitted_embedding"], Value::Null);
    assert_eq!(pending["requested_embed_dim"], 8);
    let results = tool_json(&frames, 3);
    assert_eq!(results[0]["path"], "knowledge/one.md");
    assert_eq!(results[0]["score"], 0.1828);
    assert_eq!(
        results[0]["citation"],
        "wawona/docs knowledge/one.md:1-3 (https://example.invalid/public-fixture)"
    );
    assert_eq!(tool_json(&frames, 4)[0]["path"], "three.rs");
    assert_eq!(results, tool_json(&frames, 5));
    assert_eq!(tool_json(&frames, 6).as_array().unwrap().len(), 4);
    assert_eq!(status_json(&frames, 7)["hybrid_search_supported"], true);
    let admitted = status_json(&frames, 7);
    assert_eq!(admitted["embed_backend"], "hashing");
    assert_eq!(admitted["model"], Value::Null);
    assert_eq!(admitted["embed_dim"], 8);
    assert_eq!(
        admitted["admitted_embedding"],
        json!({"backend":"hashing","algorithm":"python-md5-ascii-lower-l2-v1","format":"f32-le","model_metadata":"BAAI/bge-small-en-v1.5","dimension":8})
    );
}

#[test]
fn hybrid_refuses_legacy_wrong_metadata_mixed_and_malformed_vectors() {
    for fault in [
        "legacy",
        "fastembed",
        "model",
        "dim",
        "version",
        "format",
        "short",
        "nan",
        "infinite",
        "mixed",
        "stale",
        "duplicate-meta",
        "hidden",
        "bad-tags",
    ] {
        let f = Fixture::new();
        let db = hashing_fixture(&f);
        match fault {
            "legacy" => {
                db.execute("DELETE FROM meta WHERE key='embed_version'", [])
                    .unwrap();
            }
            "fastembed" => {
                db.execute(
                    "UPDATE meta SET value='fastembed' WHERE key='embed_backend'",
                    [],
                )
                .unwrap();
            }
            "model" => {
                db.execute(
                    "UPDATE meta SET value='other-model' WHERE key='embed_model'",
                    [],
                )
                .unwrap();
            }
            "dim" => {
                db.execute("UPDATE meta SET value='9' WHERE key='embed_dim'", [])
                    .unwrap();
            }
            "version" => {
                db.execute(
                    "UPDATE meta SET value='unknown' WHERE key='embed_version'",
                    [],
                )
                .unwrap();
            }
            "format" => {
                db.execute(
                    "UPDATE meta SET value='f32-be' WHERE key='embed_format'",
                    [],
                )
                .unwrap();
            }
            "short" => {
                db.execute(
                    "UPDATE chunks SET embedding=zeroblob(4) WHERE chunk_id='two'",
                    [],
                )
                .unwrap();
            }
            "nan" | "infinite" => {
                let v = if fault == "nan" {
                    f32::NAN
                } else {
                    f32::INFINITY
                };
                let mut blob = vec![0u8; 32];
                blob[0..4].copy_from_slice(&v.to_le_bytes());
                db.execute(
                    "UPDATE chunks SET embedding=?1 WHERE chunk_id='two'",
                    [blob],
                )
                .unwrap();
            }
            "mixed" => {
                db.execute(
                    "UPDATE chunks SET embedding=zeroblob(32) WHERE chunk_id='two'",
                    [],
                )
                .unwrap();
            }
            "stale" => {
                db.execute("UPDATE chunks SET text='alpha' WHERE chunk_id='two'", [])
                    .unwrap();
                db.execute(
                    "UPDATE chunks_fts SET text='alpha' WHERE chunk_id='two'",
                    [],
                )
                .unwrap();
            }
            "duplicate-meta" => {
                db.execute_batch("ALTER TABLE meta RENAME TO prior_meta; CREATE TABLE meta AS SELECT * FROM prior_meta; INSERT INTO meta VALUES('embed_backend','hashing');").unwrap();
            }
            "bad-tags" => {
                db.execute("UPDATE chunks SET tags='[]' WHERE chunk_id='two'", [])
                    .unwrap();
            }
            "hidden" => {
                Fixture::add_document(&db, "hidden", "disabled", "private.txt", "HIDDEN-FIXTURE");
                db.execute(
                    "INSERT INTO chunks_fts VALUES('hidden','private.txt','HIDDEN-FIXTURE')",
                    [],
                )
                .unwrap();
            }
            _ => unreachable!(),
        }
        drop(db);
        let frames = run_hashing(
            &f,
            &[tool(2, "search", json!({"query":"alpha"})), status(3)],
            "8",
        );
        tool_error(&frames, 2);
        assert_eq!(
            status_json(&frames, 3)["hybrid_search_supported"],
            false,
            "fault={fault}"
        );
        assert_eq!(status_json(&frames, 3)["admitted_embedding"], Value::Null);
        assert_eq!(status_json(&frames, 3)["model"], Value::Null);
        assert!(!frames[1].to_string().contains("HIDDEN-FIXTURE"));
    }
}

#[cfg(unix)]
#[test]
fn cached_fts_and_hashing_admission_reject_replaced_snapshot() {
    use std::io::{BufRead, BufReader};
    let f = Fixture::new();
    drop(hashing_fixture(&f));
    let mut child = f
        .process()
        .env("WWN_MCP_EMBED_DIM", "8")
        .arg("serve")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    fn call(input: &mut impl Write, output: &mut impl BufRead, value: Value) -> Value {
        writeln!(input, "{value}").unwrap();
        input.flush().unwrap();
        let mut line = String::new();
        assert!(output.read_line(&mut line).unwrap() > 0);
        serde_json::from_str(&line).unwrap()
    }
    call(&mut input, &mut output, init("2025-11-25"));
    writeln!(input, "{}", initialized()).unwrap();
    let first = call(
        &mut input,
        &mut output,
        tool(2, "search", json!({"query":"alpha"})),
    );
    assert_eq!(first["result"]["isError"], false);
    let warm = call(
        &mut input,
        &mut output,
        tool(3, "search", json!({"query":"alpha"})),
    );
    assert_eq!(first["result"], warm["result"]);
    fs::rename(f.path("index.sqlite"), f.path("old.sqlite")).unwrap();
    fs::copy(f.path("old.sqlite"), f.path("index.sqlite")).unwrap();
    for (id, name) in [(4, "search"), (5, "search_lexical")] {
        let result = call(
            &mut input,
            &mut output,
            tool(id, name, json!({"query":"alpha"})),
        );
        assert_eq!(result["result"]["isError"], true);
    }
    let bad = call(&mut input, &mut output, status(6));
    let status = status_json(&[bad], 6);
    assert_eq!(status["state"], "invalid");
    assert_eq!(status["hybrid_search_supported"], false);
    assert_eq!(status["admitted_embedding"], Value::Null);
    assert_eq!(status["embed_dim"], Value::Null);
    assert_eq!(status["hybrid_state"], "unavailable");
    drop(input);
    assert!(child.wait().unwrap().success());
}

#[test]
fn hashing_aliases_return_filtered_reference_results_and_refuse_legacy() {
    let f = Fixture::new();
    drop(hashing_fixture(&f));
    let frames = run_hashing(
        &f,
        &[
            tool(2, "search_docs", json!({"query":"alpha"})),
            tool(3, "search", json!({"query":"alpha","kind":"docs"})),
            tool(4, "search_code", json!({"query":"alpha","lang":"rust"})),
            tool(
                5,
                "search",
                json!({"query":"alpha","kind":"code","lang":"rust"}),
            ),
            tool(6, "find_symbol", json!({"name":"beta"})),
            tool(
                7,
                "search",
                json!({"query":"beta","kind":"code","top_k":10}),
            ),
            tool(8, "get_architecture", json!({"topic":"alpha","top_k":2})),
            tool(
                9,
                "search",
                json!({"query":"alpha","kind":"docs","project":"wawona","top_k":2}),
            ),
            tool(10, "search_docs", json!({"query":"alpha","kind":"code"})),
            tool(11, "find_symbol", json!({"query":"beta"})),
            tool(12, "get_architecture", json!({"topic":"alpha","top_k":33})),
        ],
        "8",
    );
    for (a, b) in [(2, 3), (4, 5), (6, 7), (8, 9)] {
        assert_eq!(tool_json(&frames, a), tool_json(&frames, b));
    }
    for id in [10, 11] {
        assert_eq!(frame(&frames, id)["error"]["code"], -32602);
    }
    tool_error(&frames, 12);
    let db = Connection::open(f.path("index.sqlite")).unwrap();
    db.execute(
        "UPDATE meta SET value='fastembed' WHERE key='embed_backend'",
        [],
    )
    .unwrap();
    drop(db);
    let frames = run_hashing(
        &f,
        &[
            tool(2, "search_docs", json!({"query":"alpha"})),
            tool(3, "search_code", json!({"query":"alpha"})),
            tool(4, "find_symbol", json!({"name":"alpha"})),
            tool(5, "get_architecture", json!({"topic":"alpha"})),
        ],
        "8",
    );
    for id in 2..=5 {
        tool_error(&frames, id);
    }
}

fn add_protocol(
    db: &Connection,
    id: &str,
    source: &str,
    title: &str,
    protocol: &str,
    stability: Option<&str>,
) {
    Fixture::add_document(
        db,
        id,
        source,
        &format!("{protocol}.xml"),
        &format!("protocol {protocol} :: interface {title}\n  request bind\n  event done"),
    );
    let mut tags = json!({"protocol":protocol,"interface":title});
    if let Some(s) = stability {
        tags["stability"] = json!(s);
    }
    db.execute("UPDATE chunks SET kind='protocol',lang='xml',title=?1,tags=?2,license='MIT' WHERE chunk_id=?3",
        params![title,tags.to_string(),id]).unwrap();
}

#[test]
fn protocol_inventory_exact_lookup_distinct_and_manifest_scope() {
    let f = Fixture::new();
    let db = f.db();
    add_protocol(
        &db,
        "p1",
        "fixture",
        "wl_compositor",
        "wayland",
        Some("stable"),
    );
    add_protocol(
        &db,
        "p2",
        "fixture",
        "wl_surface",
        "wayland",
        Some("stable"),
    );
    add_protocol(
        &db,
        "p3",
        "fixture",
        "xdg_surface",
        "xdg_shell",
        Some("staging"),
    );
    add_protocol(&db, "p4", "fixture", "wp_example", "untagged", None);
    add_protocol(
        &db,
        "p5",
        "disabled",
        "PRIVATE-INTERFACE",
        "private-protocol",
        Some("stable"),
    );
    add_protocol(
        &db,
        "p6",
        "unknown",
        "PRIVATE-UNKNOWN",
        "unknown-protocol",
        Some("stable"),
    );
    add_protocol(
        &db,
        "p7",
        "fixture",
        "PRIVATE-MISMATCH",
        "wrong-project-protocol",
        Some("stable"),
    );
    db.execute(
        "UPDATE chunks SET project='private' WHERE chunk_id='p7'",
        [],
    )
    .unwrap();
    db.execute(
        "UPDATE chunks SET tags='malformed-private' WHERE chunk_id='p5'",
        [],
    )
    .unwrap();
    drop(db);
    let frames = f.run(&[
        init("2025-11-25"),
        initialized(),
        tool(2, "list_protocols", json!({})),
        tool(
            3,
            "list_protocols",
            json!({"family":"stable","stability":"stable"}),
        ),
        tool(
            4,
            "list_protocols",
            json!({"family":"stable","stability":"staging"}),
        ),
        tool(5, "get_protocol", json!({"name":"wayland"})),
        tool(6, "get_protocol", json!({"name":"wl_surface"})),
        tool(7, "get_protocol", json!({"name":"private-protocol"})),
        tool(8, "get_protocol", json!({"name":"nonexistent"})),
        tool(9, "get_protocol", json!({"name":"wayland' OR 1=1"})),
        tool(10, "list_protocols", json!({"family":3})),
    ]);
    assert_eq!(
        tool_json(&frames, 2),
        json!([
            {"protocol":"untagged","source":"fixture","stability":null},
            {"protocol":"wayland","source":"fixture","stability":"stable"},
            {"protocol":"xdg_shell","source":"fixture","stability":"staging"}
        ])
    );
    assert_eq!(tool_json(&frames, 3).as_array().unwrap().len(), 1);
    assert_eq!(tool_json(&frames, 4), json!([]));
    let results = tool_json(&frames, 5);
    assert_eq!(results[0]["title"], "wl_compositor");
    assert_eq!(results[1]["title"], "wl_surface");
    assert_eq!(results[0]["score"], 0.0);
    assert_eq!(
        results[0]["citation"],
        "wawona/protocol wayland.xml:1-3 (https://example.invalid/public-fixture)"
    );
    assert_eq!(results[1], tool_json(&frames, 6)[0]);
    assert_eq!(tool_json(&frames, 7), json!([]));
    assert_eq!(tool_json(&frames, 8), json!([]));
    tool_error(&frames, 9);
    assert_eq!(frame(&frames, 10)["error"]["code"], -32602);
    assert!(!serde_json::to_string(&frames).unwrap().contains("PRIVATE"));
}

#[test]
fn protocol_lookup_rejects_malformed_visible_metadata() {
    let f = Fixture::new();
    let db = f.db();
    add_protocol(
        &db,
        "p1",
        "fixture",
        "wl_surface",
        "wayland",
        Some("stable"),
    );
    db.execute(
        "UPDATE chunks SET tags=?1 WHERE chunk_id='p1'",
        ["{\"protocol\":123}"],
    )
    .unwrap();
    drop(db);
    let frames = f.run(&[
        init("2025-11-25"),
        initialized(),
        tool(2, "list_protocols", json!({})),
        tool(3, "get_protocol", json!({"name":"wayland"})),
    ]);
    tool_error(&frames, 2);
    tool_error(&frames, 3);
}

fn patch_entry(repo: &str, category: &str, name: &str) -> Value {
    let prefix = format!("{repo}/dependencies/{category}/{name}");
    json!({"repo":repo,"key":format!("{repo}/{category}/{name}"),"software":format!("{category}/{name}"),
        "category":category,"name":name,"platforms":["ios","linux"],
        "patch_files":[format!("{prefix}/fix.patch")],
        "inline_patches":[format!("{prefix}/ios.nix")],
        "recipes":[format!("{prefix}/ios.nix")]})
}
fn patch_manifest(f: &Fixture, extra: &str) {
    let mut manifest=String::from("[[source]]\nname='wawona'\nproject='wawona'\nkind='local'\npath='checkout'\n[[source]]\nname='wwn-zsh'\nproject='wawona'\nkind='local'\npath='checkout'\n[[source]]\nname='wwn-coreutils'\nproject='coreutils'\nkind='local'\npath='checkout'\nenabled=false\n");
    manifest.push_str(extra);
    fs::write(f.path("corpus.toml"), manifest).unwrap();
}
fn set_inventory(f: &Fixture, entries: &[Value]) {
    // Preserve the intentionally non-alphabetical reference order.
    let body = entries
        .iter()
        .map(|e| format!("{}:{}", e["key"], e))
        .collect::<Vec<_>>()
        .join(",");
    fs::write(
        f.path("patch_inventory.json"),
        format!("{{\"count\":{},\"entries\":{{{body}}}}}", entries.len()),
    )
    .unwrap();
}
fn patch_resource(id: u32) -> Value {
    request(id, "resources/read", json!({"uri":"wwn://patches"}))
}
fn parse_patch_resource(frames: &[Value], id: u32) -> Value {
    serde_json::from_str(
        frame(frames, id)["result"]["contents"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap()
}

#[cfg(unix)]
#[test]
fn sealed_patch_inventory_manifest_scope_and_reference_lookup() {
    let f = Fixture::new();
    patch_manifest(&f, "");
    let entries = vec![
        patch_entry("wwn-zsh", "libs", "zsh"),
        patch_entry("wawona", "clients", "zsh"),
        patch_entry("wawona", "libs", "pixman"),
        patch_entry("wwn-coreutils", "libs", "PRIVATE-ARTIFACT"),
        patch_entry("unknown-repo", "libs", "PRIVATE-UNKNOWN"),
    ];
    set_inventory(&f, &entries);
    let before = fs::read(f.path("patch_inventory.json")).unwrap();
    let frames = f.run(&[
        init("2025-11-25"),
        initialized(),
        status(2),
        tool(3, "list_patches", json!({})),
        patch_resource(4),
        tool(5, "get_patch", json!({"software":"wwn-zsh/libs/zsh"})),
        tool(6, "get_patch", json!({"software":"wwn-zsh/zsh"})),
        tool(7, "get_patch", json!({"software":"clients/zsh"})),
        tool(8, "get_patch", json!({"software":"zsh"})),
        tool(9, "get_patch", json!({"software":"pixman"})),
        tool(
            10,
            "get_patch",
            json!({"software":"wwn-coreutils/PRIVATE-ARTIFACT"}),
        ),
        tool(11, "get_patch", json!({"software":"../secret"})),
        tool(12, "list_patches", json!({"path":"/tmp/secret"})),
    ]);
    assert_eq!(status_json(&frames, 2)["state"], "missing"); // no SQLite file
    assert_eq!(status_json(&frames, 2)["patch_inventory"]["count"], 3);
    assert_eq!(
        status_json(&frames, 2)["patch_inventory"]["runtime_support_claim"],
        false
    );
    let list = tool_json(&frames, 3);
    let keys: Vec<_> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["key"].as_str().unwrap())
        .collect();
    assert_eq!(
        keys,
        [
            "wwn-zsh/libs/zsh",
            "wawona/clients/zsh",
            "wawona/libs/pixman"
        ]
    );
    assert!(list[0].get("recipes").is_none());
    let resource = parse_patch_resource(&frames, 4);
    assert_eq!(resource["count"], 3);
    assert_eq!(resource["entries"]["wwn-zsh/libs/zsh"], entries[0]);
    assert_eq!(tool_json(&frames, 5), entries[0]);
    assert_eq!(tool_json(&frames, 6), entries[0]);
    assert_eq!(tool_json(&frames, 7), entries[1]);
    assert_eq!(tool_json(&frames, 8)["ambiguous"], true);
    assert_eq!(
        tool_json(&frames, 8)["matches"][0]["key"],
        "wwn-zsh/libs/zsh"
    );
    assert_eq!(tool_json(&frames, 9), entries[2]);
    assert_eq!(
        tool_json(&frames, 10)["available"],
        json!(["wawona/pixman", "wawona/zsh", "wwn-zsh/zsh"])
    );
    tool_error(&frames, 11);
    assert_eq!(frame(&frames, 12)["error"]["code"], -32602);
    let all = serde_json::to_string(&frames).unwrap();
    // Unknown lookup only echoes the caller-supplied name, never hidden artifact paths.
    assert!(!all.contains("unknown-repo"));
    assert!(!all.contains("wwn-coreutils/dependencies"));
    assert_eq!(fs::read(f.path("patch_inventory.json")).unwrap(), before);
    assert!(!f.path("index.sqlite").exists());
}

#[cfg(unix)]
#[test]
fn sealed_patch_inventory_missing_empty_malformed_duplicate_and_ambiguous_aliases() {
    let f = Fixture::new();
    patch_manifest(&f, "");
    let requests = [
        init("2025-11-25"),
        initialized(),
        status(2),
        tool(3, "list_patches", json!({})),
        patch_resource(4),
    ];
    let data = f.run(&requests);
    assert_eq!(status_json(&data, 2)["patch_inventory"]["state"], "missing");
    tool_error(&data, 3);
    assert_eq!(frame(&data, 4)["error"]["code"], -32002);
    set_inventory(&f, &[]);
    let data = f.run(&requests);
    assert_eq!(status_json(&data, 2)["patch_inventory"]["state"], "empty");
    assert_eq!(tool_json(&data, 3), json!([]));
    assert_eq!(
        parse_patch_resource(&data, 4),
        json!({"count":0,"entries":{}})
    );
    for fault in [
        "json",
        "count",
        "duplicate",
        "escape",
        "cross-repo",
        "category",
        "name",
        "inline",
        "platform",
        "classification",
        "oversize",
    ] {
        let mut entry = patch_entry("wawona", "libs", "zsh");
        match fault {
            "json"=>fs::write(f.path("patch_inventory.json"),"malformed").unwrap(),
            "count"=>fs::write(f.path("patch_inventory.json"),format!("{{\"count\":2,\"entries\":{{\"wawona/libs/zsh\":{entry}}}}}")).unwrap(),
            "duplicate"=>fs::write(f.path("patch_inventory.json"),format!("{{\"count\":2,\"entries\":{{\"wawona/libs/zsh\":{entry},\"wawona/libs/zsh\":{entry}}}}}")).unwrap(),
            "oversize"=>fs::write(f.path("patch_inventory.json"),vec![b'x';262_145]).unwrap(),
            _=>{
                match fault {
                    "escape"=>entry["patch_files"]=json!(["wawona/dependencies/libs/zsh/../../private.txt"]),
                    "cross-repo"=>entry["patch_files"]=json!(["wwn-zsh/dependencies/libs/zsh/private.patch"]),
                    "category"=>entry["category"]=json!("bad"),
                    "name"=>entry["name"]=json!("other"),
                    "inline"=>entry["inline_patches"]=json!(["wawona/dependencies/libs/zsh/other.nix"]),
                    "platform"=>entry["platforms"]=json!(["unknown"]),
                    "classification"=>entry["patch_files"]=json!(["wawona/dependencies/libs/zsh/README.md"]),
                    _=>unreachable!()
                }
                set_inventory(&f,&[entry]);
            }
        }
        let data = f.run(&requests);
        assert_eq!(
            status_json(&data, 2)["patch_inventory"]["state"],
            "invalid",
            "fault={fault}"
        );
        tool_error(&data, 3);
        assert_eq!(frame(&data, 4)["error"]["code"], -32002);
        assert!(!serde_json::to_string(&data)
            .unwrap()
            .contains("private.txt"));
    }
    // Legacy inventory keys cannot distinguish an enabled/disabled wawona alias.
    patch_manifest(
        &f,
        "[[source]]\nname='wawona-git'\nproject='wawona'\nkind='git'\nenabled=false\n",
    );
    set_inventory(
        &f,
        &[
            patch_entry("wawona", "libs", "zsh"),
            patch_entry("wwn-zsh", "libs", "zsh"),
        ],
    );
    let data = f.run(&requests);
    assert_eq!(tool_json(&data, 3).as_array().unwrap().len(), 1);
    assert_eq!(tool_json(&data, 3)[0]["repo"], "wwn-zsh");

    patch_manifest(&f, "");
    set_inventory(
        &f,
        &[
            patch_entry("wwn-zsh", "libs", "zsh"),
            patch_entry("wwn-zsh", "clients", "zsh"),
        ],
    );
    let data = f.run(&[
        init("2025-11-25"),
        initialized(),
        tool(2, "get_patch", json!({"software":"wwn-zsh/zsh"})),
    ]);
    assert_eq!(tool_json(&data, 2)["ambiguous"], true);
}

#[cfg(unix)]
#[test]
fn sealed_patch_inventory_rejects_links_fifo_and_replacement() {
    use std::io::{BufRead, BufReader};
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    patch_manifest(&f, "");
    set_inventory(&f, &[patch_entry("wawona", "libs", "pixman")]);
    let original = f.path("patch_inventory.json");
    let alternate = f.path("outside.json");
    fs::rename(&original, &alternate).unwrap();
    let requests = [
        init("2025-11-25"),
        initialized(),
        status(2),
        tool(3, "list_patches", json!({})),
    ];
    symlink(&alternate, &original).unwrap();
    let data = f.run(&requests);
    tool_error(&data, 3);
    fs::remove_file(&original).unwrap();
    fs::hard_link(&alternate, &original).unwrap();
    let data = f.run(&requests);
    tool_error(&data, 3);
    fs::remove_file(&original).unwrap();
    rustix::fs::mknodat(
        rustix::fs::CWD,
        &original,
        rustix::fs::FileType::Fifo,
        rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
        0,
    )
    .unwrap();
    let data = f.run(&requests);
    tool_error(&data, 3);
    fs::remove_file(&original).unwrap();
    fs::rename(&alternate, &original).unwrap();

    let mut child = f
        .process()
        .arg("serve")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    fn call(input: &mut impl Write, output: &mut impl BufRead, v: Value) -> Value {
        writeln!(input, "{v}").unwrap();
        input.flush().unwrap();
        let mut line = String::new();
        assert!(output.read_line(&mut line).unwrap() > 0);
        serde_json::from_str(&line).unwrap()
    }
    call(&mut input, &mut output, init("2025-11-25"));
    writeln!(input, "{}", initialized()).unwrap();
    let response = call(&mut input, &mut output, tool(2, "list_patches", json!({})));
    assert_eq!(response["result"]["isError"], false);
    fs::rename(&original, &alternate).unwrap();
    fs::copy(&alternate, &original).unwrap();
    let response = call(&mut input, &mut output, tool(3, "list_patches", json!({})));
    assert_eq!(response["result"]["isError"], true);
    let response = call(&mut input, &mut output, patch_resource(4));
    assert_eq!(response["error"]["code"], -32002);
    let response = call(&mut input, &mut output, status(5));
    assert_eq!(
        status_json(&[response], 5)["patch_inventory"]["state"],
        "invalid"
    );
    drop(input);
    assert!(child.wait().unwrap().success());
}
