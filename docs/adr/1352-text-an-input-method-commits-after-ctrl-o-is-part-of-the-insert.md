# 1352 — The insert starts again when the run that ran `<C-o>`'s command ends, so an input method's text after it is typed into it; the simulator syncs where the app does

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AH, under spec §13.0 · **Tickets:** hardening AH (review of batch AE, finding 3) · **Related:** ADRs 1133, 1220, 1322

## Context
ADR 1322 starts the insert again after `<C-o>`'s command "at the next key or caret sync".
`Vim::step` returned when the queue was empty before adopting, so the run's last, empty step
did not start it; the app syncs the engine at a run's end only when the caret is inside a
cluster (`vim_settle`) and its caret observer leaves insert mode alone. In insert mode an
input method's commit goes to the editor, not the engine (ADR 1133): text committed right
after the command was then in the text the insert took as its start. On main
(`vim::tests::hah::text_an_input_method_commits_right_after_ctrl_o_is_part_of_the_insert`, 20
of 24 runs): `ia<C-o>l`, commit `é`, `<Esc>`, `j0.` put in `a` (Vim: `é`); with `x<Esc>` after,
`.` put in `x`, `".` held `x`, and one `u` left the `é` (Vim takes back `éx`). The simulator
synced at every run's end, in every mode, and did the restart there but took the starting
text only at the next key: it showed `.` putting in nothing instead.

## Research
- `:help ins-special-special`: after `CTRL-O` the insert starts again; what is typed then is
  the change `.` repeats and one undo step. An input method's commit is typed text.
- Vim 9.1 (tmux): `ia<C-o>lé<Esc>j0.` puts `é` in; `ia<C-o>léx<Esc>` then `u` gives `axyz`.
- `vim_keys::vim_run` steps until `Vim::step` returns `None`; `vim_settle` syncs only off a
  grapheme boundary; `vim_caret_moved` returns in insert, Replace and command-line modes.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. When the queue is empty and a restart is pending, `step` adopts (starting the insert and taking the starting text) and returns that step's effects; the next call returns `None`** | one extra step per `<C-o>` | the restart happens in the same run on every path | — | — |
| B. Have the adapter sync after every run in insert mode | a sync per keystroke run | two places that must agree | — | the fast path's cost grows |
| C. Route an input method's text to the engine while a restart is pending | — | a third text route | — | composition drawing differs |

## Decision
**A.** `Vim::adopt` also takes the starting text when it starts the insert again (it runs with
the command's effects landed: the next key's step, a sync, or the run's last step). The
simulator now syncs at a run's end as the app does (off a grapheme boundary, or outside
insert, Replace and command-line modes); `Sim::sync_always` keeps the old way, and the test
checks both agree.

## Consequences
- **Tests:** the test above (6 cases, also with `sync_always`); the random-keys test's
  `ia<C-o>l⌨é`, `R<C-o>h⌨🇩`, `iq<C-o>u⌨e\u{301}` (keys, then a commit). The driver cannot
  commit text through an input method (its `type` is a keystroke), so no journey step:
  founder checks on macOS and Windows.
