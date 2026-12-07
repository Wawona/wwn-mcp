# Wawona repository graphs G1-G7

Location: `Wawona/.agent-device/graph/`. Every node and edge carries
`source`, `observed_at`, `confidence`.

| Graph | File | Producer |
|---|---|---|
| G1 file ledger | `ledger-rules.toml` (rules), `.build/graph/g1-ledger.json` (output, untracked) | `cargo xtask graph ledger [--check]` |
| G2 build | `g2-build.toml` | hand-traced from `xtask/src/deps.rs`, Exact `host/apple/*.mjs` |
| G3 platforms | `g3-platforms.json` | `jq` over `platforms.json` |
| G4 runtime | `g4-runtime.toml` | hand-traced |
| G5 protocols | `g5-protocols.json` | parsed from `docs/protocol-status.md` (168 interfaces, all Functional) |
| G6 change impact | `g6-impact.toml` | from `wawona-local-before-ci` |
| G7 conflicts | `g7-conflicts.toml` | pivot wins; product decisions marked blocked with a proving command |

Key facts (2026-12-07):

- G1: 1913 tracked, 100% covered. 40 pivot-conflict files (Relay, wasm, VM
  and container docs plus five Swift runners).
- Forced Vulkan ICD has one Rust owner: `wawona_bridge::forced_host_icd_name`.
- macOS bundle still ships both MoltenVK and KosmicKrisp (floor 14.0). Open.
- Swift `WWNSettingsCBridge` still maps a user Vulkan driver choice. Open.
- iOS floor disagrees across rules (13, 15, 17). Exact `app.json` ships 17.0.
- `deps.lock` slices are all `sha256-local-*`; clean checkout falls back to Nix.
- Apple builds need the Xcode toolchain (`swiftc`, `actool`, `codesign`) but no `.xcodeproj`.
