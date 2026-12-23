# 0935 — The runtime details pane's "Metrics" note wraps instead of being cut

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch A, under spec §13.0 · **Tickets:** E-06 (leftover), hardening A · **Related:** ADRs 0720, 0733

## Context
Selecting a graph node (or a tree row) whose process is not in the process table shows,
in the details pane, `Metrics  not in the process table (open PROCESSES to load it)`. Every
value of the pane is one truncated line, and the pane is about 400 px wide, so the note
was cut to "not in the process table (open PROCESS…" (E-06's screenshots show it). The
part that was cut is the part that tells the user what to do.

## Decision
- Values that are data (state, PID, memory, initial call) stay one line, cut with an
  ellipsis: they are short, and cutting a long MFA keeps rows aligned.
- The note is not data: it is a separate row under the same "Metrics" key, muted, and it
  **wraps** (`whitespace_normal`, `min_w_0`). The text says what is missing and how to get
  it: "Not in the process table yet. Open PROCESSES to load memory, mailbox and
  reductions."
- The key column's width is a named constant (`DETAIL_KEY_W`, 110 px), as the design lint
  asks; that also lowers `runtime_ui/view.rs`'s allowance in the lint from 17 to 16.

## Alternatives considered
| Option | Performance | Developer experience | UI polish |
|---|---|---|---|
| **Wrap the note (chosen)** | nothing measurable: one more text run when shown | small, local | the whole sentence is readable; data rows keep their alignment |
| Shorter text that fits ("not loaded") | same | same | loses the instruction |
| A tooltip with the full text | same | a hover handler per row | the hint hides behind a hover |
| A "Load metrics" button that opens PROCESSES | a request on click | a new action: not hardening | best, but a feature; left for later |

## Consequences
- The pane grows by a line or two when the note shows; nothing else moves.
