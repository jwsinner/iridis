# 1120 — Diffs in checkout form, and staged hunks hashed the way `git add` would store them

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch L, under spec §13.0 · **Tickets:** hardening L (JB-24) · **Related:** ADRs 0223, 0814

## Context
JetBrains users report that staging one hunk under `core.autocrlf` rewrites every line of
the file in the index (IJPL-105146, IJPL-208047, IJPL-101106). A test of 18 combinations
(`core.autocrlf` false, true or input × no attribute, `text=auto`, `text`, `eol=lf` or
`eol=crlf`), with LF and CRLF files, plus two files committed with CRLF before
`text=auto` was set, found two faults on main:
- **The diff.** When the file's endings on disk differ from the form git checks it out in
  (an LF file under `eol=crlf`, a CRLF file under `autocrlf=input`), every line differed
  from the index blob after the worktree side was read raw. Result: "1 hunk" for the whole
  file in 8 of the 18 cells.
- **The blob.** `git hash-object --path` converts without looking at the index. git's
  "safer autocrlf" rule (`convert.c`, `has_crlf_in_index`) leaves a blob that already has a
  CR alone under `text=auto` or `core.autocrlf`, so `git add` stores the file as it is, but
  `hash-object --path` normalises it. Staging one hunk of such a file staged
  "30 lines changed".

## Decision
1. **The worktree and buffer sides are put in checkout form** before diffing: git's
   `convert_to_git` with the index, then `convert_to_worktree`, through gix's filter
   pipeline (`Repo::checkout_form`). Nothing changes when git would not convert. Filter
   drivers stay off unless the project is trusted (ADR 0223).
2. **The staged blob is hashed as `git add` would store it.** When the index blob has a CR
   and `git check-attr` shows no `filter`, and either `text=auto` or no `text` or `eol`
   attribute with `core.autocrlf` true or input, the text is hashed with `--no-filters`.
   Otherwise it is hashed with `--path`, as before. The check costs one read of the index
   blob and one `check-attr`, and only for files whose index blob has a CR.
3. **Discard writes back in the file's own endings** (`write::same_endings_as`). A file
   that mixes LF and CRLF under conversion is refused with a message instead of guessed.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Checkout form + `--no-filters` where git keeps the index's CRs** | One extra conversion per diff (in memory); one `check-attr` only for files with CRs in the index | One hunk stages one line in every cell | Diff counts match `git diff` | Mirrors a git rule; a future git change to it needs a test update (the 20-cell test catches it) |
| B. `git add -p` with a generated patch | A process and a patch per stage | Same result | — | `apply --cached` has its own whitespace and eol rules; more cases to prove |
| C. Always `--no-filters` | — | Wrong for the normal LF-in-index case under `autocrlf=true`: CRLF would be staged | — | Corrupts repositories |
| D. Leave it (main) | — | 10 of 20 cells wrong | — | — |

## Tests
`crates/ide-git/tests/writes.rs::one_hunk_stages_one_line_under_every_eol_setting`: 20
cells, one hunk staged (numstat `1 1`), then the other hunk discarded, the file left in its
own endings. Failed on main in 10 cells (8 "1 hunk in the diff", 2 "30 30").

## Not done
The editor's gutter markers compare the buffer with the base without the checkout form, so
under an eol mismatch every line is marked until the file is saved in checkout form. That
lives next to the text model (batch K1's area) and is left for it.

Done in batch K2: ADR 1138 makes the markers treat `\r\n` and `\n` alike exactly where git's
pipeline converts the path's endings.
