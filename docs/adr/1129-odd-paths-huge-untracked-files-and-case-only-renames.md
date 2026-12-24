# 1129 — Odd paths end to end, huge untracked files not read for a diff, case-only renames by inode

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch L, under spec §13.0 · **Tickets:** hardening L (IEX-06, ELS-03, VSC-18, VSC-23, ZED-30) · **Related:** ADRs 0223, 0814

## Context
- **Paths.** Other IDEs broke on project paths with spaces, non-ASCII, quotes or `$`
  (elixir-ls #1058, vscode-elixir-ls #429, vscode #81158). Iridis spawns with argument
  vectors and never a shell line, but no test ran real Mix, ExUnit, the formatter, Credo or
  git at such a path.
- **Huge untracked files.** Zed used gigabytes on a large binary in the uncommitted changes
  (zed #40908). On main, opening the diff of an untracked file read it whole before the
  binary check: a 512 MB file raised peak memory by 1.5 GB.
- **Case-only renames.** `ide_fs::ops::move_to` recognises a case-only rename on a
  case-insensitive file system by comparing canonical paths with an ASCII-only
  case-insensitive fallback. `école.ex` → `École.ex` could be refused as "the target
  exists" where the canonical path keeps the given case.

## Decision
- The worktree side of a diff is not read when the file is larger than `MAX_BASE_BYTES`
  (32 MB, the same cap as a base): it is "binary", as a base of that size already is.
- On Unix, `same_file` compares device and inode. Elsewhere, Windows's canonical path is
  in the on-disk case, so the canonical comparison stays.
- Odd paths get gated and crate tests (below). No change was needed.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Size cap before reading; inode identity** | A `stat` instead of reading the file | No memory spike; Unicode case-only renames | — | A text file over 32 MB shows as binary in a diff (as its base already did) |
| B. Read the first 8 KB for the NUL check, then all | Still reads big text files whole | — | — | Memory spike for large logs |
| C. Unicode case folding of names | Free | Same as inode for most names | — | Normalisation (NFD on APFS) makes it wrong again |

## Tests
- `crates/ide-mix/tests/odd_paths.rs::compile_test_format_and_credo_in_a_path_with_spaces_unicode_quotes_and_dollar`
  (gated; `my proj é '$x' "q"`): deps.get, compile, test, formatter runner, Credo (project
  and one file, issue at the real path).
- `crates/ide-git/tests/writes.rs::odd_names_and_a_project_below_the_root_work_end_to_end`
  (folder ending in a space, `naïve café.ex`, `core.quotepath=true`, opened at
  `apps/web`).
- `crates/ide-git/tests/writes.rs::a_huge_untracked_file_is_not_read_for_its_diff` (failed
  on main: "peak rose by 1573876 kB").
- `crates/ide-fs/src/ops.rs::tests::case_only_renames_go_there_and_back` (the Mac is the
  real check: founder's steps).
