mod catalog;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod chunk;
mod config;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod git_source;
mod hybrid;
mod index;
mod patches;
mod store;

use config::{Command, Corpus, Fallible, Settings};
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::{self, BufRead, Read, Write};
use store::{LexicalArgs, Store};

const MAX_INPUT: u64 = 65_536;
const MAX_OUTPUT: usize = 262_144;
const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");
const LATEST: &str = "2025-11-25";

#[derive(PartialEq)]
enum Lifecycle {
    New,
    AwaitInitialized,
    Ready,
}

struct Server {
    state: Lifecycle,
    settings: Settings,
    corpus: Corpus,
    store: Store,
    patches: patches::Inventory,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DocumentArgs {
    #[serde(rename = "ref")]
    reference: String,
    start: Option<u32>,
    end: Option<u32>,
}

fn default_top_k() -> u32 {
    8
}
fn default_symbol_k() -> u32 {
    10
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchDocsArgs {
    query: String,
    project: Option<String>,
    #[serde(default = "default_top_k")]
    top_k: u32,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchCodeArgs {
    query: String,
    project: Option<String>,
    lang: Option<String>,
    #[serde(default = "default_top_k")]
    top_k: u32,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SymbolArgs {
    name: String,
    project: Option<String>,
    #[serde(default = "default_symbol_k")]
    top_k: u32,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ArchitectureArgs {
    topic: String,
    #[serde(default = "default_top_k")]
    top_k: u32,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProtocolFilters {
    family: Option<String>,
    stability: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProtocolName {
    name: String,
}

fn alias_args(
    query: String,
    project: Option<String>,
    lang: Option<String>,
    kind: &str,
    top_k: u32,
) -> LexicalArgs {
    LexicalArgs {
        query,
        kind: Some(kind.into()),
        project,
        lang,
        top_k,
    }
}

fn result(id: Value, body: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":body})
}
fn error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}
fn tool_result(id: Value, body: Fallible<Value>) -> Value {
    match body {
        Ok(body) => result(
            id,
            json!({"content":[{"type":"text","text":body.to_string()}],"isError":false}),
        ),
        Err(message) => result(
            id,
            json!({"content":[{"type":"text","text":message}],"isError":true}),
        ),
    }
}

fn request_id(id: &Value) -> bool {
    matches!(id, Value::String(s) if !s.is_empty() && s.len() <= 128)
        || matches!(id, Value::Number(n) if n.is_i64() || n.is_u64())
}

fn list_params(params: &Value) -> bool {
    // This tiny fixed list needs no pagination. Any cursor is invalid.
    params.is_object() && params.as_object().is_some_and(|o| o.is_empty())
}
fn plain_params(params: &Value) -> bool {
    params.is_object() && params.as_object().is_some_and(|o| o.is_empty())
}

fn tools() -> Value {
    json!({"tools":[
        {"name":"list_projects","description":"List indexed projects and their chunk counts in the selected sealed snapshot.",
         "inputSchema":{"type":"object","properties":{},"additionalProperties":false},
         "annotations":{"readOnlyHint":true}},
        {"name":"read_document","description":"Read an indexed chunk by id or an indexed source/relative/path by optional one-based inclusive lines.",
         "inputSchema":{"type":"object","properties":{
           "ref":{"type":"string","description":"Indexed chunk identifier or source/relative/path"},
           "start":{"anyOf":[{"type":"integer","minimum":1},{"type":"null"}],"default":null},
           "end":{"anyOf":[{"type":"integer","minimum":1},{"type":"null"}],"default":null}},
           "required":["ref"],"additionalProperties":false},
         "annotations":{"readOnlyHint":true}},
        {"name":"search_lexical","description":"Lexical-only SQLite FTS5 BM25 (lower is better). Requires a fully authorized, consistent sealed FTS snapshot. No vector, semantic or hybrid retrieval.",
         "inputSchema":{"type":"object","properties":{
           "query":{"type":"string","maxLength":4096},
           "kind":{"anyOf":[{"enum":["docs","code","protocol","patch","text"]},{"type":"null"}]},
           "project":{"anyOf":[{"type":"string"},{"type":"null"}]},
           "lang":{"anyOf":[{"type":"string"},{"type":"null"}]},
           "top_k":{"type":"integer","minimum":1,"maximum":32,"default":8}},
           "required":["query"],"additionalProperties":false},
         "annotations":{"readOnlyHint":true}},
        {"name":"search","description":"Hybrid lexical + deterministic hashing-vector RRF, only for explicitly admitted hashing snapshots. BGE/fastembed and legacy unproven embeddings are refused.",
         "inputSchema":{"type":"object","properties":{
           "query":{"type":"string","maxLength":4096},
           "kind":{"anyOf":[{"enum":["docs","code","protocol","patch","text"]},{"type":"null"}]},
           "project":{"anyOf":[{"type":"string"},{"type":"null"}]},
           "lang":{"anyOf":[{"type":"string"},{"type":"null"}]},
           "top_k":{"type":"integer","minimum":1,"maximum":32,"default":8}},
           "required":["query"],"additionalProperties":false},
         "annotations":{"readOnlyHint":true}},
        {"name":"search_docs","description":"Search documents with the explicitly admitted hashing-only hybrid backend.",
         "inputSchema":{"type":"object","properties":{"query":{"type":"string","maxLength":4096},"project":{"anyOf":[{"type":"string"},{"type":"null"}]},"top_k":{"type":"integer","minimum":1,"maximum":32,"default":8}},"required":["query"],"additionalProperties":false},"annotations":{"readOnlyHint":true}},
        {"name":"search_code","description":"Search source code with the explicitly admitted hashing-only hybrid backend.",
         "inputSchema":{"type":"object","properties":{"query":{"type":"string","maxLength":4096},"project":{"anyOf":[{"type":"string"},{"type":"null"}]},"lang":{"anyOf":[{"type":"string"},{"type":"null"}]},"top_k":{"type":"integer","minimum":1,"maximum":32,"default":8}},"required":["query"],"additionalProperties":false},"annotations":{"readOnlyHint":true}},
        {"name":"find_symbol","description":"Find a source-code symbol using the explicitly admitted hashing-only hybrid backend.",
         "inputSchema":{"type":"object","properties":{"name":{"type":"string","maxLength":4096},"project":{"anyOf":[{"type":"string"},{"type":"null"}]},"top_k":{"type":"integer","minimum":1,"maximum":32,"default":10}},"required":["name"],"additionalProperties":false},"annotations":{"readOnlyHint":true}},
        {"name":"get_architecture","description":"Retrieve curated architecture documents, hashing-only hybrid backend; does not prove current platform acceptance.",
         "inputSchema":{"type":"object","properties":{"topic":{"type":"string","maxLength":4096},"top_k":{"type":"integer","minimum":1,"maximum":32,"default":8}},"required":["topic"],"additionalProperties":false},"annotations":{"readOnlyHint":true}},
        {"name":"list_protocols","description":"List indexed protocols from manifest-authorized sources, optionally filtered by family or stability. Corpus inventory, not runtime conformance.",
         "inputSchema":{"type":"object","properties":{"family":{"anyOf":[{"type":"string"},{"type":"null"}]},"stability":{"anyOf":[{"type":"string"},{"type":"null"}]}},"additionalProperties":false},"annotations":{"readOnlyHint":true}},
        {"name":"get_protocol","description":"Retrieve indexed protocol or interface descriptions by exact name. Corpus inventory, not runtime support.",
         "inputSchema":{"type":"object","properties":{"name":{"type":"string","maxLength":128}},"required":["name"],"additionalProperties":false},"annotations":{"readOnlyHint":true}},
        {"name":"list_patches","description":"List authorized artifacts in the explicitly selected sealed patch inventory; no runtime support claim.",
         "inputSchema":{"type":"object","properties":{},"additionalProperties":false},"annotations":{"readOnlyHint":true}},
        {"name":"get_patch","description":"Resolve an authorized patch entry by exact key or qualified/short name. Ambiguous matches are explicit.",
         "inputSchema":{"type":"object","properties":{"software":{"type":"string","maxLength":384}},"required":["software"],"additionalProperties":false},"annotations":{"readOnlyHint":true}}
    ]})
}

fn resource_list() -> Value {
    json!({"resources":[{"uri":"wwn://status","name":"status","description":"Read-only snapshot availability, counts and backend status.","mimeType":"application/json"},
        {"uri":"wwn://patches","name":"patches","description":"Manifest-authorized sealed patch inventory; no runtime support claim.","mimeType":"application/json"}]})
}

impl Server {
    fn handle(&mut self, request: Value) -> Option<Value> {
        let Some(obj) = request.as_object() else {
            return Some(error(Value::Null, -32600, "Invalid Request"));
        };
        let id = obj.get("id");
        if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0")
            || obj.get("method").and_then(Value::as_str).is_none()
            || id.is_some_and(|v| !request_id(v))
        {
            return Some(error(Value::Null, -32600, "Invalid Request"));
        }
        let method = obj["method"].as_str().unwrap();
        let mut params = obj.get("params").cloned().unwrap_or_else(|| json!({}));
        // MCP request metadata is protocol-level (progress token, etc.), not
        // a tool argument. No progress notifications are advertised yet.
        let bad_meta = params
            .as_object_mut()
            .and_then(|p| p.remove("_meta"))
            .is_some_and(|meta| !meta.is_object());

        // Notifications never receive a JSON-RPC reply. Unknown notifications
        // are ignored; only a correctly sequenced initialized changes state.
        let Some(id) = id.cloned() else {
            if !bad_meta
                && method == "notifications/initialized"
                && self.state == Lifecycle::AwaitInitialized
                && plain_params(&params)
            {
                self.state = Lifecycle::Ready;
            }
            return None;
        };
        if bad_meta {
            return Some(error(id, -32602, "Invalid request metadata"));
        }
        if method == "ping" {
            return Some(if plain_params(&params) {
                result(id, json!({}))
            } else {
                error(id, -32602, "Invalid params")
            });
        }
        if method == "initialize" {
            if self.state != Lifecycle::New {
                return Some(error(id, -32600, "Already initialized"));
            }
            let version = params.get("protocolVersion").and_then(Value::as_str);
            let client = params.get("clientInfo");
            if !params.is_object()
                || version.is_none_or(|v| v.is_empty() || v.len() > 32)
                || !params.get("capabilities").is_some_and(Value::is_object)
                || !client.is_some_and(|c| {
                    c.get("name")
                        .and_then(Value::as_str)
                        .is_some_and(|s| !s.is_empty())
                        && c.get("version")
                            .and_then(Value::as_str)
                            .is_some_and(|s| !s.is_empty())
                })
            {
                return Some(error(id, -32602, "Invalid initialize params"));
            }
            let version = match version.unwrap() {
                "2024-11-05" => "2024-11-05", // public Python host smoke
                "2025-03-26" => "2025-03-26",
                "2025-06-18" => "2025-06-18",
                "2025-11-25" => "2025-11-25",
                _ => LATEST,
            };
            self.state = Lifecycle::AwaitInitialized;
            return Some(result(
                id,
                json!({
                    "protocolVersion":version,
                    "capabilities":{"tools":{"listChanged":false},"resources":{"listChanged":false,"subscribe":false}},
                    "serverInfo":{"name":"wwn-mcp","version":SERVER_VERSION}
                }),
            ));
        }
        if self.state != Lifecycle::Ready {
            return Some(error(
                id,
                -32000,
                "Initialize and send notifications/initialized first",
            ));
        }

        let response = match method {
            "tools/list" => {
                if list_params(&params) {
                    result(id, tools())
                } else {
                    error(id, -32602, "Invalid cursor or params")
                }
            }
            "resources/list" => {
                if list_params(&params) {
                    result(id, resource_list())
                } else {
                    error(id, -32602, "Invalid cursor or params")
                }
            }
            "resources/templates/list" => {
                if list_params(&params) {
                    result(id, json!({"resourceTemplates":[]}))
                } else {
                    error(id, -32602, "Invalid cursor or params")
                }
            }
            "resources/read" => {
                let uri = params.get("uri").and_then(Value::as_str);
                match uri {
                    Some("wwn://status") => {
                        let mut status = self.store.status(&self.settings, &self.corpus);
                        status["patch_inventory"] = self.patches.status();
                        result(
                            id,
                            json!({"contents":[{"uri":"wwn://status","mimeType":"application/json","text":status.to_string()}]}),
                        )
                    }
                    Some("wwn://patches") => match self.patches.resource() {
                        Ok(inventory) => result(
                            id,
                            json!({"contents":[{"uri":"wwn://patches","mimeType":"application/json","text":inventory.to_string()}]}),
                        ),
                        Err(reason) => error(id, -32002, reason),
                    },
                    Some(_) => error(
                        id,
                        -32002,
                        "Resource unavailable in read-only migration candidate",
                    ),
                    None => error(id, -32602, "Invalid resource params"),
                }
            }
            "tools/call" => {
                let name = params.get("name").and_then(Value::as_str);
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                match name {
                    Some("list_patches") => {
                        if plain_params(&args) {
                            tool_result(id, self.patches.list())
                        } else {
                            error(id, -32602, "Invalid list_patches arguments")
                        }
                    }
                    Some("get_patch") => match serde_json::from_value::<patches::PatchArgs>(args) {
                        Ok(a) => tool_result(id, self.patches.get(&a.software)),
                        Err(_) => error(id, -32602, "Invalid get_patch arguments"),
                    },
                    Some("list_projects") => {
                        if plain_params(&args) {
                            tool_result(id, self.store.list_projects())
                        } else {
                            error(id, -32602, "Invalid list_projects arguments")
                        }
                    }
                    Some("search") => match serde_json::from_value::<LexicalArgs>(args) {
                        Ok(args) => tool_result(id, self.store.search_hybrid(&self.settings, args)),
                        Err(_) => error(id, -32602, "Invalid search arguments"),
                    },
                    Some("search_docs") => match serde_json::from_value::<SearchDocsArgs>(args) {
                        Ok(a) => tool_result(
                            id,
                            self.store.search_hybrid(
                                &self.settings,
                                alias_args(a.query, a.project, None, "docs", a.top_k),
                            ),
                        ),
                        Err(_) => error(id, -32602, "Invalid search_docs arguments"),
                    },
                    Some("search_code") => match serde_json::from_value::<SearchCodeArgs>(args) {
                        Ok(a) => tool_result(
                            id,
                            self.store.search_hybrid(
                                &self.settings,
                                alias_args(a.query, a.project, a.lang, "code", a.top_k),
                            ),
                        ),
                        Err(_) => error(id, -32602, "Invalid search_code arguments"),
                    },
                    Some("find_symbol") => match serde_json::from_value::<SymbolArgs>(args) {
                        Ok(a) => tool_result(
                            id,
                            self.store.search_hybrid(
                                &self.settings,
                                alias_args(a.name, a.project, None, "code", a.top_k),
                            ),
                        ),
                        Err(_) => error(id, -32602, "Invalid find_symbol arguments"),
                    },
                    Some("get_architecture") => {
                        match serde_json::from_value::<ArchitectureArgs>(args) {
                            Ok(a) => tool_result(
                                id,
                                self.store.search_architecture(
                                    &self.settings,
                                    alias_args(a.topic, None, None, "docs", a.top_k),
                                ),
                            ),
                            Err(_) => error(id, -32602, "Invalid get_architecture arguments"),
                        }
                    }
                    Some("list_protocols") => match serde_json::from_value::<ProtocolFilters>(args)
                    {
                        Ok(a) => tool_result(id, self.store.list_protocols(a.family, a.stability)),
                        Err(_) => error(id, -32602, "Invalid list_protocols arguments"),
                    },
                    Some("get_protocol") => match serde_json::from_value::<ProtocolName>(args) {
                        Ok(a) => tool_result(id, self.store.get_protocol(&a.name)),
                        Err(_) => error(id, -32602, "Invalid get_protocol arguments"),
                    },
                    Some("search_lexical") => match serde_json::from_value::<LexicalArgs>(args) {
                        Ok(args) => tool_result(id, self.store.search_lexical(args)),
                        Err(_) => error(id, -32602, "Invalid search_lexical arguments"),
                    },
                    Some("read_document") => match serde_json::from_value::<DocumentArgs>(args) {
                        Ok(args) => tool_result(
                            id,
                            self.store.read_document(
                                &self.corpus,
                                &args.reference,
                                args.start,
                                args.end,
                            ),
                        ),
                        Err(_) => error(id, -32602, "Invalid read_document arguments"),
                    },
                    Some(_) => error(
                        id,
                        -32602,
                        "Tool unavailable in read-only migration candidate",
                    ),
                    None => error(id, -32602, "Invalid tool params"),
                }
            }
            _ => error(id, -32601, "Method not found"),
        };
        Some(response)
    }
}

fn write_frame(out: &mut impl Write, response: Value) -> io::Result<()> {
    let mut bytes = serde_json::to_vec(&response)?;
    if bytes.len() as u64 >= MAX_OUTPUT as u64 {
        let id = response.get("id").cloned().unwrap_or(Value::Null);
        bytes = serde_json::to_vec(&error(id, -32000, "Response exceeds configured limit"))?;
    }
    out.write_all(&bytes)?;
    out.write_all(b"\n")?;
    out.flush()
}

fn serve(mut server: Server, mut input: impl BufRead, mut out: impl Write) -> io::Result<()> {
    loop {
        let mut frame = Vec::new();
        // take() caps actual allocation even for an unterminated oversized
        // stream. Close on framing overflow, rather than drain unbounded bytes.
        let n = (&mut input)
            .take(MAX_INPUT + 1)
            .read_until(b'\n', &mut frame)?;
        if n == 0 {
            return Ok(());
        }
        if n as u64 > MAX_INPUT {
            write_frame(
                &mut out,
                error(Value::Null, -32700, "Input frame exceeds configured limit"),
            )?;
            return Ok(());
        }
        if frame.last() != Some(&b'\n') {
            write_frame(
                &mut out,
                error(Value::Null, -32700, "Unterminated input frame"),
            )?;
            return Ok(());
        }
        if frame.iter().all(|c| c.is_ascii_whitespace()) {
            continue;
        }
        match serde_json::from_slice::<Value>(&frame) {
            Ok(request) => {
                if let Some(response) = server.handle(request) {
                    write_frame(&mut out, response)?;
                }
            }
            Err(_) => write_frame(&mut out, error(Value::Null, -32700, "Parse error"))?,
        }
    }
}

fn main() {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if args == ["--help"] || args == ["-h"] {
        println!("wwn-mcp-rust --data-dir DIR --manifest FILE [serve|info|index]\nIndex creates a new local sealed snapshot only; no overwrite. Requires an explicit sealed dataset snapshot; not a production replacement.");
        return;
    }
    let (command, settings) = Settings::load(args).unwrap_or_else(|e| {
        eprintln!("wwn-mcp-rust: {e}");
        std::process::exit(2)
    });
    let corpus = Corpus::load(&settings).unwrap_or_else(|e| {
        eprintln!("wwn-mcp-rust: {e}");
        std::process::exit(2)
    });
    if matches!(command, Command::Index) {
        match index::build(&settings, &corpus) {
            Ok(receipt) => println!("{receipt}"),
            Err(reason) => {
                eprintln!("wwn-mcp-rust: {reason}");
                std::process::exit(1);
            }
        }
        return;
    }
    let mut store = Store::open(&settings, &corpus);
    let patches = patches::Inventory::load(&settings, &corpus);
    match command {
        Command::Index => unreachable!(),
        Command::Info => {
            let mut status = store.status(&settings, &corpus);
            status["patch_inventory"] = patches.status();
            let text = status.to_string();
            if text.len() >= MAX_OUTPUT {
                eprintln!("wwn-mcp-rust: status exceeds configured limit");
                std::process::exit(1);
            }
            println!("{text}");
        }
        Command::Serve => {
            let server = Server {
                state: Lifecycle::New,
                settings,
                corpus,
                store,
                patches,
            };
            if serve(server, io::stdin().lock(), io::stdout().lock()).is_err() {
                eprintln!("wwn-mcp-rust: stdio transport failed");
                std::process::exit(1);
            }
        }
    }
}
