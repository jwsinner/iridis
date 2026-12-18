# 0254 — Failure cockpit data: token diff, frame classes, bounded logs and console, reproduction line

**Status:** accepted (implementing agent; lead reviews)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for Phase D core, under spec §13.0 · **Tickets:** D-03

## Context
TE-03/W2: assertion text, left/right and a diff when the failure carries them (otherwise the
formatted failure), stack frames with user/dependency boundaries, captured output, duration,
seed, exact rerun command, status, run identity; Copy reproduction. §8.7: bounded term diff;
no unbounded `Inspect`. G10: truncation visible. The formatter (ADR 0091) already sends
`left`/`right` as inspected strings ≤ 8 KiB (`limit: 50`, pretty, width 80), frames with the
module's OTP app, logs ≤ 64 KiB and `truncated` field names.

## Research
- ExUnit's own diff (`ExUnit.Diff`) works on terms in the VM and would need a new event
  field; ADR 0091 left it as an additive schema change.
- imara-diff 0.2 (Apache-2.0, already in the workspace for ide-git) diffs any token sequence
  with Histogram; on ≤ 4k tokens it runs in microseconds (`docs/perf/d-exunit.md`).
- Test modules belong to no OTP application (`:application.get_application/1` is undefined
  for them), so their frames have no `app`; their `file` is relative to the suite's directory.
  Elixir's sources install under `<root>/lib/<app>/lib/…`; OTP sources need a versioned
  directory search, so they are classified but not resolved.
- Console output and channel events arrive on different transports; offsets at the host's
  receipt of start/finish give an approximate window, exact only when no other test ran.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Token diff (identifier/number runs, whitespace runs, single punctuation) over the inspected strings with imara-diff Histogram, capped at 4,096 tokens per side; frames classified Project/Dependency/Toolchain/Unknown with existing paths; logs and console as tail-kept `Bounded` text with markers** | Microseconds per failure; work bounded by caps | No schema change; data-only API, unit-tested | Changed fields highlighted inside structs; clear jump targets | Inspect `limit: 50` may elide parts of both values identically |
| B. Character diff | More work per value | Same | Noisy on numbers and atoms | — |
| C. Line diff | Cheapest | Same | Useless on one-line values | — |
| D. Structural term diff in the VM | Extra VM work per failure | Schema change, both sides | Best on nested data | Needs bounded term trees (ADR 0091 follow-up) |

## Decision
Option A, in `ide_exunit::cockpit`: `FailureView::build(model, record, console, ctx,
limits)`; `value_diff` returns spans covering both values (`Complete`, `ValuesCut` when the
VM cut a value, `TooLarge`, `NoValues`); `FrameContext::from_catalog` + optional Elixir root;
`first_project_frame` is the default jump; `Bounded { text, dropped_bytes, cut_at_source }`
with `marker()` text; console span via `Run::console(0)` (1 MiB ring by default, offsets per
test, `console_exclusive`); `reproduction()` gives `cd <dir> && MIX_ENV=test mix test … --seed
N` (PowerShell form on Windows), from Rerun test (same seed).

## Reasoning
1. **Performance.** The cockpit is built on demand for the selected failure; every input is
   bounded (8 KiB values, 4k tokens, 32 frames × 8 failures, 64 KiB logs, 16 KiB console), so
   building it is bounded too and never blocks a frame.
2. **Developer experience.** The GUI gets finished data (labels, classes, paths, spans,
   markers, commands) and renders; the rules are tested in isolation and against real runs.
3. **UI polish.** The panel can highlight the changed struct field, show user frames
   prominently with dependency and toolchain frames dimmed, and say exactly what was cut.

## Consequences
- A structural diff remains a later, additive formatter field.
- Erlang/OTP frames are not resolved to files (classified `Toolchain`).

## How to overrule
Swap `tokenize` for a character or line tokenizer, or add a VM-side diff field and prefer it
when present; the view types stay.
