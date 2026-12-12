# Wawona engineering skills (canonical)

Version-controlled catalog of 84 workspace engineering skills. Generated `SKILL.md`
wrappers add domain verify criteria and optional procedure steps from
`procedures.tsv`. The shared procedure lives in `PROCEDURE.md` once.

## Install

From any workspace that contains `wwn-mcp` as a sibling of `Ports`, `exact`,
`Wawona`, and `iLand`:

```sh
export WAWONA_WORKSPACE=/path/to/workspace   # optional
sh wwn-mcp/engineering-skills/install.sh
```

Options: `--workspace DIR`, `--dry-run`, `--rollback` (prints manifest guidance).

Install writes:

- `$WORKSPACE/.cursor/skills/eng/` (canonical copy + manifest)
- `$WORKSPACE/.cursor/skills/<skill>/SKILL.md` (rendered)
- Symlinks in each repo under `.cursor/skills/`

User-installed skills outside the catalog are not removed.

## Verify

```sh
sh wwn-mcp/engineering-skills/verify.sh
```

`check.sh` validates catalog shape, related names, tag selection, and
discovery under `Ports`, `exact`, `Wawona`, and `iLand`.

`validate-sifr-record.sh` validates shared-infrastructure decision records
(schema shape and minimum justification; not architectural proof).

`validate-port-patch-record.sh` is required before new **Ports** portability
patches (see `templates/port-patch-shared-egl-darwin.example.json`).

`discover-rules.sh` confirms workspace rules are symlinked into child repos.
Opening only a child git root does not inherit parent `.cursor/rules` until
`install.sh` runs.

Symlinks are **relative** (`../../../.cursor/...`), not tracked in app repos.
Canonical content lives in `wwn-mcp/engineering-skills/`; run install after clone.

## External provenance

See `PROVENANCE.md` and the `equiv` column in `catalog.tsv`.

## Defects and AA.04b.1a

Open defect `xkb-seat-default-include` is tracked in `defects.json` under ticket
AA.04b.1a. Regression verification uses `xkb-correctness` and the native Wayland
keymap probe, not seat edits in the skills workstream.