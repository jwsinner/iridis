# 0880 — Stage values: `→ value` at each stage's line, and their own rows in Variables

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for DBG-06, under spec §13.0 · **Tickets:** DBG-06 · **Related:** ADRs 0553, 0554, 0654, 0871, 0878

## Context
The ticket asks for stage values shown clearly: inline per stage and in the Variables
panel during a step, to IntelliJ/Xcode's polish, without slowing a step. IntelliJ shows
inline values at the ends of lines (`name: value`) and, for Java streams, a separate
"Trace Current Stream Chain" window; Xcode shows variables only. A pipeline is the
Elixir equivalent of a stream chain, but its values arrive with the stop (ADR 0878), so
no second window or request is needed.

## Decision
- **Inline (editor).** Each finished stage's value at the end of its line, `→ [3, 9, 15]`,
  in the inline-values colour, before the variables on that line; a line with several
  stages (one-line pipeline) shows the last one's (the line's result). Same bounds as
  variables (60 characters, 4 per line), same lifetime (gone on resume), from the stop's
  data only (`inline::hints`, no request).
- **Variables panel.** Stage rows after the variables: `|> Enum.filter  :153  = [3, 9]`
  (the head row has no `|>`), a hairline rule above the first row of each pipeline, the
  value coloured and expandable like any value; the tooltip says which stage of how many,
  its line and the pipeline's, and that it is the debugger's, not a variable of the code.
- **Breakpoint tooltip** names the macro for generated lines (ADR 0876).
- **A stop is centred.** The screenshots showed the stop line at the viewport's bottom
  edge, with the stage lines (or the clause body) after it hidden: the editor only
  scrolls a jump target into view. `Editors::goto_line` (every jump: a stop, a frame, a
  definition, a search hit) now centres the line unless it is already three or more rows
  inside the viewport, as IntelliJ and Xcode do; a tab opened at a line is centred after
  its first layout. One scroll per jump, no work while stepping inside the view.
- No new setting: the rows appear only when the engine sends stages.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Inline `→` hints and Variables rows (chosen)** | No request; a pass over the frame's vars | Values where the eye is, and in the panel | Matches inline values | — |
| B. A stream-chain window like IntelliJ's | Another view | One more place to look | Heavier | Duplicates the panel |
| C. Variables only | — | Inline values miss the most useful value | — | — |

## Consequences
- `inline.rs` tests cover stages up to the stop line and the one-line case; screenshots
  `docs/demo/img/dbg06-*.png` show a pipeline step, a clause-head breakpoint and a one-line
  `fn` in both themes.

## How to overrule
Return an empty `top_stages()` in `debug_ui::DebugService`. For edge-only reveals, drop
the `center_line` call in `Editors::goto_line`.
