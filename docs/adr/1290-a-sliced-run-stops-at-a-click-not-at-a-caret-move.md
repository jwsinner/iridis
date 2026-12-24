# 1290 — A sliced run stops at a click anywhere in the window, not at a caret move

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AB, under spec §13.0 · **Tickets:** hardening AB (review of batch Z, finding 1) · **Related:** ADRs 1228, 1273 (amended)

## Context
ADR 1273 stops a sliced run (a long macro) when the user clicks, so the rest of it does not
edit where the user clicked. It caught a click in the editor with the editor area's capture
listener, and anything else (a jump from a panel) by the caret: at each pause the adapter
kept the caret the run left (`paused_caret`), moved it with every edit it did not make, and a
caret notification with the caret anywhere else stopped the run.

The run's own IDE actions move the caret too, and they come late. `Effect::Action` goes
through `window.dispatch_action`, which GPUI defers to the end of the update
(`Window::dispatch_action` wraps the dispatch in `cx.defer`). At a pause `paused_caret` was
kept first, then the slice's deferred actions ran and moved the caret, and the observer took
that for a click: "Macro interrupted". A macro with a key mapped to an IDE action that moves
the caret (keymap.txt's `nmap Q input::MoveDown`; `]d`, `]h`; `<C-o>` falling back to
Navigate Back) stopped after its first slice. Before batch Z such runs finished.

On main, journey `vim-mode`, `300@c` of `Q6GA!<Esc>` (`Q` is the editor's Move Down, `6G`
goes back to line 6) stopped after 12 of 300 runs (9 of 10 paired runs; 25 in the other),
the text still after 5.4 to 5.8 s.

The same check stopped a run when an IDE edit between slices placed the caret other than
where a mark would go (a format on save from `:w` in the macro puts the caret by its own
mapping; a whole-text edit is narrowed before Vim sees it, ADR 1229), though ADR 1273 says
the run goes on against the new text.

## Research
- GPUI: `Window::dispatch_action` defers (`cx.defer`); `FocusHandle::dispatch_action` (the
  adapter's Undo and Redo) runs at once. A deferred action can defer again (open a file,
  scroll to the caret) or answer later (go to definition waits for the language server), so
  no point in the update is "after the run's actions".
- GPUI calls every listener registered with `Window::on_mouse_event` for every mouse event in
  the window, the capture phase first; elements test their own hitbox. One listener sees a
  click in any panel before the panel's handler runs.
- While a run is sliced, every key the focused editor gets is queued after the run
  (`Vim::wants` takes all keys while keys are queued; ADR 1273 routes committed text the
  same way). So the keyboard cannot move the focus to a panel meanwhile: a jump from a panel
  comes of a click there.
- Vim reads a mouse click during a macro as a key typed after it; the window here is live
  during the run (ADR 1273, research).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Stop the run at a mouse-down only: in the editor (as before) and anywhere else in the window (one window listener while Vim is on); no caret comparison** | a flag test per mouse-down; nothing per caret notification | one rule: a click stops it; a macro's own actions and IDE edits never do | a click in a panel (Problems, the file tree, a tab) stops the run before the panel jumps | a jump that comes of no click (a language server's answer arriving, the debugger stopping in this file) lands between slices and the run goes on from there, as before batch Z |
| B. Keep the comparison, keep `paused_caret` in a deferred call after the slice's actions | as A | the order of deferred calls decides what counts as a click | — | an action that defers again, an asynchronous answer, and an IDE edit's caret placement still stop the run |
| C. Count the run's dispatched actions and ignore caret moves until they have run | as A | needs a completion signal GPUI does not give for actions that answer later | — | as B for asynchronous actions |

## Decision
**A.** `paused_caret` and the comparison in `vim_caret_moved` are gone. `Editors::vim_click_guard`
(a canvas painted with the editor area while Vim is on, `split.rs`) registers a capture-phase
`MouseDownEvent` listener for the whole window that calls `vim_pointer_down` (ADR 1273),
which stops a sliced run whose replay keys still wait and lets the click go on. The editor
area's own capture listener stays, so a click in the editor stops the run before the editor
moves the caret, as before; the second call does nothing.

## Consequences
- **Tests (journey `vim-mode`):**
  - `macro_action`: `300@c` of `Q6GA!<Esc>` must append all 300. Fails on main ("the
    macro's own IDE action stopped it: 12 of 300 runs"), passes here (300 of 300 in all
    10 paired runs, after 416 ms to 1.04 s, median 464 ms).
  - `macro_click_outside`: `20000@b` of `A!`, then a click in the empty part of the file
    tree; the text must stop changing. Fails on main ("1215 of 20000 runs, still running"),
    passes here.
  - `macro_click` (ADR 1273, a click in the editor) passes.
  - The Vim simulator slices native runs every 5 steps in the random-keys test and delivers
    `]d`'s caret move at the end of the update (`Queued::Jump`), with macros of `]d` and
    `20@a` among the keys.
- **Perf:** no work per caret notification; one capture listener per editor area. See the
  batch's progress entry for the paired journey timings.
- **Known limitation:** the caret moved between slices by something that is not a click (a
  language server's answer to an earlier `gd`, the debugger stopping in this file) is where
  the next slice goes on. ADR 1273's "any other caret move between slices stops it at its
  next slice" is withdrawn.
- **Found, not changed:** an IDE action in a run is dispatched at the end of the update, so
  the keys after it in the same slice run first (`Q6GA!` appends where `6G` went, and the
  moves land after). A slice that ends between `6G` and `A` puts that `!` on another line
  (the journey counts every `!`). Listed in the known limitations.
