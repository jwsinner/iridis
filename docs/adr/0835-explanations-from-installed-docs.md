# 0835 — Check explanations are read at runtime from the installed packages' own docs

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-22, under spec §13.0 · **Tickets:** C-22 · **Related:** ADRs 0234, 0696

## Context
Each issue should carry "an explanation from the check's own docs". Credo writes each check's
explanation into the check module's `@moduledoc`, under `## Explanation`, between a
priority line and the parameter sections. Dialyxir documents each warning in a
`Dialyxir.Warnings.*` module. Explanations must not be vendored, and must match the
installed version.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Vendor the texts in the IDE | no process | stale against the installed version; licence attribution to carry | — | forbidden by the ticket |
| B. `mix credo explain` per issue | a VM per question | exact | — | slow on hover |
| C. `Code.fetch_docs` over the package's `ebin` through `ide_hex::docs::fetch_installed_docs` (already sanitized Markdown), once per folder when the tool's first issue arrives | one VM boot for all checks (≈ 0.27 s, ≈ 180 KB for Credo 1.7.19); off the UI thread | the installed version's text, offline | rendered as Markdown in the popover and the details pane | — |

## Decision
C.

- **Credo:** the blocks under the `Explanation` heading, up to the next heading of the same
  level. A moduledoc without that heading is shown whole.
- **Dialyxir:** the warning module's moduledoc. Fifteen warning names do not CamelCase to
  their module name (`call_without_opaque` → `CallWithoutOpaque`…); a table maps them
  (`dialyzer::doc_module`).
- **Links:** each check gets its HexDocs page, versioned from the `.app` file's `vsn`
  (`https://credo.hexdocs.pm/1.7.19/Credo.Check.Warning.IoInspect.html`). The IDE opens
  them in the browser on request; nothing is fetched.
- **Timing:** docs are read after the first result with issues, not when the folder opens.
  Until they arrive, the details pane says it is reading them. The popover is rebuilt
  once they land.
