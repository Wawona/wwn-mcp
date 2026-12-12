# Engineering skills catalog (SKILLS-002)

Canonical source: `wwn-mcp/engineering-skills/` in the wwn-mcp repository.

## Install

```sh
sh wwn-mcp/engineering-skills/install.sh
```

Set `WAWONA_WORKSPACE` when the multi-repo workspace root is not the parent of
`wwn-mcp`.

## Director flow

1. Load `engineering-director` and read `.cursor/skills/eng/PROCEDURE.md`.
2. Tag the failing capability (`egl`, `xkb`, `present`, `deps`, …).
3. Load only skills whose tags match; follow each skill's Verify section.
4. For portability patches, write a shared-infrastructure decision record and
   run `eng/validate-sifr-record.sh` on it before consumer-only changes.
5. For **Ports** patches, also write a port-patch record per
   `templates/port-patch-shared-egl-darwin.example.json` and run
   `validate-port-patch-record.sh`.
6. After clone, run `install.sh` so child repos get relative skill and
   `shared-infrastructure-first.mdc` rule symlinks.

## AA.04b.1a

Default keyboard fallback after failed database keymap install is tracked in
`engineering-skills/defects.json` (`xkb-seat-default-include`). Verify with
`xkb-correctness` and the native Wayland keymap probe. Do not treat keymap file
parse success as seat consumption.

## Not PASS by itself

`eng/check.sh` and `verify.sh` do not replace semantic review, hostile review,
or runtime proof on production artifacts.