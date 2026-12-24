# 1201 — Open Settings File and Open Keymap File take the settings lock off the UI thread

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch S, under spec §13.0 · **Tickets:** hardening S (finding 2; review of batch Q) · **Related:** ADRs 1188, 1076, 1023

## Context
ADR 1188 put both steps of **Open Settings File** and **Open Keymap File** (adding the key
list, making a starting file) under `settings::with_lock`, which takes a blocking `flock` on
`settings.lock`. `with_lock`'s own comment says to call it off the UI thread, but
`Workspace::open_user_file` called it on the UI thread. Whoever holds the lock (another
Iridis writing a setting, this process's Neovim import, a palette toggle's background write)
holds it across a write and an `fsync`. On a slow or busy disk, or a network home folder,
that is long enough to freeze the window: no frames, no input, until the holder lets go.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. The locked work (key list, starting file) on the background executor; the tab opens back on the UI thread when it is done** | The UI thread does no file I/O for the command | The same helper (`with_lock`) and the same pattern as the other file commands (`run_name_op`) | The window keeps drawing; the tab appears when the file is ready (milliseconds when the lock is free) | The tab opens a moment later than before |
| B. `try_lock`, and open without the key list when it is taken | No wait | A second path that sometimes skips the key list | The file sometimes lacks its help | A starting file could still race another Iridis's |
| C. Keep it on the UI thread and document it | — | — | The freeze stays | — |

## Decision
**A.** `make_user_file(dir, name)` does both locked steps; `open_user_file` runs it on the
background executor and, on the UI thread, opens the file or shows "Could not create …" as
before.

## Reasoning
1. **Performance.** The UI thread no longer blocks on another process's lock or `fsync`.
2. **Developer experience.** One more caller of the existing background pattern; `with_lock`
   is now called only off the UI thread, as its comment says.
3. **UI polish.** No frozen window; the command still opens the file.

## Tests
The GUI journey `reload-keeps-undo` gains step 8: the harness takes `settings.lock` itself
(the same `flock`) and keeps it up to 10 s, then runs **Open Settings File**. The palette
command and a frame must come back within 5 s while the lock is held, `settings.txt` must not
be open yet, and it must open once the lock is free. Against main's build the step failed:
the window did not answer until the holder let go (see `docs/progress.md`, batch S).

## How to overrule
Call `make_user_file` directly in `open_user_file` (the window then waits for the lock).
