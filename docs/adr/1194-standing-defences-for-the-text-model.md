# 1194 — Standing defences: every Vim case table on CRLF text, a fixed-seed fuzz over hard texts, a non-ASCII journey step

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch R, under spec §13.0 · **Tickets:** hardening R · **Related:** ADRs 1112, 1135, 1190–1193

## Context
The review's findings share two causes: tests ran on LF, ASCII text, and the journeys
typed only ASCII. The hotfix 68c4638 (a panic typing next to a multi-byte character in the
line-ending check) got past every journey for that reason.

## Decision
1. **`vim::tests::hr::every_case_table_gives_the_same_result_on_crlf_text`** reruns every
   Vim case table (16 tables, motions to text objects, native and simulated insert) on the
   same text with `\r\n` breaks, in a CRLF-mode simulator running the editor's line-ending
   check, and compares with the LF result converted. A case that cannot match on CRLF goes
   in `LF_ONLY` with a reason; it is empty.
2. **`random_keys_over_hard_texts_never_panic_or_split_a_cluster`**: 24 fixed seeds ×
   native and simulated insert × 8 texts (CRLF, lone CR, flags, ZWJ, combining marks, a
   an 80-mark cluster, CJK with tabs, empty) × 40 commands drawn from 108. Each run must
   not panic, must never leave the caret inside a character after a step, and must leave it
   on a grapheme boundary when the keys have run. A failure is minimised greedily and
   printed as its key list. It runs in under a second.
3. **The `crlf-line-endings` journey** types `é e\u{301} 👍🏽 漢字` with Vim off, moves left
   one character and presses Enter there; with Vim on, `o` then `# vim ñ🇫🇷中`, Esc (onto
   `中`), `i` Enter, and `k$x` (the whole flag). The saved file must hold both splits with
   CRLF. Run against d282c61, before the hotfix, the step crashes the app at its
   first non-ASCII character ("byte index is not on a char boundary" in
   `line_endings.rs`).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Rerun the tables, fuzz with fixed seeds, one journey step** | Tests only | Failures print a short key list | — | — |
| B. Property tests with random seeds | — | Not reproducible on another machine | — | Flaky CI |
| C. A separate CRLF copy of each table | — | Two tables to keep in step | — | They drift |

## Consequences
Once the findings were fixed, the fuzz found more slips, each fixed in this batch. For
example: linewise put and `:t` read the last *byte* of a multi-byte text as a character;
visual `p` of a text ending in a `\r\n` left the caret between `\r` and `\n`; a delete that
joined two regional indicators left the caret inside the new flag; block columns counted
code points.
