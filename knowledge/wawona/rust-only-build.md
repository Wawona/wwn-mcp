# Wawona builds with Rust tools only (no Nix development)

Owner directive, 2026-12-07: Wawona is built and tested with Cargo and
`cargo xtask` only. Agents must not edit `flake.nix`, `flake.lock`, or any
`*.nix` file in Wawona, and must not run `nix develop`, `nix build`,
`nix run`, or `nix-shell` to build, test, or verify. When a change seems to
need a Nix recipe edit, put it in xtask (`slices.rs`, `xcode.rs`,
`backend.rs`, `deps.rs`) or report it as a gap.

Canonical rule: `Wawona/docs/agent-rules/wawona-nix-free-cargo.md`.

## Local lib tests on macOS without Nix

- `target/wawona-tools/{pkg-config,bindgen,uniffi-bindgen}` are xtask
  symlinks (`crate::tools::install`). Put them on `PATH` and set
  `PKG_CONFIG` to the pkg-config one.
- `PKG_CONFIG_PATH` comes from `.deps/macosx/slice.json` `pkgconfig_dirs`.
- Link needs `RUSTFLAGS` with `-L` for each `lib_dirs` entry.
- Features match the macOS slice, with `--no-default-features`:
  `smithay-protocols desktop-protocols profile-desktop-host iland-baremetal nix-ghostty-vt`.
- Running the test binary needs `DYLD_LIBRARY_PATH` set to the slice
  `lib_dirs` while slice dylibs carry install names from the store path that
  built them (for example `libxkbcommon.0.dylib`).
- `png` must stay a dependency (optional for `linux-ui`, plus dev) because
  `src/linux/thumbnail_store.rs` compiles under `test`. Dropping it broke
  every lib test build (2026-12-07 fix).
