# Rust WWN-MCP: read-only migration candidate

This standalone binary coexists with the Python server. **Do not replace the
production `wwn-mcp` command, point this at a live index, or remove the Python
launcher yet.** It is a small, testable foundation, not full retrieval parity.

Public reference: WWN-MCP development
`df8d310b65f854887712cd4f7fb302456aaac0c3`, particularly
`src/wwn_mcp/{config,corpus,store,server,cli}.py` and
`tests/{test_pipeline,test_golden,test_stdio_mcp}.py`. Protocol shapes are
based on the official [MCP 2025-11-25 stdio transport][transport],
[lifecycle][lifecycle], [tools][tools], and [resources][resources] specs. The
legacy 2024-11-05 initialize handshake used by the public Python smoke is also
supported, as are 2025-03-26 and 2025-06-18 negotiations for this same limited
feature subset. A client proposing a different version receives our latest
supported version; the client may terminate if incompatible.

[transport]: https://modelcontextprotocol.io/specification/2025-11-25/basic/transports
[lifecycle]: https://modelcontextprotocol.io/specification/2025-11-25/basic/lifecycle
[tools]: https://modelcontextprotocol.io/specification/2025-11-25/server/tools
[resources]: https://modelcontextprotocol.io/specification/2025-11-25/server/resources

## Build and use with an isolated snapshot

From the repository root:

```sh
cargo test --locked --offline --manifest-path rust/Cargo.toml
cargo build --release --locked --offline --manifest-path rust/Cargo.toml
rust/target/release/wwn-mcp-rust --data-dir /absolute/snapshot-directory \
  --manifest /absolute/snapshot-corpus.toml info
```

For an MCP client, set its command to the separate binary and args to
`["--data-dir","/absolute/snapshot-directory","--manifest","/absolute/snapshot-corpus.toml","serve"]`.
Do not change the current production agent settings. The directory and
manifest are required explicitly (equivalently the existing
`WWN_MCP_DATA_DIR` and `WWN_MCP_CORPUS_TOML` variables); there is no implicit
home-directory or checkout-data lookup. The manifest is a trusted operator
config and selects the authorized source roots. Default snapshot paths are
`index.sqlite` and `corpus/` below that selected directory; inherited
`WWN_MCP_DB` or `WWN_MCP_CORPUS_DIR` cannot silently escape it.
`WWN_MCP_MODEL` / `WWN_MCP_EMBED_DIM` are accepted as bounded config metadata;
no embedding model is initialized.

Use an offline, immutable copy of a checkpointed SQLite database, with no
-wal, -shm, or -journal file and no concurrent writer. The candidate won't
create, reset, migrate, download, or write an index. It refuses sidecar files,
uses SQLite's read-only immutable connection, defensive mode, trusted schema
off, query-only settings and per-call query budget. A missing or incompatible
schema reports an explicit state rather than pretending to be a zero-result
successful corpus.

## Implemented contract and remaining parity

| Public Python command or MCP operation | Candidate |
|---|---|
| `serve` / bare stdio, initialize, initialized, ping | Implemented for a single sequential JSON-RPC session |
| `info` | Implemented: explicit snapshot availability, counts and provenance metadata |
| `tools/list` | Advertises only the implemented operations below |
| `list_projects` | Real SQLite project counts |
| `read_document` | Real indexed chunk or indexed file reference; stricter containment and line-range validation |
| `resources/list`, `resources/read` | Real `wwn://status` JSON text; no subscriptions or changes advertised |
| `resources/templates/list` | Empty because there are no resource templates |
| `search`, `search_docs`, `search_code`, `find_symbol`, `get_architecture` | **Missing:** hybrid lexical/vector retrieval, RRF, ranking and filters |
| `list_protocols`, `get_protocol` | **Missing:** protocol query and typed result parity |
| `list_patches`, `get_patch`, `wwn://patches` | **Missing:** actual patch inventory |
| `list_repos`, `where_to_edit`, `get_capability` | **Missing:** contribution routing/capability contracts |
| `fetch`, `index` | **Missing:** corpus fetch, incremental write, embed, backup/reset and atomic replacement |
| Production installer, docs/data migration, host-specific UX | **Missing:** do not replace production launcher |

Tool argument names/types, required fields, and real text content follow the
public Python API for the two supported tools; this is not byte-for-byte
schema or ranking parity. Unimplemented calls return explicit MCP errors.
The `read_document` file form requires the requested source/path to occur in
the selected index and the source to be enabled, rather than offering
arbitrary filesystem access. It rejects traversal, symlinks, hard links,
FIFOs and non-regular files; Unix reads use a directory-descriptor walk with
`NOFOLLOW` for every untrusted component. The configured source root is
operator-trusted; its root identity is verified before reading. Non-Unix
rooted file reads currently fail explicitly (indexed chunk reads remain
available). This is a deliberate limitation until a secure native Windows
path implementation is qualified.

Bounds: 64 KiB newline-framed UTF-8 input (oversize closes the connection),
256 KiB serialized output, 64 KiB documents, 256 source/statistic groups,
256 KiB manifest, 4 GiB snapshot, bounded SQL value sizes and a 2s/4-million
SQLite instruction budget. Oversized data returns an error rather than a
silent incomplete result. No raw terminal logs are mixed with JSON-RPC
stdout. Resource status says `readable`, `empty`, `missing`, or `invalid`;
the candidate does not claim a production corpus is accepted.

## Evidence and next steps

Black-box integration tests launch the actual Rust binary with cleared
environment and synthetic files/SQLite data only. They exercise the legacy
host handshake, actual tool and resource results, missing/invalid/empty
datasets, no DB/sidecar mutations, non-indexed/disabled paths, traversal,
symlink/hardlink/FIFO refusal, lifecycle and framing limits, bounded output,
and inherited override rejection. Parsing the public manifest does not read
the source roots. No live/private index, model cache, agent configuration,
or corpus downloads are used.

Next: compare actual retrieval against the existing Python golden fixtures,
implement pinned compatible embedding metadata and FTS + vector/RRF before
advertising search, then transactional indexing and backup/refusal tests.
Port the remaining catalog/routing/protocol/patch APIs and verify host
handshakes and platform parity before changing any launcher.
