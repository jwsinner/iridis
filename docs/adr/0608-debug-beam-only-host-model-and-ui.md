# 0608 — BEAM-only host model and Debug view

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-07, under spec §13.0 · **Tickets:** DBG-07 · **Related:** ADRs 0532, 0550, 0553, 0576, 0601

## Context
The new answers and events have to fit the snapshot model (ADR 0532): commands return
at once, answers land in an `Arc` snapshot, and the UI redraws from it. DBG-10's Debug
view already has empty Mailbox and Callers tabs. DBG-05's breakpoint editor holds a
breakpoint's options.

## Decision
- **Decoding** (`ide-debug::decode::beam`). It is bounded like the rest: strings in one
  `Text` arena with `TextRef` spans, and list and text limits from `Limits`. The fuzz
  suite covers every decoder.
- **Model** (`model::beam`). `BeamState` is one `Arc` in the snapshot. It holds the
  options, mailboxes and histories by pid (sorted `Vec`s, the newest few kept), the last
  callers answer with its receive time, holds, recording pids, and notices (at most 64).
  - `BeamCommand::{Mailbox, Callers, HoldCallers, Options, HistoryStart, HistoryStop,
    History, Dismiss}`. Resumes and clears drop the per-stop parts.
  - Options persist across attaches and are sent after each attach when they differ from
    the defaults.
- **Session API**: `mailbox`, `callers`, `hold_callers`, `set_beam_options`,
  `history_start/stop`, `history`, `dismiss_notice`. Message scopes go through DBG-05's
  `set_breakpoint_with` (ADR 0601).
- **Debug view** (`debug_ui::beam`):
  - **Mailbox tab.** Queued messages with kind badges (call, cast, system, exit, down),
    sender and preview, plus links and monitors.
  - **Callers tab.** A live countdown and a progress bar per caller, and Hold / Release
    (gated on `hold_callers`).
  - **History tab.** Record or stop, the events with depth indentation, and the crash
    report (Stack, Last Calls) above them.
  - The tabs poll once a second while shown and paused, and only then (the Mailbox tab
    only while the queue has at most 1,000 messages; past that, its Refresh button).
  - **Toolbar.** A "Break on Raise" toggle, gated on `break_on_raise`. Step buttons are
    disabled at a raise stop, with the reason.
  - **Notices.** Raised and crashed notices in the notice strip (NoticeKind Raised and
    Crashed). A click selects the process, opens the crash report and opens the source.
  - Process rows at a raise show a Zap icon and the exception.
- **Breakpoint editor**: the "Stop In" section (ADR 0601), `editor/debug_scope.rs` over
  `debug_ui::scope`. Choices without the engine feature are disabled with a tooltip.
- Every control is gated on the engine's features (ADR 0550). An older engine shows the
  DBG-10 empty states.

## Alternatives
- **A separate BEAM panel.** Rejected: the data belongs to the selected paused process,
  next to its frames and variables.
- **Push updates from the engine (callers every 100 ms).** Rejected: traffic for a tab
  that is often hidden. A 1 s poll while shown is enough, and the countdown animates
  locally from the receive time.
- **HashMap-keyed state.** Rejected: `ide-debug` is a hot crate (no HashMap). A few pids
  in sorted `Vec`s are faster anyway.

## Consequences
- The snapshot grows by one `Arc` pointer. Unchanged BEAM state is not cloned on publish.
