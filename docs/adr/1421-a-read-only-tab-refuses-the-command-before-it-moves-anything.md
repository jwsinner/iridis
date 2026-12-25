# 1421 — A read-only tab refuses a Vim command before it moves marks, jumps or the caret; insert and Replace mode are not entered there

**Status:** accepted
**Date:** 2026-12-25 · **Decided by:** implementing agent for hardening batch AO, under spec §13.0 · **Tickets:** hardening AO (review of batch AL, finding 1) · **Related:** ADRs 1394 (amended), 0672

## Context
A read-only tab (a library's source, a file opened read-only) refuses edits: the editor
drops them and says "This file is read-only". Since ADR 1394 the engine moves marks and
jumps when it emits its own edit, not when the editor reports it, so a refused edit still
moved them. On main
(`vim::tests::hao::marks_jumps_and_gv_stay_when_a_read_only_tab_refuses_the_edit`, the
reviewer's two cases and seven more, native and engine typing, LF and CRLF: 32 of 36 runs
wrong, none with Vim's message): on `a\nb\nc\nd`, `jjma` then `ggdd'a` went to `b`, as if
the first line had gone; `ggOxx<Esc>'a` went to `d`. `''` and `gv` moved the same way, and
`i`, `R`, `cw` entered insert mode on a text that cannot change, with the caret left where
the refused edit would have put it.

## Research
- `:help 'modifiable'` and `:help E21`: with `nomodifiable` Vim refuses every change with
  "E21: Cannot make changes, 'modifiable' is off", and the command does nothing else.
  (`'readonly'` only warns, W10, and lets the change happen; Iridis's read-only tabs refuse,
  so `nomodifiable` is the model.)
- Vim 9.1 (tmux, `vim -u NONE -N`, `:set nomodifiable`, one key at a time) for every case of
  the test: marks, `''` and `gv` stay; `i`, `a`, `R`, `c` stay in normal mode with the caret
  where it was; a visual operator ends visual mode with the caret at the selection's start.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Move marks back when the editor reports nothing | a check per refused edit | the engine must tell a refused edit from a no-op one, after the fact | the marks move and come back | `''` and `gv` keep the moved values |
| **B. The engine knows the tab is read-only (`Ctx::read_only`): `edit` and the insert entry refuse before anything moves, with Vim's `E21` message once per key; after the key the mode and caret are put back (`after_refusal`)** | a flag test per edit | one place, the same in the simulator | one message, the caret stays | — |
| C. Leave Vim on in read-only tabs as it is, list a difference | — | — | marks and jumps wrong; an `(INSERT)` badge on a file that cannot change | — |

## Decision
**B.** The adapter passes the tab's read-only flag in `Ctx` (`vim_run`, the syncs). In the
engine `edit` refuses (`refuse`: the error `E21: Cannot make changes, the file is read-only`
once per key, the key's run fails as any failed command does) and `start_insert_with`
refuses insert and Replace mode. After the key or sync (`after_refusal`) the effects that
would move the caret or the selection are dropped, a mode the key entered is left for normal
mode (visual mode too), and the caret goes back to where it was (a visual operator's: the
selection's start), snapped to a character. Motions, searches, yanks and marks still work.

## Consequences
- **Tests:** the test above (15 cases × native and engine typing × LF and CRLF); the
  random-keys test now toggles the tab read-only (`ro`) and checks that no key but a `!`
  command changes a read-only text.
- **Known differences kept:** a refused `d`, `c` or `x` still writes the unnamed register
  (Vim's E21 comes before the yank); after a refused linewise visual operator the caret is at
  the selection's start column, where Vim's is at the line's first character.
