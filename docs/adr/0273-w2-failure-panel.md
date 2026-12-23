# 0273 — The W2 failure panel (TEST RESULTS): built off the UI thread, drawn from bounded data

**Status:** accepted (the "Expected (left)" / "Actual (right)" labels are superseded by ADR 0698: "left" / "right")  
**Date:** 2026-12-18 · **Decided by:** implementing agent for the Phase D GUI, under spec §13.0 · **Tickets:** D-03 GUI (panel, jump to code, frame navigation, copy buttons), D-02 GUI (both TE-04 reruns, "Rerun all failed")

## Context
The core's `FailureView` (ADR 0254) holds everything W2 shows for one test's latest result:
header, assertion with left/right and a token diff (4k-token cap), ExUnit's formatted
failure for other shapes, classified frames with resolved paths, captured log and console
tails with truncation markers, the reproduction line and the TE-04 rerun commands with
`RERUN_CAVEAT`. Building it needs the run's parsed model and console, which the run's
driver owns while it runs (ADR 0270); a diff of two large inspected values can take a few ms.

## Research
- `FailureView` construction cost is bounded by `Limits` but not free; it must not run on
  the UI thread per frame or per click without a cache.
- ExUnit's own CLI output prints left/right in colour with changed parts highlighted; users
  expect the same reading order (left = expected side written in the assertion's left
  operand, right = actual). No implementation was followed; the colours come from the theme.
- Frames: a project frame is where the user acts; dependency frames are useful when the file
  exists under `deps/`; Elixir/OTP frames are context.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Build the view off the UI thread on selection (parked job, or a request to the running driver), cache it by (node, run, result version), draw it as static elements** | One build per selected result; nothing per frame beyond layout of what is visible | Panel opens on click in the tree, gutter or "N failing" status; all actions in place | Code blocks with changed spans highlighted, side-labelled frames | Panel can lag the click by a build (ms) |
| B. Precompute views for every failure as results stream | Work for failures nobody opens; memory per failure | — | — | Bursts of failures slow the stream |
| C. Show ExUnit's formatted text only | Cheapest | Loses frame links and structured reruns | Plain text | Misses W2 |

## Decision
Option A, in `exunit_ui/failure.rs` (drawing) and `exunit_ui/dock.rs::ResultsPanel` (bottom
panel tab **TEST RESULTS**).

- **Header:** status badge, module and test name, `file:line` link (opens the editor there),
  duration, seed, tags (`nil` values omitted).
- **Actions:** **Open assertion**, **Rerun test (seed N)**, **Rerun original run**, **Copy
  reproduction**, each with a tooltip giving the exact command, its directory and the TE-04
  caveat; disabled with the reason when untrusted or no toolchain. The panel header says
  how many tests fail and has **Rerun All Failed** (`Target::Failed`, explicit locations).
- **Per failure:** kind or exception, message, the assertion's code, **Expected (left)** and
  **Actual (right)** as monospace blocks with the diff's changed spans on a tinted
  background, and a note when the diff is cut (`ValuesCut`), too large (`TooLarge`) or not
  possible (`NoValues`); ExUnit's formatted failure otherwise.
- **Stack frames:** grouped side label (project app name / dependency / Elixir-OTP / unknown);
  project frames bold and clickable; dependency frames clickable when the resolved file
  exists; others dimmed.
- **Captured log and console:** ANSI stripped, the core's truncation markers kept.
- The view is built by `TestsService::failure_view` on a background task and kept until its
  result key (node, run, result version) changes; a new run's result rebuilds it.

## Reasoning
1. **Performance.** Nothing is computed for failures that are not opened; an open panel costs
   one build per result change and layout of a bounded element tree (every part is capped
   by the core's `Limits`).
2. **Developer experience.** Everything to act on a failure is in one place, with the exact
   commands (copyable) and jumps to the project frame that matters; reruns keep the seed.
3. **UI polish.** Left/right side by side in reading order, diff highlights instead of colour
   codes, side labels instead of a raw stack trace.

## Consequences
- A structural term diff (ADR 0091's additive schema field) can replace the token spans later
  without changing the panel's layout.
- The panel shows the latest result only; flaky history is P1.

## How to overrule
Precompute views in the driver (option B) by calling `FailureView` construction in
`driver::fold` for failed results, or replace `failure::render` with the formatted text (C).
