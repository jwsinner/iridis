# 1280 — A quit from outside Iridis (the Dock, logout, restart) asks first on macOS

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AA, under spec §13.0 · **Tickets:** hardening AA (review of batches X and Y, finding 1) · **Amends:** ADR 1250 · **Related:** ADRs 0453, 1180, 1283

## Context
ADR 1250 made Quit and the window's close button ask while work runs. On macOS only Cmd+Q
and the menu's Quit go through Iridis's Quit action (`macos.rs`, `quit_via_workspace`).
GPUI's app delegate (gpui-fast-macos 0.1.23, `platform.rs`, `build_classes`) has
`applicationWillTerminate:` and no `applicationShouldTerminate:`, so AppKit's own
`terminate:` goes ahead at once. That is what the Dock's Quit, a logout, a restart, a
shutdown and an Apple event (`osascript -e 'quit app "Iridis"'`) send. With
`mix phx.server` in a terminal and unsaved edits, Dock → Quit ended everything without a
question; unsaved text survived only in the recovery snapshots (ADR 1180's kept text
excepted). This predates batch X.

GPUI's own `cx.quit()` (Iridis's Quit after its question, the automated perf and journey
runs, the last window closing) also ends in `[NSApp terminate:nil]`, so a hook on
`terminate:` must tell the two apart.

What AppKit offers (`NSApplicationDelegate.applicationShouldTerminate:`): `NSTerminateNow`,
`NSTerminateCancel`, or `NSTerminateLater`, after which the app runs its run loop in
`NSModalPanelRunLoopMode` until `replyToApplicationShouldTerminate:` (YES quits, NO
stays). A logout or restart that meets `NSTerminateLater` waits for the reply under
loginwindow's own Apple-event timeout; when it runs out the logout is cancelled and macOS
names the app, the machine does not hang. `NSAppleEventManager.currentAppleEvent` is the
quit event (`kCoreEventClass`/`kAEQuitApplication`, with `kAEQuitReason` for a logout,
restart or shutdown) while AppKit handles one, and nil for `terminate:` sent in code.

## Decision
1. **At startup, before the app runs,** Iridis adds `applicationShouldTerminate:` to GPUI's
   registered `GPUIApplicationDelegate` class through the Objective-C runtime
   (`class_addMethod`; objc2 0.6.5, already in the tree through gpui-kit). No fork of GPUI;
   a method already there (a later GPUI) is kept.
2. **No quit Apple event being handled** (Iridis's own `cx.quit()`): `NSTerminateNow`, as
   before. Every in-app path keeps its behaviour, the automated runs included.
3. **A quit Apple event** (the Dock, logout, restart, shutdown, `osascript`):
   `NSTerminateLater`, and Iridis's Quit runs on GPUI's foreground executor, asking the
   active window's workspace exactly as Cmd+Q does (ADR 1250). The answer replies:
   - nothing unsaved and nothing working: nothing is asked, YES at once, so a logout with
     an idle Iridis is not held up (a count of busy terminals takes one hop off the UI
     thread first);
   - Quit, Don't Save, or Save All that saved: YES;
   - Cancel, Esc, a Save All that failed: NO (a logout is cancelled; macOS says Iridis
     cancelled it);
   - another question about leaving already open (ADR 1283): NO at once; the open question
     stays.
   If the user does not answer, loginwindow's timeout cancels the logout as it would for
   any app; the question stays open and its answer still replies.
4. A second quit event while one waits: `NSTerminateCancel`.

### Windows and Linux (recorded; not changed)
- **Windows.** gpui-fast-windows 0.1.23 answers `WM_QUERYENDSESSION` with TRUE on its
  hidden platform window, and its windows' procedure passes it to `DefWindowProc` (TRUE);
  `WM_ENDSESSION` runs GPUI's quit callbacks and exits. So a sign-out, restart or shutdown
  ends running work without asking; unsaved text survives in the recovery snapshots.
  Asking needs `ShutdownBlockReasonCreate` and a FALSE answer from a window procedure GPUI
  does not expose: not cheap. Not done.
- **Linux.** GPUI implements no session-manager protocol (XSMP, GNOME's `Inhibit`): a
  logout closes the display connection or systemd-logind sends `SIGTERM` to the session,
  and Iridis has no `SIGTERM` handler (the default ends it; the terminals' programs get
  `SIGHUP` as their PTY closes). Asking would need a D-Bus inhibitor: new behaviour in the
  hardening window (ADR 0711). Not done.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `applicationShouldTerminate:` added at startup; `NSTerminateLater` only for a quit Apple event (chosen)** | None until a quit event | Dock, logout and restart ask as Cmd+Q does; idle quits go ahead | The same question everywhere | Depends on GPUI's delegate class name; logged and skipped if missing |
| B. `NSTerminateCancel`, then Iridis's Quit | — | The question shows | — | Cancels every logout and restart with Iridis open, idle or not: the user logs out twice |
| C. Hook every `terminate:` and mark Iridis's own quits | — | — | — | Every `cx.quit()` caller (perf runs, journeys, the last window) must set the mark; one missed asks in an automated run |
| D. Replace the quit Apple-event handler (`NSAppleEventManager setEventHandler:`) | — | Same reach | — | Loses AppKit's own quit handling (reasons, documents); suspending and replying to the event by hand |
| E. Fork GPUI to add the delegate method | — | — | — | A patched dependency to carry (no forks while one is avoidable) |
| F. Leave it | — | Running work and unsaved text end without asking | — | Data loss |

## Tests
- macOS only: Iridis cannot run it on Linux. `cargo xtask check-macos` type-checks and
  clippies it (both passes). Founder checks in `docs/demo/README-macos.md` ("Quit from
  outside Iridis asks first").
- The in-app paths it shares (the question, its answers, one question at a time) are
  covered on Linux by the journey `leave-asks-first` and
  `workspace_leave::tests::one_way_of_leaving_at_a_time`.

## Upstream
Worth reporting to GPUI (not filed: the GitHub rule is read-only): the macOS app delegate
has no `applicationShouldTerminate:` hook, so apps cannot ask before a Dock quit or logout;
Windows answers `WM_QUERYENDSESSION` TRUE with no hook either.
