# 0620 — Journey probe: the debug build writes its observable state to a JSON file (`IRIDIS_JOURNEY_STATE`), and the gpui-kit driver supplies the input

**Status:** accepted
**Date:** 2026-12-19 · **Decided by:** implementing agent for F-03a, under spec §13.0 · **Tickets:** F-03a · **Related:** ADRs 0621, 0622, 0211

## Context
F-03a scripts whole user journeys through the real GUI. They include New Project, adding a
dependency, tests, Run, reload and commit. They also include crash recovery and a soak run
lasting hours.

The gpui-kit in-process driver (`GPUI_KIT_DRIVER=stdin`) can click, type, press keys and
find elements by id, role and label. It can only see elements that opt in with
`.test_support()`, and it cannot read the IDE's model:

- the editor text and whether a buffer is dirty;
- whether the folder is trusted;
- the test status;
- the run state and the processes the IDE owns.

Reading pixels or OCR would be slow and fragile.

## Research
- **gpui-kit driver.** Commands are `find`, `click`, `key`, `type`, `frame` and `wait`.
  The replies give the bounds, role, label and value of observed elements only. It has no
  hook for app state.
- **Zed's `VisualTestContext`.** It runs tests in-process against the model, but it is not
  the real binary with a real window and real child processes. F-03a must cover crashes and
  the reaping of processes the IDE owns.
- **VS Code smoke tests.** Playwright drives the DOM and reads it, so the UI and its state
  are one tree. GPUI has no such tree.
- **IntelliJ `Robot` / Remote-Robot.** An HTTP server inside the IDE answers queries about
  the component tree and the model. That is the same idea as a probe inside the app.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A probe in the debug build: every 250 ms, when `IRIDIS_JOURNEY_STATE` is set, the workspace serialises a small snapshot and writes it atomically (tmp + rename) on the background executor, only when the snapshot changed** | Off unless the variable is set; at most 4 writes a second, off the UI thread; the snapshot is bounded (text ≤ 256 KiB) | Checks read plain JSON from the harness, with no protocol to keep in step | None | The probe can drift from the UI; journeys also check the disk, processes and git |
| B. Extend the gpui-kit driver with app queries | — | Needs a gpui-kit change, which is an external crate | — | Couples gpui-kit to Iridis |
| C. An HTTP or socket server in the app | A listener in every debug run | Async plumbing for a read-only view | — | Port clashes in parallel runs |
| D. Screenshots and OCR | Slow | Flaky | — | — |

## Decision
- **A.** `crates/ide-ui/src/journey.rs` holds the path, a ring of the last 32 status
  notices, the atomic write, and the app's own RSS, fds and threads on Linux.
  `workspace_journey.rs` builds the snapshot. It holds:
  - the root, trust, any dialog, the status bar fields and the tabs (path and dirty);
  - the active buffer (text, dirty, cursor line);
  - the editor-area view (aux);
  - the test state and the runtime run state, with its owned pids;
  - the project search counts and the supervisor's running children.
- The task is detached, because `open_folder` clears `Workspace::tasks`.
- Journeys never trust the probe alone. They also check the files on disk, `git status`,
  the process table (every descendant of the IDE must be gone after quit or a kill) and
  the logs.

## Consequences
- The probe ships in debug builds only, because the driver needs `debug_assertions` and
  the `driver` feature. Release builds ignore the variable's absence, and the probe costs
  nothing there.
- New observable state is a field in `workspace_journey.rs`.

## How to overrule
Delete `journey.rs` and `workspace_journey.rs`. The harness in `xtask/src/journeys` would
then have to read state another way (B or C).
