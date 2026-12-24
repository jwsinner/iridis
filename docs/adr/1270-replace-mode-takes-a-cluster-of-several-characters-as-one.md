# 1270 — Replace mode takes a cluster of several characters as one character

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch Z, under spec §13.0 · **Tickets:** hardening Z (review of batch U, finding 1) · **Related:** ADRs 1190, 1191, 1227

## Context
ADR 1227 sends an input method's committed text to the engine as keys in Replace mode. The
engine makes one key per `char` (`Vim::feed_text`), and Replace mode replaced one cluster
and pushed one entry to put back on Backspace for each. In the buffer those chars join into
one cluster (👍🏽, a ZWJ family 👨‍👩‍👧, a flag 🇩🇪, `e` + U+0301), and Backspace takes a whole
cluster (ADR 1191) but popped one entry. The entries left over put the wrong text back
later. On main (`vim::tests::hz::replace_mode_takes_a_cluster_of_several_characters_as_one`,
48 failed cases):

- `abcdef`, `R`, commit 👨‍👩‍👧, `<BS>` gave `ef` (Vim: `abcdef`);
- `ab` on `b`, `R`, commit 👍🏽, `<BS><BS>` gave `b` (Vim: `ab`);
- a combining mark typed after a character (`Rx` then U+0301, not an input method) replaced
  the next character too.

The property test `replace_mode_then_as_many_backspaces_gives_the_text_back` (R, clusters,
as many Backspaces, over hard texts) failed in every one of its multi-character cases.

## Research
- `:help Replace-mode`: each typed character replaces one character; Backspace puts back the
  replaced one. Vim counts a base character with its composing characters as one character
  (`:help mbyte-combining`): a composing character typed in Replace mode joins the character
  before it rather than replacing the next one.
- UAX #29 decides what joins: Extend and ZWJ after a character (GB9), the second regional
  indicator of a pair (GB12/13), an emoji after ZWJ (GB11).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A character that joins the cluster before the caret replaces nothing and pushes no entry; the cluster's entry covers it (the same count for `type_text`)** | a few byte reads per key; ASCII after ASCII never checks further | typed combining marks and dead keys behave as committed ones; one rule for every way text arrives | — | the caret may sit inside a cluster between two keys of one commit (a flag's first half pairs with the indicator after it) |
| B. Feed a commit one cluster at a time (a key holding a string) | none | committed text only; a typed combining mark still splits | — | a new kind of key through mappings, macros and `.` |
| C. Replace mode deletes as many clusters as the buffer's cluster count changed | a diff per key | — | — | wrong when the joined text changes boundaries after the caret |

## Decision
**A**, in `vim/insert.rs`: `new_clusters(t, at, text)` is the clusters `text` adds put in at
`at` (its own, less one when its first character joins the cluster before `at` on the line).
The Replace key path replaces only when it is more than zero; `type_text` pushes that many
"nothing replaced" entries. Between two keys of one run, `adopt` keeps an insert's or Replace
mode's own caret even inside a cluster (`🇩` of `🇩🇪` pairs with the `🇫` after it until `🇪`
comes); `sync`, when the keys have run, still snaps it (ADR 1190).

## Consequences
- **Tests:** `vim::tests::hz::replace_mode_takes_a_cluster_of_several_characters_as_one`
  (13 cases × native and engine typing × LF and CRLF) and
  `replace_mode_then_as_many_backspaces_gives_the_text_back` (6 texts × every start on the
  first line × 8 inputs); the fuzz test (ADR 1194) commits clusters, in Replace mode too.
- A combining mark typed at the very place `R` began joins the character before it, which
  `R` did not replace; Backspace there only moves, as before `R`'s start.
