# 1130 — A macro run is one undo step, collapsed as it goes under the editor's undo cap; a failing command drops the rest of a macro, `.` or mapping

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch K2, under spec §13.0 · **Tickets:** hardening K2; VIM-01, VIM-02 (im2) · **Related:** ADRs 0670, 0672, 0684, 0711

## Context
Each `Effect::Edit` the Vim engine emits is one editor undo step (ADR 0672). A macro run
(`@a`, `5@a`, a recursive macro) made one step per change, so `u` after `4@a` undid only the
last line's change. The editor keeps 1,000 undo steps (gpui-base `MAX_UNDO_TRANSACTIONS`), so
after a long run the text before it could not be reached at all.

A failing command did not stop a run either. `5@a` with `j` on the last line typed the rest
four more times; `100@q` over five lines ran 100 times; the recursive-macro idiom
(`qaqqa…@aq@a`) ran until the 200,000-step guard of the adapter.

`:help undo-blocks` says one undo undoes one typed command, and `@a` is one command.
`:help map-error` says that when a command fails (an error or a beep), the rest of the
mapping is not executed; Vim stops an executed register and a repeat the same way.

## Decision
1. **A run is a group.** `@a` outside a change starts a group holding the text before the
   run. Every edit of the run, the engine's and the editor's (native typing), counts. When
   the queue holds no more replayed keys, the group emits `Collapse { before, cap }`: the
   adapter undoes back to `before` and redoes the whole run as one replace (the mechanism
   inserts already use). A run inside a run (`@a` in a macro, recursion) joins the outer
   group. A run from insert mode's `<C-o>` stays part of the insert's change.
2. **Long runs collapse every 400 steps** (`MACRO_CHUNK`) and start again from one step. The
   editor's 1,000 steps never fill, so the text before the run stays one `u` away; a
   2,800-change run is still one `u`.
3. **A failing command ends the run.** The engine sets `failed` on an error (E486 search not
   found and the like), on a motion with no target (`f` that finds nothing, `j` on the last
   line), on a text object that is not there, and on `h l j k w b e ge` that did not move
   without an operator (where Vim beeps). After the step, every queued replayed or mapped
   key and every held key is dropped, with the run's planned inserts (ADR 1131) and any `.`
   in progress. Typed keys after them stay.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Group with collapse, chunked under the cap; failure flushes replayed keys** | One extra undo/redo pass per 400 changes, on the UI thread, only during a run | `u` behaves as in Vim; runaway macros end | — | A collapse that cannot match `before` (a concurrent reload) is skipped; the steps stay separate |
| B. An editor transaction API spanning the run | Best | The same | — | gpui-base has no nested transaction API; we do not fork it (ADR 0433) |
| C. Raise the undo cap | Memory grows with every file | Still one step per change | — | Not a fix for VIM-01 |
| D. Leave it (main) | — | `u` after `@a` undoes one line; `100@q` runs 100 times | — | — |

## Tests
`crates/ide-ui/src/vim/tests/k2.rs`, against the simulator, which now keeps the editor's
1,000-step cap and the adapter's 200,000-step guard:
- `a_macro_run_is_one_undo_step`: failed on main, one `u` gave `"a;\nb;\nc;\nd;\ne"`.
- `a_long_macro_run_undoes_past_the_editor_undo_cap`: failed on main, `u` did not bring back
  the text before `1400@a`.
- `a_macro_stops_at_the_first_failure`: 5 of 6 cases failed on main. For example, `qaA!<Esc>jq5@a`
  gave `c!!!!`, and the recursive macro ran to the step guard.
- `a_failure_ends_a_repeat_cleanly`: passed on main (Covered); it keeps `.` usable after a
  failure.
