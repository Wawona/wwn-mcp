# Wawona multi-repo development model

Wawona development is split across the **Wawona GitHub organization**
(`github.com/Wawona/*`). The monolithic era. All patched software living under
`Wawona/dependencies/`. Is over. Today:

- **`Wawona/Wawona`** is the **integration layer**: Smithay compositor, SwiftUI
  apps, Android packaging, `flake.nix` that wires everything together.
- **`wwn-toolchain`** owns the cross-compile framework, substrate libraries, and
  `wawona-pty`.
- **`wwn-*` repos** own headline patched upstreams and compositors (iland,
  weston, **niri**, kmscube, waypipe, zsh, ssh, wasm, containers, …).

## Local checkout layout

```
~/Wawona/
├── Wawona/           # integration (compositor, apps, flake inputs)
├── wwn-mcp/          # this retrieval server (stdio)
├── wwn-toolchain/
├── iLand/
├── wwn-kmscube/
├── wwn-weston/
├── wwn-niri/
├── wwn-waypipe/
├── Wawona-Swinging-Bridge/
├── wwn-vms/
├── wwn-containers/
├── wwn-ssh/
├── wwn-zsh/
├── wwn-coreutils/
├── wwn-foot/
├── wwn-fastfetch/
├── wwn-phoon-rs/
├── wwn-wasm/         # Wawona Runtime (WASI); optional package path
├── wasm-packages/    # GHA store WASI P1 builds for /wasm/v1
├── wasinix/          # Nix → WASIX / WebC (nixpkgs + wasixcc)
├── wawona.io/
└── repo.wawona.io/   # human /search/ catalogs + wasm/v1 + Sileo/Termux APT
```

`wwn-apt` is **retired** (tombstone only if the GitHub repo remains).

## Documentation firewall (App Store vs jailbreak)

| Surface | Rule |
|---------|------|
| **Wawona / wwn-wasm** | App Store Runtime + Wasm packages. Store `wpm` may use `repo.wawona.io/wasm/v1` only. **Never** APT, `/Packages`, `/jailbreak/`, or `/termux/`. |
| **`repo.wawona.io`** | Two catalogs, never one list. Wasm: App Store / Play. Debs: Sileo on jailbroken iOS (rootless/rootful) and Termux on sideloaded Android (**not** jailbreak, **not** Play). Machine APIs: `/wasm/v1` vs root APT. `/jailbreak/` and `/termux/` are bookmarks, not extra APT trees. |
| **Wawona App Store docs** | Native ports + Wasm documents/packages; no StoreKit ODR `apt`. |

## Where to edit what

| Change | Repo |
|--------|------|
| zsh exec patch, RootFS | `wwn-zsh` |
| Weston recipe (guest only) | `repo.wawona.io` `catalog/deb/gui/weston` |
| Niri recipe (guest only) | `repo.wawona.io` `catalog/deb/gui/niri` |
| iland / ANGLE / ICDs | `iLand` |
| kmscube | `wwn-kmscube` |
| waypipe-rs | `wwn-waypipe` |
| Wawona Swinging Bridge | `Wawona-Swinging-Bridge` |
| SSH / libssh2 | `wwn-ssh` |
| VMs / containers | `Relay` (`wwn-relay`). Not UTM. Not QEMU. |
| WASI Runtime (Pulley / Cranelift) | `Relay` (`wwn-relay`) |
| Store WASI P1 package builds (GHA) | `wasm-packages` |
| Nixpkgs → WASIX / WebC | `wasinix` |
| Wasm / Sileo / Termux catalog host | `repo.wawona.io` |
| Xcode + Gradle projects, Rust backend, Machines | `Wawona` |
| Public website | `wawona.io` |
| Agent RAG / corpus | `wwn-mcp` |

Canonical DAG: [`wwn-repo-dag.md`](wwn-repo-dag.md).
Contribute checklist: [`contribute.md`](contribute.md).
