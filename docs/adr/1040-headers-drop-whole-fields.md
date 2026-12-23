# 1040 — Crowded headers drop whole fields, last first, with the rest in a tooltip

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch F, under spec §13.0 · **Tickets:** hardening F, U-01 · **Related:** ADRs 0711 (hardening window), 1022 (wording)

## Context
The Runtime view's header put the command, the run state, the node, OTP, ERTS, Elixir,
the uptime, the VM pid and the run number on one line, each in its own text box with
`truncate`. At 1440×900 with the sidebar open it cut "Elixir 1.20.5" to "Eli…" and the
VM pid mid-number (`he-runtime-tabs-after.png`). The Application outline's header did the
same to "19 modules · 120 functio…" while the index was building. A cut word reads as a
bug, and the reader cannot tell which value is shown.

Conventions:
- **Xcode:** the activity view in the toolbar shows "Running X on Y". When it is narrow,
  it drops the destination before the scheme, and the full text is in the popover.
- **IntelliJ:** the Run tool window's title shows the configuration name, and the rest
  is in the tooltip. The status bar's widgets disappear one by one when the window
  narrows; they are not cut.
- **VS Code:** status bar items have priorities. Items that do not fit are hidden whole,
  lowest priority first.

## Alternatives

| Option | Performance | Developer experience | Risk |
|---|---|---|---|
| **A. Fields in priority order in a one-line wrapping row that clips its second line: a field that does not fit is dropped whole, with its separator. A "…" after the row says something is hidden, and the tooltip has everything** | layout only; one zero-size canvas reads the last field's line after layout (no text measuring) | never a cut word; the most useful fields stay; the full text is one hover away | the "…" appears one frame after a resize: the canvas asks for one more frame (`Window::on_next_frame`) when the cut changes |
| B. Measure each field's text width and choose the fields in render | a text layout per field per render | the same | duplicates the layout engine; the text-layout cache is another agent's area |
| C. A second details row under the header | none | always visible | 22 px more chrome on a view whose tree and table need the height |
| D. Keep `truncate` per field, with a tooltip | none | still cuts words | the bug as it is |

## Decision
A.
- **Runtime header:** status dot and command, then state, node, OTP, Elixir, ERTS, uptime,
  VM pid, run. The command alone may still be cut with an ellipsis when even it does not
  fit. Refresh, Console, Detach and Stop stay at the end, outside the row.
- The tooltip on the row (and on the "…") lists everything in groups: the command and
  state, the node and the connection, the versions, the uptime, pid and run, and the session
  identity that the old `runtime-ident` tooltip had.
- **Application outline summary:** the counts ("19 modules", "120 functions", "12 from
  Expert") are separate fields, dropped last first; the badge and Generate stay.
- Cost: a few small strings per render of these headers, as before; no per-frame work
  beyond the layout itself. The tooltip text is built when it is shown. When the cut
  changes (a resize, a new field), the canvas asks for one more frame with
  `Window::on_next_frame`. A `cx.defer` notify was tried first. It waited for the next
  input event, so the first screenshot at 1280×720 had no "…". The graph and its layout are not touched.

## How to overrule
Put `truncate()` back on the fields in `RuntimeView::header` and on `app-summary`.
