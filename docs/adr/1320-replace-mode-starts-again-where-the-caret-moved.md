# 1320 — Replace mode starts again where the caret moved: Backspace before that only moves

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AE, under spec §13.0 · **Tickets:** hardening AE (review of batch AB, findings 1 and 2) · **Related:** ADRs 1136, 1191, 1227, 1270, 1293

## Context
Replace mode keeps two stacks for Backspace: `replaced`, one entry per cluster typed (what
it replaced, or nothing when it was appended), and `joined` (ADR 1293), the clusters from
before the session that a typed accent or regional indicator joined. Backspace pops the top
entry and writes it over the cluster before the caret, wherever the caret is. Nothing
cleared the stacks when the caret moved inside the session (an arrow key, `<Home>`, `<End>`,
`<C-o>`'s command, a click, a jump), so Backspace wrote the saved text over the user's own
characters. `<C-o>` also came back to insert mode, not Replace mode.

On main (`vim::tests::hae::backspace_in_replace_mode_after_the_caret_moved_only_moves`,
76 of 88 runs: 22 cases × native and engine typing × LF and CRLF):

- `¦abcd`, `RX<Right><BS>` gave `X¦acd` (Vim: `X¦bcd`); `RXY<Left><BS>` gave `¦bYcd`;
- `e¦abc`, `R`, U+0301 (typed or committed), `<Right><BS>` gave `éebc`: the `a` became `e`;
- `a🇩¦bc`, `R`, 🇩, `<Right><BS>` gave `a🇩🇩🇩c`: the `b` was lost;
- `e¦abc\nxyz`, `R`, U+0301, a click before `z`, `<BS>` gave `xez` on the other line;
- `RX<C-o>l<BS>` came back in insert mode and deleted `b`.

The random-keys test with caret moves in Replace sessions and the oracle below failed 32 of
384 runs on main (`R`, `d0`, `<Right>`, `<BS>`: the `<BS>` changed the text).

## Research
- `:help Replace-mode`: Backspace "deletes the changes": the replaced characters are restored;
  before where the insert began the cursor only moves.
- `:help ins-special-special`: the arrow keys, `<Home>`, `<End>`, `<LeftMouse>` and
  `CTRL-O` stop the insert and start it again where the cursor is. Vim 9.1 (run as a binary,
  `vim -u NONE`): `¦abcd`, `RX<Right><BS><Esc>` gives `Xbcd`; `RXY<C-o>hZ<BS><BS>` gives
  `XYcd` (the second Backspace only moves); `RX<C-o>lY` gives `XbYd` (Replace mode again).
- In Replace mode the engine types every key (ADR 1227) and moves the caret itself on arrows
  and `<C-o>`; a click or a jump is a caret the engine did not put there (`Vim::expects`).
  The editor's line-ending check moves the caret by one when it adds or removes a `\r` before
  it (ADR 1112), without the engine.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Clear both stacks wherever Replace mode starts again: arrow keys, `<C-o>`'s return, a caret the engine did not put there (adopted at the next key), an IDE edit before the caret; follow the line-ending check's move** | a `Vec::clear` per move | one rule, Vim's: Backspace takes back only what was typed since the last move | — | an IDE edit before the caret (a format on save) ends what Backspace can take back, as a move does |
| B. Keep each entry's offset, follow it through edits, restore only with the caret there | an offset update per entry per edit | Backspace after moving back to the spot restores again (Vim does not) | — | offsets to keep right through every edit kind; a stale one writes over text |
| C. Clear only on arrow keys | — | a click, a jump and `<C-o>` still lose text | — | — |

## Decision
**A.** `Vim::new_insert_point` (arrow keys and `<C-o>`'s return) clears `replaced` and
`joined`; `Vim::adopt_caret` clears them in Replace mode when the caret is not the
engine's; `observed_edit` clears them for an IDE edit before the caret; and
`observed_line_ending` moves the engine's caret with a `\r` added or taken out before it,
so `R<CR><BS>` in a CRLF file still takes the line break back. A character that joins the
cluster before the caret records it for Backspace when no entry covers that cluster (the
stack is empty, as after a move), not only before where `R` began. `<C-o>` comes back to
Replace mode when it left it (`InsertSession::replace`).

## Consequences
- **Tests:**
  - `vim::tests::hae::backspace_in_replace_mode_after_the_caret_moved_only_moves` (22 cases:
    the reviewer's, `<Left>`, `<Up>`, `<Down>`, `<Home>`, `<End>`, `<C-o>l`, `<C-o>h`, clicks
    on the same and the next line, typing after the move, and Backspace without a move
    still restoring);
  - the random-keys test (ADR 1194) moves the caret inside Replace sessions (`◀`: arrows,
    `<C-o>l`, `<C-o>u`, a click) and checks that a Backspace right after the move leaves the
    text as it was;
  - journey `vim-mode`, step "Backspace after a move in Replace mode only moves" (`RXY`,
    Right, Backspace, then a click on another line and Backspace: the text stays).
- The simulator has a click (`Sim::click`): the caret goes there and the engine adopts it at
  the next key in insert and Replace mode, as `vim_caret_moved` leaves those modes alone.
- The status bar shows `(INSERT)` during `<C-o>`'s command from Replace mode too.
- Not changed: in insert mode a click is not yet a new insert point for `.` and undo (Vim's
  `i_<LeftMouse>`); typed text is never lost there, as Backspace deletes what is before the
  caret in insert mode.
