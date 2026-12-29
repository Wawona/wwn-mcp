# Rust WWN-MCP: sealed snapshot migration candidate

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
-wal, -shm, or -journal file and no concurrent writer. The `serve` and `info` reader never creates, resets, migrates, downloads,
or writes an index. The separate, explicit local `index` CLI creates only a
new destination (see below). The reader refuses sidecar files,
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
| `index` | Explicit literal local files or offline pinned public-attested Git objects with bounded tree discovery; transactional new sealed hashing snapshot, no overwrite or network fetch |
| `fetch`, incremental index, backup/reset/replacement | **Missing:** network fetch, broad discovery, incremental updates and replacing an existing destination |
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
admission/vector scanning is bounded by **64 MiB streamed f32 vector bytes**
and 65,536 rows, plus 16 MiB indexed text during admission and unchanged
per-operation 2-second/SQLite instruction limits. At dim384, the byte budget
permits at most 43,690 rows before another bound may block admission.
Every vector is borrowed from the active SQLite row, compared against a reused
embedding buffer, then released; no whole-vector cache or truncated rankings.
Warm queries scan the certified vector corpus once, not repeat FTS/hash
admission, and status aggregates all authorized counts in one visibility pass.
This replaces the former arbitrary 4-million-component refusal with a measured
streamed-byte capacity bound. Actual 30,240-row synthetic corpus verified below;
the full real production corpus, including larger/mixed texts and BGE, remains
unqualified.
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

### Explicit new sealed snapshot writer (macOS/Linux implementation)

The separately invoked `index` CLI writes only a new snapshot into an existing
owner-controlled output directory. The manifest must explicitly list literal
relative file names for enabled **local** sources, or use the pinned offline Git
admission described below. Example manifest for an
operator-owned offline directory of fixture files:

```toml
[[source]]
name = "fixture"
project = "wawona"
kind = "local"
path = "source"
include = ["guide.md", "src/main.rs", "protocol.xml"]
platform = ["all"]
license = "MIT"
stability = "stable"
```

```sh
rust/target/release/wwn-mcp-rust --data-dir /absolute/new-output-dir \
  --manifest /absolute/fixture-corpus.toml index
rust/target/release/wwn-mcp-rust --data-dir /absolute/new-output-dir \
  --manifest /absolute/fixture-corpus.toml serve
```

The output directory must be owned by the effective user and not group/world
writable. The writer takes a nonblocking exclusive directory lock and refuses
existing `index.sqlite`, SQLite sidecars, an old patch inventory, or an alternate
database path. It never deletes or overwrites those artifacts. Use a new
directory for each rebuild, including when sources are unchanged, changed or
deleted; remove deleted files from the explicit manifest for the next rebuild.
This is **not incremental indexing**. No automatic glob discovery, exclude
patterns for local files, source downloads, web-mirror crawling, or implicit
sibling checkouts are performed. The only discovery exception is bounded pinned
Git tree expansion below. The 1,024-file, 64 KiB/file, 16 MiB source text and
hashing admission budgets fail closed. Roots and files must be sealed offline;
directory-descriptor walks reject traversal, symlinks, hardlinks, FIFOs and
changed-during-read identities. Disabled sources and unlisted files are not read.

Supported chunkers: Markdown headings, public heuristic code symbols plus
overlapping 60-line windows, plain text/JSON, patch whole-file chunks and
Wayland XML interface/request/event/enum extraction with DTD/entity loading
prohibited. Malformed/non-protocol XML is only text, not protocol evidence.
HTML/PDF and other unsupported formats explicitly refuse the index. Chunk IDs,
content hashes, metadata and float32 hashing vectors use the public legacy
algorithms with SHA-1/MD5 for compatibility identifiers/feature hashing only,
not security; local origin provides path citations and explicit manifest
license/stability/platform tags, not a fabricated Git commit or remote URL.
Metadata is not a current platform capability statement.

A private staging directory and SQLite transaction hold the entire new DB.
The writer runs SQLite integrity and FTS checks plus the **same exact sealed
reader visibility, FTS consistency and rehashing admission** before publication.
It closes and flushes the DB/stage, then atomically publishes via macOS/Linux
kernel no-replace rename; directory fsync succeeds or is explicitly reported as
`directory-sync-failed` after publication. The rename is the commit point: a
signal before the final check rolls back/discards unpublished staging; a signal
racing that atomic operation may publish the complete DB. No failure path
removes existing or already-published snapshots. Cooperative SIGINT/SIGTERM and
ordinary failures clean owned staging, leaving no output. SIGKILL/power loss
can leave a private random staging directory, which is not a published snapshot;
do not automatically delete an unverified abandoned path. This is not
protection against a concurrent hostile same-user filesystem writer. macOS
execution is qualified; Linux uses the corresponding kernel no-replace API but
requires hosted verification; other host writers explicitly refuse.

Optional actual Python index oracle:

```sh
python3 rust/tests/index_oracle.py rust/target/release/wwn-mcp-rust
```

The oracle compares all 15 indexed rows/IDs/text/content hashes/tags/float32
embeddings/FTS rows generated by public `_index_source` across 9 literal fixture
files, plus 8 exact index-to-serve hybrid results. Additional real subprocess
tests exercise new→serve, unchanged/mutated/deleted rebuild, previous snapshot
byte preservation, invalid-path/duplicate-ID failures after staging, locked
destination rejection, and actual SIGTERM before publication.

### Offline pinned public Git objects (no fetch)

The writer also accepts an explicitly attested public Git source, **only** from
an already available owner-controlled bare SHA-1 mirror under the selected
`<data-dir>/corpus/<source-name>` (or the contained corpus override).
Example manifest (replace the example URL and full commit ID with an operator
verified public source; the candidate does not discover/verify remote visibility):

```toml
[[source]]
name = "public-source"
project = "wawona"
kind = "git"
public = true
url = "https://github.com/owner/repository.git"
ref = "0123456789abcdef0123456789abcdef01234567"
include = ["README.md", "docs/**/*.md", "src/**/*.rs"]
```

The public attestation and exact canonical HTTPS GitHub owner/repository URL
must match the offline mirror's declared origin; credential userinfo, query,
fragment, private/local paths, branch names, abbreviations, missing/noncommit
objects and unsupported formats fail closed. This is local proof of the
selected object and origin declaration, **not** proof that a remote is public,
that the object exists upstream, that it is signed, or that network fetching
has been performed. No other hosts, SHA-256 format, alternates, shallow/promisor
extensions, Git worktrees or arbitrary repository config are admitted.

No checkout, external command from the source, hooks, Git config includes,
credential helper, replacement refs, lazy fetch or network protocol is used.
The reader is one fixed `/usr/bin/git cat-file --batch` child per source, launched with
a clean constrained environment, stderr suppressed, a private disposable bare
Git context, and the separately checked local object directory. Admission
rejects links, inappropriate ownership/writability, unsupported object layouts
and nonempty objects/info extensions (including alternates); loose and
pack/idx mirrors are tested. Each sequential request is exactly a validated 40-hex object ID plus LF.
Nonblocking bounded framing accepts only the matching ID/type/canonical size
header, exact payload bytes and terminating LF, and independently recomputes
the Git SHA-1 ID. Malformed framing, hash mismatch, EOF, timeout or interruption
poisons and kills/reaps the child; drop closes stdin and reaps/kills it too.
No unbounded pipelining or output transcript, and stderr is suppressed.
Raw tree modes/names/IDs are parsed, duplicate entries rejected, and traversal
resolves only the pinned commit tree, never mutable HEAD/ref names or a
worktree. Symlinks/gitlinks/submodules and unsafe path components in selected
scope are rejected before reading blobs.

Git accepts literal paths and only the narrow `literal-dir/**/*.extension`
pattern. Directory trees are bounded, selected paths sorted in each glob,
empty expansions or duplicates fail rather than silently guessing, and
no other wildcard or exclude syntax is supported. Graph caps include 8,192
object files/256 MiB object storage, 1 MiB each commit/tree, 8 MiB tree bytes,
8,192 unique tree rows, 32,768 traversal steps, depth 16, 1,024 selected files
and 64 KiB/blob. Commands and source admission have bounded output/time
(3 seconds per object response, 30 seconds and 4,096 object requests per source). These are
conservative candidate limits, not full real-world repository coverage.
The operator must provide a sealed owner-controlled mirror; object ID
verification avoids trusting mutable path names but is not cryptographic proof
of author identity or protection against a hostile concurrent same-user process.

Indexed result URLs cite the exact verified commit and encoded relative path;
source SHA metadata comes from the admitted local commit object, not a mutable
branch. The bare mirror's filesystem files are never read through
`read_document`; use indexed chunk IDs. Git public metadata is not a capability
or runtime support claim.

Actual offline tests construct synthetic loose and packed mirrors, mutate HEAD
and original replacement refs, pin an earlier commit, verify selected blobs,
citations and source SHAs, and reject noncommit/wrong pins, credential URLs,
unsafe config, alternates, link/submodule paths, malformed duplicate trees,
empty/oversized glob expansion and forged object content. No real remote was
contacted. Network fetch, actual upstream visibility/authenticity verification
and secure Git transport remain separate gates.

Next: actual BGE-compatible retrieval, authorized network fetch, incremental
updates, transactional patch generation and data migration/verified replacement
are still missing.
Port the remaining catalog/routing/protocol/patch APIs and verify host
handshakes and platform parity before changing any launcher.

### Bounded synthetic capacity benchmark (macOS release)

Run the optional benchmark with the built release binary. It generates 30,240
chunks from 378 explicit throwaway Markdown files (no live corpus), measures
actual writer/server child peak RSS with OS time, performs actual first/warm/
repeat queries and status, then compares two entire public Python brute-force
searches on the same sealed snapshot after the Rust server exits.

```sh
python3 rust/tests/capacity_bench.py rust/target/release/wwn-mcp-rust
```

Measured on the user's M1 MacBook Air, same synthetic fixture:
- Before: former 4M-dimension cap refused 30,240 rows, output remained absent.
- New: 30,240-row index (dim384, 46,448,640 streamed vector bytes), 676.16 ms,
  19,283,968 bytes peak RSS, 71,077,888-byte sealed DB.
- Actual first query including admission 173.01 ms; eight warm calls median
  33.74 ms and max 39.24 ms, status 34.18 ms, 16,252,928 bytes server peak RSS.
  Repeated exact results and full Python brute-force oracle comparisons 2/2;
  no whole-vector cache or repeated admission on warm requests.
- Separate 120-file synthetic pinned Git fixture before/after batch child:
  4.99 s to 0.24 s (same actual chunk/FTS/metadata rows), approximately 20.8x
  wall-time improvement on this fixture, not a real remote benchmark.

Figures are environment- and workload-specific, not production SLAs. The byte,
row, text, SQL and wall limits still fail closed. Network fetch and real BGE
admission remain separate gates.

### Actual public Wawona corpus qualification (2026-12-29)

The synthetic fixtures are supplemented by a **bounded actual public-source**
replay. Credential-free public `git ls-remote` observed Wawona's development
ref at `557976c140e038c2cc1dcfc83e5ce50121384cc2` on 2026-12-29. The replay
uses that immutable commit's already available public Git objects; it never
fetches, reads a worktree, follows a submodule or uses a user's live index.

```sh
rust/tests/public_corpus_qualification.sh \
  /absolute/trusted-public-Wawona-bare-mirror/objects \
  rust/target/release/wwn-mcp-rust /absolute/existing-output-parent
```

Requires Git, Bash and jq for the qualification assertions (not the MCP
runtime). Supply an explicitly trusted, owner-controlled, offline public Git
object directory, not the repository or a worktree. Source reads use a
disposable bare context with only this `GIT_OBJECT_DIRECTORY`; original
repository configs/includes/refs are never loaded. Alternate/info
extensions, promisor packs, symlinks, hardlinks and group/world-writable
source directory metadata refuse before any object read. The operator must
seal the source offline; this does not protect against concurrent hostile
same-user modification of an arbitrary object database.

The script copies only the selected commit, complete ancestor tree
bytes, ten explicitly enumerated documentation/manifest blobs and the public
`.gitattributes` metadata required by Git's tree validation. Each object is
recomputed and matched to its original ID. This bounded literal-scope object
subset is **not a complete mirror**, cannot resolve unselected objects, and
is not a new fabricated commit. No network or user Git settings are admitted.
Raw object copying has a 25 MiB total cap and 1 MiB individual cap. The original
source checkout and any existing snapshots are never modified.

Initial receipt at candidate `0a589d34e072387fef3816b6e308efe27379862c`
(before the stricter source-input and explicit model-status correction):

- 17 public Git objects, 64,729 raw bytes, ten selected files; 50 actual
  chunks (46 docs / 4 text), 384-dimensional deterministic hashing vectors,
  sealed SQLite file 348,160 bytes, directory sync confirmed.
- Real `initialize`, project counts, hybrid search, lexical search,
  `search_docs`, architecture retrieval and status calls. Every search
  result cited the immutable public Git commit. Hybrid status went from
  pending to admitted after real vector/FTS validation, **not BGE**.
- Read the indexed `platforms.json` chunk through its returned ID and compared
  bytes to lines 1–60 of the actual Git blob. Bare mirror path reads and
  unavailable `get_capability` were explicitly refused. The actual declared
  inventory contains 15 distinct targets, not 15 verified products.
- Local receipt SHA-256s: object ledger
  `5dc1a0f6dfc88e499e6e044ac2802e422f2451031785cdbe2cd5f61e236dab77`,
  SQLite `4dbdd201e92526c54fa8dffe22e6fe4aafa174af2c75e5b24cb4f69d3e104434`,
  protocol responses
  `9148e2710c92d9a975896729e1c1e74e0e9cc68c45e0376e375ea4aa834d01d1`,
  chunk response `d47c6ede37c51019c9687d2a2e82b9e0b58ddae85707608a5766ee0b3a87e0cc`.
  Receipts belong to this local qualification; the script regenerates them in
  its new private run directory instead of committing indexed public text.

**Current-policy boundary:** the selected development `platforms.json` is
an authoritative declaration of scope at its pin, not proof of tested
availability. Its `DESKTOP_TARGETS` includes Linux while the prose
`docs/agent-rules/wawona-all-targets.md` omits Linux; its iOS notes still
specify no Machines/Settings tab bar, an outdated direction relative to the
current design. The same pin's historical concept and availability labels
must therefore not be interpreted as present-day native product evidence.
Public draft ref observations were North Star #259
`8f293089be71c745d82605baf415681db3e9c436` (not locally available for audit),
Apple OS longevity #294 `8f021d19988712d0ed4735c0d6dd10057bdb7502`, and
North Star gate #295 `a2d91220f7957419573f000c64d855016971e449`.
The latter two locally inspected draft objects separately address longevity
rules and retention of platform identities/laws; they are not merged into
this development snapshot and were not indexed as if they were.
Security/status follow-up replay: the same exact 17 public objects were
supplied in a standalone object-directory fixture whose neighboring Git
config was intentionally malformed. The fixed disposable source context
admitted all ten files without reading that original config. Object ledger,
SQLite and exact chunk response SHA-256s are unchanged; the updated protocol
response SHA-256 is
`34ba1c1a090c3aee197271b95c16b8b000b21bb13c02337c4e9045eb85fd38a5`.
Status now explicitly reports `model: null` (no learned model loaded),
`requested_model_metadata` and `requested_embed_dim` as settings, and no
`admitted_embedding` or `embed_dim` until actual hash admission. Once admitted,
`admitted_embedding` identifies deterministic feature hashing, algorithm
`python-md5-ascii-lower-l2-v1`, `f32-le`, verified dimension and matching
metadata label. A replaced/invalid snapshot clears all admitted fields.
The configured BAAI label is provenance metadata only, never a BGE claim.

The independent synthetic input rejection fixture can be reproduced with:

```sh
rust/tests/public_source_rejection.sh rust/target/release/wwn-mcp-rust
```

A typed capability API must distinguish intended scope, policy limits,
implementation claims and actual independent evidence at a resolved pin.
It remains unavailable rather than hardcoding the obsolete catalog or
claiming that the retrieved documentation proves release readiness.
