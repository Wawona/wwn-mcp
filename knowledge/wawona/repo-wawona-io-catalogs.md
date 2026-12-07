# repo.wawona.io catalogs

One host. **Sileo / jailbroken iOS only.** Not a wasm CDN. Not Termux.

| Catalog | Humans | Machines | Who |
|---------|--------|----------|-----|
| Sileo debs | `/search/` | APT at `https://repo.wawona.io/` (`Packages`) | Jailbroken iOS / iPadOS |

| Architecture | Scheme |
|--------------|--------|
| `iphoneos-arm64` | Rootless |
| `iphoneos-arm` | Rootful |
| `iphoneos-arm64e` | RootHide (optional) |

Publish set: Mode B Wawona (Sileo `.deb` / TrollStore `.tipa`), Wawona tweaks,
native Wayland clients for Wawona on jailbreak. Optional Wayland clients
(weston, niri, foot, toys) ship as debs without App Store patches. See
`optional-software.md` / `wawona-optional-software`.

`/jailbreak/` and `/deb/` bookmark into `/search/`. `/termux/` and `/wasm/` are
retired redirects. Do not advertise `/wasm/v1` on this host. Store binaries
must never fetch `/Packages` or `.deb`.

Repo: `github.com/Wawona/repo.wawona.io`. Site docs: wawona.io `/docs/packages/`.

Cursor agents: read `repo.wawona.io/.cursor/skills/repo-wawona-io-priors/SKILL.md`
first. Write new catalog learnings into those skills. `where_to_edit` must
match `repo.wawona.io` before `wawona.io`.

## Ports

Ports use the upstream software version, name, and `homepage` (nixpkgs-style).
Never invent `0.1.0` for "just ported". Require `homepage` + `source`. See
[`wawona-ports.md`](./wawona-ports.md) and rule `repo-wawona-io-ports`.
