# 0660 — The first window fits the work area, frame included

**Status:** accepted
**Date:** 2026-12-22 · **Decided by:** lead, under spec §13.0 · **Tickets:** founder report (Windows)

## Context
The founder tested the Windows build: "the window opens slightly larger than the screen… it does go off the screen on the top and bottom."

The app asked for a fixed 1360 × 860 window. Two GPUI behaviours made that too big:
- `Bounds::centered` caps the size at the display's work area (`visible_bounds`).
- On Windows, the size is the **client area**. `gpui_platform_windows` (`calculate_window_rect`) adds the title bar and resize borders outside it, half above and half below.

So on a screen smaller than about 1400 × 950 logical px, the client area became as tall as the work area, and the frame spilled past both edges. Common examples are 1920 × 1080 at 150 % (672 px tall without the taskbar) and 1366 × 768.

## Decision
`window_fit::initial_bounds` sizes the first window:
- 1360 × 860 when that fits.
- Otherwise, the work area minus a 24 px margin. On Windows it also subtracts room for the frame (16 × 40 logical px: a title bar of about 31 px and borders of about 8 px).

The client area is centred in the work area, so the whole window, frame included, stays on screen. On the perf runs' 1440 × 900 Xvfb screen the size is unchanged, so there is no perf geometry change.

## Alternatives
- **Open maximized on small screens.** IntelliJ does this on first launch. But it hides that the window can be resized, and it changes the restored layout. A window that fits does the job and keeps the app's behaviour the same.
- **Read the real frame size after the window is created (`GetWindowRect`), then resize.** This is exact, but the window would visibly resize once at startup. It also needs Win32 calls in ide-ui for something constants cover. The frame sizes are fixed by Windows 10 and 11 at a given DPI, and they are logical px, so they scale.
- **Fix it in gpui_platform_windows** (subtract the frame when it checks the bounds). We don't fork GPUI (ADR 0433). We could suggest it upstream, but that is outward-facing, so we'd ask first.

## Consequences
- The window opens fully on screen on small and high-DPI laptops.
- If a future Windows theme draws a much taller title bar, the window could still overlap by a few px. The 24 px margin absorbs that.
