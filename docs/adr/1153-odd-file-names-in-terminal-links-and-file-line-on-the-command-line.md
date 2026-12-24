# 1153 — Terminal links take names with spaces, brackets and `#`; `iridis file:line[:col]` opens at the line

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch N, under spec §13.0 · **Tickets:** hardening N (ZED-32, ZED-29) · **Related:** ADRs 0410, 0413

## Context
ZED-32 collects file names that editors mishandle: spaces, `[id].ex`-style brackets,
parentheses, `#` and names given with a position. On main:
- the terminal's link scanner stopped at `(`, `[` and `#`, and never resolved a name that
  had a space in it;
- `iridis lib/a.ex:12` was refused with "not a file or folder".

## Decision
- `links.rs` accepts `( ) [ ] #` in a path. A linear `trim_open` cuts leading brackets that
  are not closed, so `(see lib/a.ex:3)` still links `lib/a.ex:3`. When a token does not
  resolve, `widened` tries up to 4 space-separated words to its left, against the cwd and
  the project root (`my notes/todo.ex:4`). The scan stays linear: there is no regex and no
  backtracking (ZED-29).
- The command line accepts `path:line[:column]` (`paths::split_position`) when `path`
  exists and the whole argument does not. The editor jumps there once the file is open. A
  file in another folder than the last session's starts a fresh session for that folder.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A wider byte class, a bounded widen to the left, a position suffix** | Linear; at most 4 extra `stat`s for a token that does not resolve | Names that work in the shell work here | — | A name with more than 4 spaces is not found |
| B. A regex for paths | Backtracking on hostile output (ZED-29) | — | — | Hangs on URL-like floods |
| C. Quote-aware parsing only | — | Unquoted compiler output has no quotes | — | — |

## Consequences
- **Tests:** `links::tests::odd_file_names_link_and_resolve` (it failed on main at its first
  case), `pathological_lines_scan_in_linear_time`;
  `paths::tests::command_line_names_and_positions_open`.
