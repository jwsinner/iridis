# 0654 — Inline values after a click: not reproduced, so no shim; a regression test pins the hints of the ticket's sequence

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for DBG-13, under spec §13.0 · **Tickets:** DBG-13 · **Related:** ADRs 0554, 0557

## Context
DBG-10 left this open: "after a left click in the editor, the next stop can drop the
first line's inline value. To reproduce: stop at line 9, click line 11, press Ctrl+F10;
line 6's `_params` value is missing." It added that the provider returns the right
hints, so it suspected gpui-base's inlay refresh. The ticket asks for a shim, not a fork.

## Research
- **The real app, driven.** A debug build with gpui-kit's driver ran the phoenix fixture
  under Xvfb (Docker `iridis-linux-run:spike`), with the `hold` perf driver
  (ADR 0557). Nine runs of the ticket's sequence:
  - a stop at line 9 from a breakpoint, and one from a step (breakpoint on 7, F10);
  - the click at x = 600, 700 and 1000 on line 11;
  - 0.05–2.5 s between the stop, the click and Ctrl+F10;
  - dark and light themes.

  Line 6's `_params: %{}` was there after every run
  (`docs/demo/img/dbg13-inline-after-click-{dark,light}.png`).
- **DBG-10's own screenshots.** Its transcript holds the images it looked at while
  investigating: `dbg10-run-to-cursor-light`, the `l11` crop, and the `rtc2-a`/`rtc2-b`
  crops (keys instead of a click, then a mouse move). Every one shows `_params: %{}` on
  line 6. Its log of the provider's input agrees: hints on 0-based lines 5, 6, 8 at the
  stop on line 9, then 5, 10 at line 11. In the light theme the hint is a pale grey on
  white, so it is easy to miss in a scaled-down screenshot.
- **The engine side** (gated probe on phoenix): the top frame has `_params`, `conn` and
  `products` at line 9 and at line 10, so `hints()` gets the same variables.
- **gpui-base 1.0.0, read through:**
  - `update_inlay_hints` replaces its 100 ms debounced task on each `refresh()`, asks
    the provider for the whole document, and sets the inlays only when they changed.
  - A press clears the inline completion and moves the caret. It does not touch the
    inlays.
  - Layout cuts each row at its inlays.

  Nothing on that path can drop one inlay and keep the others, short of an edit across
  its offset (`adjust`).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. No shim: keep gpui-base's refresh; add a regression test for the ticket's hint sequence; the founder's check repeats the GUI steps** | Nothing added | — | — | If a real case shows up, the screenshot steps reproduce it |
| B. A second, delayed `refresh()` after each stop | Each refresh also re-requests semantic tokens and document colours (`Lsp::update`) | Hides a bug nobody can show | — | Work for no observed failure |
| C. A new provider object per stop | One allocation per stop | Same as B | — | Same as B |

## Decision
- **A.** The inline-value path stays as DBG-10 built it.
- `debug_ui::inline` tests
  `run_to_cursor_from_line_9_to_11_keeps_line_6s_value`. It runs on the fixture's
  `product_controller.ex` with the variables the engine reports at both stops. It
  checks that line 6's hint is present and identical at both stops: the editor's
  inlay there does not change. It also checks that the resume in between clears the
  hints.
- The README's Debugger check has the ticket's sequence as a step, so a failure on the
  founder's machines comes with its conditions.

## Consequences
- An end-of-line inlay cannot be observed through gpui-base's public API: the caret
  sits before it, and `range_to_bounds` and `hit_test` end at the text. So no headless
  editor test covers the drawing. The GUI steps above (the driver's `click`, `key`, and
  `import -window root` under Xvfb) are the check.

## How to overrule
Pick B: `Editors::apply_inline` would spawn a second `refresh()` 150 ms after the first.
