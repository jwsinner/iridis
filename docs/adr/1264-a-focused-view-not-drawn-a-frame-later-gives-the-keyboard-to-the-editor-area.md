# 1264 — A focused view that is still not drawn a frame later gives the keyboard to the editor area

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch Y, under spec §13.0 · **Tickets:** hardening Y (finding 4; review of batch V; the lead's `new-project` failure on the batch V merge) · **Amends:** ADR 1231

## Context
ADR 1231 trusts a handle focused after a view in the editor area closed (the editor of a
file just opened from Go to File) to be drawn by the next frame, and never checks again.
If it is never drawn, the keyboard stays on it. gpui sends keys from a focused handle the
last frame did not draw from the window's root (`focus_node_id_in_rendered_frame` falls
back to the root node), whose path holds gpui-kit's `Root` and not the workspace's key
context: Ctrl+P, typing and Enter all go nowhere.

**The lead's failure** on the batch V merge (load about 18): Go to File for
`test/f03a_app_test.exs` → "not reached within 60 s; last state: aux=\"fetch\"
focus=\"unrendered\" active=…/mix.exs". Cause, from the code and a run with focus logging:
Add from Packages calls `fetch_submitted`, which opens `mix.exs` (`Editors::open` reads it
on the background executor) and then shows the fetch panel, focusing it. The read lands
later and `make_active` focuses the `mix.exs` editor, which the fetch panel covers:

- read done before the frame that shows the panel (an idle host): ADR 0623's check sees
  the handle that had focus then (the editor) undrawn, and gives the keyboard to the panel;
- read done after that frame (a loaded host): the check saw the panel focused and drawn, or
  saw the editor focused since and trusted it (ADR 1231). Nothing checks again; the
  keyboard stays on the hidden editor. The picker's Enter did not fail on its own: Ctrl+P
  never reached the workspace, so no picker opened (the failure's screenshot shows none),
  and the typed query and Enter went nowhere too.

**Deterministic reproduction.** A journey-only switch in the driver build,
`IRIDIS_JOURNEY_SLOW_OPEN_MS=300`, reads every file opened in a tab 300 ms late (the
`new-project` journey sets it). Main's focus code with the switch: failed 2 of 2 (load
7–8) with the lead's exact state and the same screenshot (the fetch panel, no picker).

## Decision
1. **Every render of the workspace looks at the focused handle**: if the last frame did not
   draw it, a next-frame callback registered from the render (so it runs once this frame
   has been drawn) checks again. If the keyboard is still on that handle and it is still
   not drawn (`undrawn_focus_lost`), focus goes to what the editor area shows
   (`focus_editor_area`: the view over it, else the active editor, else the workspace
   root), and to the workspace root if that is the same undrawn handle (an editor in a
   hidden group). A handle focused meanwhile is left for its own check. One check waits
   at a time per handle.
2. ADR 1231's check, when it keeps a handle focused since that is not drawn yet, asks for a
   render, so the check above follows.
3. ADR 1231's guarantee holds: a handle just focused is drawn by the frame its render
   belongs to, so the check finds it drawn and leaves it.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Re-check an undrawn focused handle once the next frame is drawn (chosen)** | One lookup per workspace render; one callback per focus change | The keyboard never stays on something not shown | — | — |
| B. Re-check from the ADR 1231 check only (a callback registered from an update) | — | gpui runs it before the next frame is drawn: Go to File's editor looked lost and the keyboard went to the workspace (tried: the journey failed 2 of 2 at the second Go to File, load 16) | — | Breaks ADR 1231 |
| C. `Editors::open` never focuses a file opened behind a view | — | Fixes this flow only; a view torn down between frames is not covered | — | In batch X's area of `editor/mod.rs` |
| D. Fetch flow focuses the panel again after `mix.exs` opens | — | This flow only | — | Races again with any other late focus |

## Tests
- `workspace.rs` `focus_lost_tests::a_focused_handle_still_not_drawn_a_frame_later_is_lost`
  (the rule), and ADR 1231's test unchanged.
- Journey `new-project` with `IRIDIS_JOURNEY_SLOW_OPEN_MS=300` (and ADR 1231's
  `IRIDIS_JOURNEY_LATE_FOCUS_CHECK=1`): **main** failed 2 of 2 as above; with the fix it
  passes (runs and loads in the batch Y progress entry). With the switch, the log showed
  the hidden `mix.exs` editor taking the keyboard 300 ms after the panel, and the check
  giving it back to the panel 16 ms later.
