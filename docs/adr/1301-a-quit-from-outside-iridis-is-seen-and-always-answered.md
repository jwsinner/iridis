# 1301 — A quit from outside Iridis brings its question forward and is always answered (macOS)

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AC, under spec §13.0 · **Tickets:** hardening AC (independent review of batch AA, findings A and B) · **Amends:** ADRs 1280, 1283 · **Related:** ADR 1300

## Context
An independent review of batch AA found two ways a quit from outside Iridis on macOS (the
Dock's Quit, a logout or restart, `osascript`; ADR 1280) could be left waiting:

- **A. The question could be asked where nobody sees it.** `macos.rs` `quit_asking` asked the
  active window's workspace (or the first window's) without bringing anything forward. With
  Iridis hidden (Cmd+H), its window minimized, or another app in front, the question opened on
  that window unseen: a Dock Quit seemed to do nothing, and a logout stalled until
  loginwindow's own timeout cancelled it. Checked in gpui-fast-macos 0.1.23: `activate(true)`
  is `activateIgnoringOtherApps:` (activating an app unhides it); a window's `activate` is
  `makeKeyAndOrderFront:`, and nothing in the quit path called either.
- **B. A question closed in code left the quit unanswered.** gpui-component 1.0.0's
  `Root::close_dialog` and `close_all_dialogs` (`root.rs`) close a dialog without calling its
  `on_close`; only Esc, the backdrop and the dialog's own buttons do. ADR 1283's guard then
  treats the "asking" stage as over (no dialog open), but nothing told the waiting quit no:
  `TERMINATE_PENDING` stayed set, AppKit kept waiting in modal-panel mode, and every later quit
  Apple event was answered `NSTerminateCancel` until the user pressed Cmd+Q. Latent: no code
  closes the quit question that way today.

## Decision
- **A.** For a quit from outside Iridis, `quit_asking` activates the app (which unhides it),
  then un-minimizes the window it asks in (`deminiaturize:` on the window behind its NSView,
  through `raw-window-handle` 0.6.2, already in the tree through gpui) and makes it key and
  front (`activate_window`), before the count and the question. Cmd+Q and the menu are
  unchanged (the user is already looking at Iridis).
- **B.** `LeaveGuard::settle` ends a way of leaving that is no longer under way although
  nothing ended it (an "asking" stage with no dialog open, a count older than 10 s) and gives
  back its number. While Iridis's quit question is open, a task looks twice a second whether
  its dialog is still there; when it is gone unseen, the guard is settled and a quit from
  outside that waits is told no (AppKit stops waiting; macOS says Iridis cancelled the
  logout, as Cancel does). The task ends when the question is answered in any way. A new way
  of leaving also settles a stale one first, without answering (a quit waiting then is the
  new one's own).
- The system-end path (ADR 1300) shows nothing. A quit from outside that waits when a signal
  ends Iridis is told yes (`quit_app` answers it) instead of being left for AppKit.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A + B as above (chosen)** | A 500 ms timer only while the quit question is open | The question is seen; the quit is always answered | Iridis comes forward as a quit from the Dock expects | `deminiaturize:` needs the window's NSView (skipped if there is none) |
| Ask in a new window or a system alert (`NSAlert` modal) | — | Seen | A second look for the same question | GPUI owns the windows; the in-app question would differ |
| B by checking in `should_terminate` | — | — | — | It runs inside AppKit's event dispatch, outside GPUI: the workspace cannot be read there safely |
| B by re-rendering checks (each frame) | A check per frame of the workspace | — | — | The workspace is not re-rendered when only the dialog layer changes |
| Leave them | — | A Dock quit that seems to do nothing; logouts stuck until loginwindow gives up | — | — |

## Tests
- `workspace_leave::tests::a_question_closed_unseen_is_settled_once`: settled only with its
  dialog gone, once; a platform prompt is never settled; a lost count is.
- A is macOS only: `cargo xtask check-macos` type-checks and clippies it; founder checks in
  `docs/demo/README-macos.md` ("Quit from outside Iridis asks first": hidden, minimized and
  behind another app).
