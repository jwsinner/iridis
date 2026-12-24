# 1078 — Files over 64 MiB ask before opening

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch H, under spec §13.0 · **Tickets:** hardening H (VSC-04) · **Related:** ADRs 0121, 0711

## Context
Opening a file reads it whole, decodes it and builds a rope: about three times its size in
memory for a moment, plus the index's and Expert's copies for Elixir files. A BEAM crash dump
(`erl_crash.dump`) of a busy node, or a log, is often hundreds of MiB. Clicking one in the
tree froze the editor area for seconds and could exhaust memory. Nothing said it would.

## Research
- **VS Code** opens up to a memory-based limit. Past about 50 MB it turns off tokenisation,
  folding and word wrap ("large file optimisations") and asks before opening very large
  files, with "Open Anyway".
- **IntelliJ** won't edit files above `idea.max.content.load.filesize` (20 MB). Above
  `idea.max.intellisense.filesize` (2.5 MB) it turns code insight off, and huge files open in
  a read-only paged viewer.
- **Vim** opens anything, and `LargeFile` plugins turn features off above a size.

## Decision
- **Above 64 MiB** (`LARGE_FILE`, about 2.5 million lines of code), opening asks: "{name}
  is N MB." with "Iridis reads a file whole into memory to edit it; a file this large takes
  a while and a lot of memory." and the buttons Open Anyway and Cancel. The size check is a
  `stat` on the background thread that would read the file. Open Anyway opens it as before.
- **No streaming or paged viewer.** That is a feature, and ADR 0711's hardening window
  takes no features. It's listed as a known limitation.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Ask above 64 MiB, then open as before** | one `stat` per open, off the UI thread | small | one prompt, with the reason | — |
| B. Refuse above a limit | — | — | the user can't open a file they need | — |
| C. A read-only paged viewer for huge files | reads only what is shown | a new view; a feature | the best for crash dumps | outside the hardening window |
| D. Turn features off above a size (VS Code) | helps editing, not the read | many places to gate | — | the read and the memory remain |
| E. A lower limit, 20 MB as IntelliJ | — | — | asks for big generated files people do edit (fixtures, SQL dumps) | — |

## Tests
`crates/ide-ui/src/editor/mod.rs` `file_safety_tests`: the threshold, 64 MiB opens and one
byte more asks. The crash case `mid-save` opens a 16 MB file without asking.
