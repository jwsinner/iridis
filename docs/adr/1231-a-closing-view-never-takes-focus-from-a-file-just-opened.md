# 1231 — A view that closes never takes the keyboard from a file just opened; a lost focus goes back to the editor area

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch V, under spec §13.0 · **Tickets:** hardening V (batch P's merge checks) · **Related:** ADRs 0623, 0956, 1020

## Context
The `new-project` journey timed out now and then at loads above about 40, waiting for the
editor's focus after Go to File: the file was active, but the keyboard was on the
workspace root, so what the user typed next went nowhere.

**Cause.** ADR 0623 added a check for a view in the editor area (the fetch panel, the
runtime view, a diff) that is replaced or closed while it holds the keyboard: the
workspace's render notices the change and registers a next-frame callback that moves the
focus to the workspace root if the focused handle is not drawn. GPUI runs next-frame
callbacks before it draws that frame. Go to File over such a view does, in order:
1. closes the picker and the view; the workspace is drawn without the view, and the check
   is registered;
2. reads the file off the UI thread;
3. inserts its tab and focuses its editor (not drawn yet: the frame that draws it is next).

If the read finishes before the next frame's callbacks run (a loaded host, where the
frame tick is late), the check sees an editor handle that is not drawn yet, takes it for a
lost focus and gives the keyboard to the workspace. Nothing gives it back.

**Deterministic reproduction.** A journey-only switch in the driver build,
`IRIDIS_JOURNEY_LATE_FOCUS_CHECK=1`, runs the same check also when the next file becomes
active (before it is drawn), which is the order a loaded host gives it at random. The
`new-project` journey sets it. With main's check the journey failed at the second Go to
File, out of the runtime view after Run in IEx: "lib/f03a_app.ex active and focused: not
reached within 60 s; … aux=null focus="workspace" active=…/lib/f03a_app.ex" (load 18–23).
The first Go to File, out of the fetch panel with no tab open yet, passed under the switch
(why was not looked into: the failure has the reported signature, and the rule below covers
both).

## Decision
1. **The check remembers what had focus when the view changed** (`before`). The focus is
   lost only if nothing has it, or it is still on that same handle and the handle is no
   longer drawn (`focus_lost`). A handle focused since, such as the editor of the file just
   opened, keeps the keyboard: the next frame draws it.
2. **A lost focus goes to what the editor area shows** (`focus_editor_area`, as Escape in
   a panel does, ADR 1020): the view's own handle, else the active editor, else the
   workspace root. Main sent it to the root even when an editor was showing, so the
   keyboard reached shortcuts but not the text.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Remember `before`; lost focus to the editor area (chosen)** | One handle clone per view change | Typing after Go to File always reaches the file | — | — |
| B. Run the check two frames later | — | Narrows the race, still there under load | — | Timing-dependent |
| C. Focus the editor again after its first draw | One callback per open | — | — | Would also steal focus the user moved meanwhile |
| D. Harness only (retry the wait) | — | Users keep typing into nothing | — | Hides a real bug |

## Tests
- `workspace::focus_lost_tests::a_closing_view_never_takes_the_focus_from_an_editor_just_focused`.
  With main's rule swapped in it failed: `assertion failed: !focus_lost(Some(&1), Some((&2, false)))`.
- Journey `new-project` with `IRIDIS_JOURNEY_LATE_FOCUS_CHECK=1`: failed on main's check
  as above; passes with the fix (both Go to File steps focused within about a second).
