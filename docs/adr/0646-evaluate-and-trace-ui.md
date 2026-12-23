# 0646 — Evaluate and trace in the UI: Ctrl+Shift+Enter (⇧⌘↩), an inline result card, a gutter trace mark with a popover, a Calls panel

**Status:** accepted
**Date:** 2026-12-22 · **Decided by:** implementing agent for C-20, under spec §13.0 · **Tickets:** C-20 · **Related:** ADRs 0430, 0613 (Debug view entry points), 0642, 0644, 0647, 0648

## Context
C-20's UI has several parts:
- an "Evaluate Selection" command with a keybinding and a palette label;
- an inline, lazy, expandable result, with errors at the expression;
- "Trace Calls" from the editor's context menu and from the gutter;
- a gutter popover and a Calls panel (arguments, returns or exceptions, caller pid,
  timing).

The bar is the Debug view's polish (IntelliJ, Xcode) at no cost in speed.

## Research
- **Keys.**
  - IntelliJ evaluates with Alt+F8 (a debugger key). VS Code's Clojure extension
    (Calva) evaluates with Ctrl+Enter or Alt+Enter. Xcode playgrounds run with ⇧↩.
  - The editor input (gpui-base) binds Enter, Shift+Enter and Ctrl/Cmd+Enter itself, so
    a workspace Ctrl+Enter would fight the editor's own binding. Alt+Enter is the
    IntelliJ habit for intentions, which Iridis keeps on Ctrl+. (Refactor This).
  - Ctrl+Shift+Enter (⇧⌘↩ through `sk!`) is free in the workspace map and in the editor
    map. The new `default_bindings_do_not_collide` test now checks the whole default map
    for duplicate keystrokes in a context.
- **The inline result.**
  - Calva and LightTable show the value at the end of the line; that clips long values.
  - IntelliJ's evaluate popup is a floating card with a tree, anchored at the expression.
  - The debugger's variables tree here (DBG-04) already pages lazy values through
    `TermView<TermPart>`.
- **Errors at the expression.** The squiggle path (`TextDecoration`) already draws LSP
  diagnostics; a syntax error's line and column come back from `Code.string_to_quoted`.
- **The gutter.**
  - The line-number column toggles breakpoints (DBG-03).
  - The icons column holds the test markers (Q-01), debug marks and diagnostics.
  - IntelliJ shows a method breakpoint or tracepoint as a distinct glyph in the same
    gutter, with a popover on click.

## Decision
1. **Evaluate Selection** is `EVALUATE_SELECTION_KEY = sk!("shift-enter")`:
   - Ctrl+Shift+Enter on Windows and Linux, ⇧⌘↩ on macOS;
   - in the palette as "Evaluate Selection", next to "Evaluate: Choose Target…" (ADR
     0647), "Trace Calls", "Stop Tracing" and "Show Calls";
   - also in the editor's context menu.

   With no selection it evaluates the cursor's line without its indentation.
2. **The result is an anchored card** under the evaluated range (`deferred(anchored())`
   over the editor):
   - The header has a status icon, the target chip (a click opens the target picker),
     the time (a tooltip splits VM and round-trip time), a "masked" badge for secrets,
     and close.
   - The body is the value's first page, as rows that expand lazily through EVAL_VALUE
     (ADR 0648).
   - An error is shown as its title and message in the card, plus a squiggle on the
     failing range. A syntax error's line and column are mapped into the buffer;
     otherwise the whole evaluated range is marked.
   - Escape, a click on close, or any edit in that buffer dismisses it.
3. **Trace Calls** traces the innermost function at the cursor (or the clicked line):
   - It refuses macros and guards.
   - The arity is fixed when every clause agrees, else all arities.
   - It is offered from the context menu, the palette, and a "Trace Calls" button in the
     breakpoint editor (right-click a line number).
   - It stops by itself after 100 calls or 30 s (ADR 0642's bounds are the ceiling).
4. **The gutter mark** is an Activity icon on the function's head line, in the icons
   column:
   - accent while the trace runs, muted after it stops;
   - it takes the row ahead of test markers and diagnostics, but not ahead of a debug
     mark;
   - a click opens the popover: status, timing, the last five calls, Stop and Show Calls.

   The line-number column keeps toggling breakpoints.
5. **The Calls panel** is a bottom-dock tab, "Calls". It shows when it is active, when a
   trace runs, or when traces exist.
   - The toolbar has a chip per trace (up to 8 kept), the status and the reason it
     stopped, Stop, Trace Again and Clear.
   - The table is a `uniform_list`: #, Time (offset from the first call), Process,
     Arguments, Result (a return, or `class: kind`), Duration. A list costs the same
     with 1,000 rows as with 10.
   - A detail pane shows Called From (a link that opens the caller's file and line),
     the full arguments and the result.

## Alternatives considered
- **Ctrl+Enter.** Rejected: it shadows the editor's newline-above.
- **Alt+Enter.** Rejected: IntelliJ users read it as "show intentions", and a key that
  runs code in the app should not be one people press out of habit.
- **Alt+F8.** Rejected: on Linux desktops (GNOME, KDE) it resizes the window, and F-keys
  are the debugger's (F5 to F11).
- **The result at the end of the line** (Calva). Rejected: it clips structures and has no
  room to expand them. The card can grow into a tree.
- **A REPL-style output panel.** Rejected as the primary surface: the ticket asks for
  inline. The card's value stays one keypress from the expression.
- **Trace marks in the line-number column.** Rejected: that column's click is the
  breakpoint toggle, and the debugger's users rely on it.
- **A Calls tree** grouped by process. Deferred: a flat, time-ordered table answers "what
  happened during these requests" and stays a uniform list.

## Consequences
- `on_edits` gains one `EntityId` compare (the result's buffer); `edit.input` paired
  runs show no change (`docs/perf/c-20-eval-trace.md`).
- The design-token lint applies: widths and offsets are named constants.
