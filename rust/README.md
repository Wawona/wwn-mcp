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
checks snapshot identity at admission and each operation (Unix: device, inode,
ctime and hardlink count; all hosts: regular file, length and mtime),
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
| `list_projects` | Real manifest-scoped, typed valid-row SQLite project counts |
| `read_document` | Real indexed chunk or indexed file reference; stricter containment and line-range validation |
| `resources/list`, `resources/read` | Real `wwn://status` and sealed `wwn://patches` JSON text; no subscriptions or changes advertised |
| `resources/templates/list` | Empty because there are no resource templates |
| `search_lexical` (candidate-only diagnostic) | Real SQLite FTS5 BM25, exact public Python ASCII tokenization; filters before limit; deterministic chunk-ID tie break; only fully authorized consistent snapshots |
| `search` | Hybrid FTS5 + exact Python hashing fallback + cosine/RRF/path boosts/filters; explicitly proven hashing snapshots only; not BGE/fastembed |
| `search_docs`, `search_code`, `find_symbol`, `get_architecture` | Real admitted hashing-only hybrid filters and curated multi-project architecture aggregation with citation deduplication and raw-score sorting |
| `list_protocols`, `get_protocol` | Actual manifest-authorized typed protocol rows, exact name/interface, family/stability and distinct/format semantics; corpus-only, not runtime conformance |
| `list_patches`, `get_patch`, `wwn://patches` | Typed ingestion of real operator-selected sealed patch inventory, authorized repo scope and lookup; no live discovery yet |
| `list_repos`, `where_to_edit`, `get_capability` | **Missing:** contribution routing/capability contracts |
| `fetch`, `index` | **Missing:** corpus fetch, incremental write, embed, backup/reset and atomic replacement |
| Production installer, docs/data migration, host-specific UX | **Missing:** do not replace production launcher |

Tool argument names/types, required fields, and real text content follow the
public Python API for list_projects/read_document; this is not byte-for-byte
schema or ranking parity. Unimplemented calls return explicit MCP errors.
Status and project counts include only rows with an authorized enabled source/
project pair, bounded valid typed fields and unique chunk identifiers. Source SHA
metadata is restricted to visible sources and full 40/64-digit hex values; global
`last_indexed` is deliberately withheld because it may refer to excluded sources.

The `read_document` file form requires the requested source/path to occur in
the selected index and the source to be enabled, rather than offering
arbitrary filesystem access. It rejects traversal, symlinks, hard links,
FIFOs and non-regular files; Unix reads use a directory-descriptor walk with
`NOFOLLOW` for every untrusted component. The configured source root is
operator-trusted; on Unix a directory descriptor is held from startup and
replacement is rejected. Every requested line must match the exact line range
of an authorized indexed chunk; stale, transformed or truncated content is
refused rather than exposing unindexed material. Use chunk IDs when exact file
line coverage cannot be proven. This intentionally narrows the Python file
reader. Both the database and roots must still be operator-selected, sealed
offline copies: these checks do not establish general TOCTOU safety against a
concurrent hostile writer or prove deep snapshot immutability. Non-Unix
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

The lexical diagnostic does not itself perform hybrid retrieval. Its BM25 corpus-wide
statistics could leak excluded rows; therefore the candidate refuses mixed,
malformed, stale, missing or duplicate FTS entries, rather than filtering only
after scoring. It checks exact canonical FTS5 schema, one FTS entry per chunk
and title/text equality with the index, before ranking. The public Python
`Store._fts_search` oracle is separately runnable using standard-library-only
Python against synthetic fixtures (not a runtime dependency):

```sh
python3 rust/tests/lexical_oracle.py rust/target/release/wwn-mcp-rust
```

### Admitted hashing-only hybrid search

The public Python index used native-endian float32 blobs and only recorded
`embed_backend`, so that metadata alone cannot distinguish a clean hashing
snapshot from a mixed fastembed/hashing corpus. The Rust candidate refuses
legacy, unknown, BGE/fastembed and mixed snapshots. A qualifying sealed index
must carry **all** these exact metadata keys:

| Key | Required value |
|---|---|
| `embed_backend` | `hashing` |
| `embed_model` | matches explicitly configured model metadata (default BAAI/bge-small-en-v1.5; does NOT load BGE) |
| `embed_dim` | decimal configured dimension |
| `embed_version` | `python-md5-ascii-lower-l2-v1` |
| `embed_format` | `f32-le` |

Do not edit legacy metadata to falsely admit it. Admission verifies **every**
stored finite f32 vector against a re-embedding of its indexed text using the
public hashing algorithm (RustCrypto MD5 is pinned; feature hashing only,
not security). Collisions are inherent in this fallback; proof establishes
algorithmic vector compatibility, not cryptographic provenance. No untrusted
SQLite extension or model is loaded. The FTS schema and row consistency must
also qualify. Successful FTS/hashing admission is cached only for the same
sealed snapshot identity, rechecked at each operation; mutation or replacement
refuses subsequent queries. No claim of TOCTOU safety against a live writer.

`search` uses the Python brute-force cosine ranking, pool=max(top_k*6,40),
RRF k=60, curated path boosts, post-pool filters and stable rowid tie order,
with Python-compatible citation/snippet formatting and top_k bounded to 32.
The hash query is deterministic but not semantic BGE similarity. Hybrid
admission/vector scanning is bounded at 4 million dimension components,
16 MiB indexed text during admission, and per-operation query/wall limits.
At dim384, the component budget allows at most 10,416 chunks before another
limit may block admission. A larger real index (e.g. 30,000 chunks) is
explicitly **not qualified** by this candidate; the request fails instead of
returning truncated or falsely complete results. Future vector indexing and
budget design must qualify the full production corpus.
The result pool is bounded; warm queries do not redo all embedding proofs.
Resource status reports hashing support only after successful admission.

Optional public Python oracle (uses exact Store.search and _fmt with the
original hashing implementation and no model/extension load):
```sh
python3 rust/tests/hybrid_oracle.py rust/target/release/wwn-mcp-rust
```
Synthetic only: 534 chunks/dim384, 16 exact hybrid comparisons and 20 exact
typed-tool comparisons against actual public Python tool bodies (no FastMCP
or model download), plus real elapsed cold/warm subprocess times; not a
production benchmark. The architecture oracle covers all nine curated
projects, duplicate citations, ranking and filters.

Protocol lookup operates on validated manifest-scoped chunks without requiring
FTS or an embedding model. Invalid tags fail closed; unknown/disabled and
mismatched-source rows are excluded before tags are interpreted. Protocol
inventory/lookup are bounded at 4,096 scanned rows and 512 returned entries
plus the serialized response limit. These tools return indexed documentation,
not a current platform registry or conformance claim.

### Sealed patch inventory

Place the actual public generator output `patch_inventory.json` under the
explicitly selected sealed data directory. This is the only inventory location;
the Rust reader never scans sibling developer checkouts or dereferences artifact
paths. The operator supplies a trusted, offline inventory snapshot corresponding
to the selected manifest. An entry is metadata about a source artifact, not proof
that the file still exists, was applied, or enables a platform capability.

Missing inventory is reported as such (tool/resource errors); a genuinely empty
inventory is a successful empty result. The reader admits a bounded 256 KiB
regular file, refuses symlinks/hardlinks/FIFOs on Unix, checks identity before and
after admission and before every query, rejects duplicate keys/count mismatches,
invalid artifact categories/paths/classification, and malformed platform data.
There is no concurrent writer allowed. Non-Unix native inventory reads are
explicitly unavailable until a secure native file-opening implementation is
qualified.

Known patch-source repos must be enabled in the trusted manifest. Disabled or
unknown repos are omitted from every output and count, and a repo key shared by
enabled/disabled legacy `wawona` and `wawona-git` aliases is withheld because
the old generator cannot identify which source produced it. The lookup returns
the public qualified key/name forms and deterministic ambiguity lists in
inventory order. Unlike the historical Python first-match shortcut, same-repo
cross-category ambiguous shorthand also returns an ambiguity, requiring an
exact key. The resource preserves all authorized entry fields and the list
omits recipe details just like the public API.

Optional real Python generator + tool/resource oracle:
```sh
python3 rust/tests/patch_oracle.py rust/target/release/wwn-mcp-rust
```
The oracle generates actual inventory from four synthetic repo layouts, then
compares 15 exact tool/resource outputs (including multi-repo ambiguity).
It never scans live checkout roots. Native Rust discovery and transactional
inventory building remain a separate unimplemented writer phase.

The static contributor routing/capability API remains unimplemented in this
checkpoint. The public historical catalog still contains obsolete Nix,
wwn-ssh and platform assertions; do not present it as live North Star
authority. Preserve it as a separately versioned historical source when
porting and distinguish it from current executable capability admission.

Next: actual BGE-compatible retrieval and metadata migration/indexing are
still missing; transactional indexing and backup/refusal tests remain open.
Port the remaining catalog/routing/protocol/patch APIs and verify host
handshakes and platform parity before changing any launcher.
