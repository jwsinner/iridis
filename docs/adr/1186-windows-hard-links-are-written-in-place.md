# 1186 — Windows: a file with more than one hard link is written in place, its count read from the handle

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch Q, under spec §13.0 · **Tickets:** hardening Q (finding 7) · **Related:** ADRs 1070, 1071

## Context
ADR 1071 says a file with more than one hard link is written in place, so every name keeps
seeing the same file. On Unix the writer checks `nlink`. Its Windows branch of
`carry_metadata` checked nothing and always renamed, so saving one name of an NTFS hard link
(made with `mklink /H`, by `git worktree` tooling, by package managers such as pnpm) split it
in two: the other names kept the old text.

## Research
- Rust's `MetadataExt::number_of_links` on Windows is unstable (`windows_by_handle`), and
  `fs::metadata` does not fill it.
- `GetFileInformationByHandle` returns `nNumberOfLinks` for an open handle. A handle opened
  with no access rights (`dwDesiredAccess = 0`) and full sharing reads it without disturbing
  another program holding the file.
- FAT and exFAT have no hard links and report 1.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Open the target with no access and full sharing, read `nNumberOfLinks`, write in place above 1** | One open and one call per save | `windows-sys` is already in the graph (ide-proc), one feature more | — | A file that cannot be opened is renamed as before |
| B. `ReplaceFileW` | Similar | Its own failure modes (ADR 1071) | — | Untestable here |
| C. Leave it (a known limitation) | — | — | — | Linked files split silently on every save |

## Decision
**A.** `ide_write::carry_metadata` on Windows returns `InPlace::HardLinks` when
`link_count(target) > 1`. The in-place path and its rescue (the full copy renamed over the name
if the in-place write fails) are the same code as on Unix. The code is behind
`#[cfg(windows)]` and checked with the xwin clippy build.

## Tests
`crates/ide-write/tests/faults.rs::hard_links_stay_one_file` now runs on Windows too: a write
through one name is seen through the other, and an in-place write that fails still leaves
the full text. On Windows, main's writer renamed, so `b` kept the old text. Nobody can run it
here: it is a founder check (`docs/demo/README-windows.md`, `cargo test -p ide-write --test
faults hard_links`).
