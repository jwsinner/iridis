# 1334 — The quit guard sees every spelling of a quit; the UI driver's own quit stays a system end

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AF, under spec §13.0 · **Tickets:** hardening AF (independent review of batch AC, finding 5) · **Amends:** ADR 1300 (decision 2) · **Related:** ADRs 0620, 0621

## Context
ADR 1300 tells Iridis's own quits from GPUI's by marking every quit Iridis starts
(`system_end::quit`). A unit test fails on any other quit in `ide-ui`'s sources, but it
matched only the literal `cx.quit()` on one line: `app.quit()`, `cx.update(App::quit)`, or a
call split over two lines slipped through, and such a quit would keep its dirty tabs' text
as at a system end. Main's matcher (`line.contains("cx.quit()")`) finds 1 of the 6 spellings
in the new test below. Nothing in `ide-ui` quits another way today: the wider guard finds
nothing.

The review also noted that gpui-kit 1.0.0's driver quits by itself (`driver/session.rs`
`After::Quit`; `driver/runtime.rs` at the end of its input), unmarked, so a driven run that
ends that way is treated as a system end.

## Decision
1. **The guard** (`system_end::tests::every_quit_goes_through_system_end`) joins each
   source file's code with whitespace and comments removed and finds `.quit()` on any
   receiver and `App::quit` used as a function, reporting the line. `system_end.rs` itself
   is the only file allowed to call GPUI's quit. A test checks the matcher against the
   spellings above and against `system_end::quit` and `quit_app`, which must pass.
2. **The driver's own quit stays a system end, documented.** Iridis cannot tell it apart
   from GPUI quitting by itself (both arrive as GPUI's quit, unmarked, and gpui-kit has no
   hook), and keeping the text is the safe side of that doubt: a driven run that ends
   through the driver keeps its dirty tabs' text for its next start. The journeys and crash
   cases quit through Iridis's Quit (`App::quit` presses Ctrl/Cmd+Q) or end it on purpose
   (a kill, a signal), never with the driver's `quit` command. `docs/testing/shot.sh` ends
   with the driver's input ending: a screenshot script that leaves a tab unsaved gets the
   recovery dialog at its next run with the same `DATA` folder, as it did before ADR 1300
   (the ticks' snapshots were left behind then); a script can end with Ctrl+Q, or use a
   fresh `DATA`.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A whitespace-free match of `.quit()` and `App::quit`; the driver's quit documented (chosen)** | Test only | A new spelling of a quit fails the test | — | A quit through a macro or a function pointer under another name is still missed |
| B. Parse the sources (`syn`) | — | Exact | — | A new dev-dependency for one test |
| C. Treat every quit under the driver (`GPUI_KIT_DRIVER` set) as Iridis's own | — | Driven runs never keep text at the driver's quit | — | `display-gone-mid-edit` runs under the driver: the display going away would no longer be a system end there |
| D. Ask gpui-kit for a "the driver is quitting" flag | — | Exact | — | Upstream change (listed for the lead) |

## Tests
- `system_end::tests::the_quit_guard_sees_every_spelling` (`cx.quit();`, `app.quit();`, a
  call split over lines, `cx . quit ( );`, `cx.update(App::quit)`,
  `cx.update(gpui_kit::App::quit)` found; a comment, `system_end::quit` and `quit_app` not).
- `system_end::tests::every_quit_goes_through_system_end` passes on the branch.
