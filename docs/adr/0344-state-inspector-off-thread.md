# 0344 — State inspector: one request at a time, polled and decoded on a worker, cancellable; masked by default, Reveal only on click

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for the Phase E GUI, under spec §13.0 · **Tickets:** E-03 GUI (checklist step 5)

## Context
`RuntimeClient::state` returns a `PendingReply<StateSnapshot>`. `TermView::new` builds the
rows. `TermView::state_at` and `attach` fetch subterms beyond the bounds. A snapshot can be
large (OtpLab.Big: 600 KB of process memory), and decoding happens on the thread that polls.
The rules: never log or persist a snapshot, mask secrets by default (`masked()`), show
"Loading" only after 100 ms, cancel the previous request when the user inspects another
process, offer "Snapshot anyway" (with `confirm`) when the guard refuses, and show a
part's error inline.

`InspectError`'s conversion from `RuntimeError` was private to the core. The GUI needs it
because it polls the reply itself.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A background task polls the `PendingReply` with backoff (0.5 ms doubling to 8 ms), checks a cancel flag between polls, builds the `TermView` on the worker, and hands it to the UI; a generation counter drops stale answers** | Decode and row building never on the UI thread; cancellation frees the worker within 8 ms | Small: `InspectError::from_runtime` made public in the core | Loading appears only after 100 ms (a timer re-renders) | Polling wakes up to 125 times a second while waiting (async timers; no thread is blocked) |
| B. `wait()` on a worker without cancel | Same decode cost | Simpler | A slow process holds the worker until its timeout | Stale answers need a generation check anyway |
| C. The core's `Inspector` (`request` / `poll`) polled on the UI tick | `poll()` decodes the reply and builds the `TermView` on the polling thread, which would be the UI thread: several ms for OtpLab.Big | Least GUI code | Frames stall on big snapshots | — |

## Decision
Option A (`runtime_ui/inspector.rs`). It keeps the core `Inspector`'s rules: one
snapshot and one part fetch in flight, and a new request drops the previous
`PendingReply`, which cancels it in the helper. The difference is where the polling
happens. The core gains two small public items in
`helper/inspect.rs`, with a test: `InspectError::from_runtime(e, timeout)` and
`TermView::row_module(i)`. The second gives the module of an atom or struct row for "source"
links.

- **Rows:** `write_row`, depth indent, toggles, "load" on fetchable rows (`state_at` on a
  worker, `attach` on the UI thread), Expand all, and Copy (the rows as text, masked
  values still masked). A part's error is shown on its row.
- **Errors:** `InspectError` variants are put in words: timeout, not a known behaviour,
  process gone, too large (with "Snapshot anyway", which asks to confirm first), helper
  gone.
- **Masking:** "N values masked (best-effort)" with Reveal. Reveal re-requests the
  snapshot with `unmask: true` only when clicked, and the view then says the secrets are
  shown for this snapshot only. Inspecting again masks them again.
- **Privacy:** nothing of a snapshot goes to the log, the session file or a cache. The
  view is dropped when the run ends or another process is inspected.

## Consequences
- Inspecting OtpLab.Big takes about 0.5 ms in `sys:get_state` and 25 ms to the drawn view
  (debug build). OtpLab.Vault shows 5 values masked.
