# 0422 — Application view filter and keyboard: substring filter over module names and `name/arity` (with `Module.fun` splitting), parents of matches shown; arrows, Enter, Ctrl/Cmd+F, Escape

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-03, under spec §13.0 · **Tickets:** C-03 (filtering, keyboard navigation), B-07 ("every command is reachable by keyboard")

## Context
C-03 asks for virtualized rows, filtering and keyboard navigation in the Application
view. The view already rendered with `uniform_list` (only visible rows are built). A
phoenix-with-deps project has ~1,100 modules and ~6,000 functions in the view. Ctrl+T
already offers fuzzy symbol search over project and `deps/` (ADR 0352); the view's filter
is for narrowing the tree in place.

## Alternatives
- **Fuzzy matching (ide-search, as Ctrl+T).** Ranked results do not fit a tree whose order
  is apps, then groups, then names; a subsequence match on thousands of short names would
  show most modules for a three-letter query. Rejected for the tree; Ctrl+T keeps it.
- **Filter off the UI thread.** A substring test over every module and function name is
  ~7,000 short `str::contains` calls, well under a millisecond, on lower-case copies built
  with the model. Not worth a task and a stale-result path. Rejected.
- **Case-insensitive substring over names, with `Module.fun` splitting (chosen).**

## Decision
- **Filter.** A text field under the header ("Filter modules and functions"). The query is
  trimmed and lower-cased. A module shows when its name contains it; a function when its
  `name/arity` label contains it, or, for a query with a `.`, when its module's name
  contains the part before the last `.` and its label the part after it (`acc.dep` finds
  `SampleBank.Account.deposit/2`). Apps and Modules/Tests groups with matches are open
  while filtering. A module that matches through functions shows only those (unless the
  user expanded it); one that matches by name follows its own expansion. "No matches"
  replaces the list when nothing matches. The lower-case names are one string built with
  the model (`BrowserModel::hay`), so filtering allocates only the row list it refills.
- **Keys** (context `AppBrowser`): Up/Down move the selection; Right opens the selected
  entry or moves to its first child; Left closes it or moves to its parent; Enter opens
  the source (or opens and closes an app or group); Ctrl+F (Cmd+F on macOS) focuses the
  filter; Escape clears it and returns to the list. In the filter, Down moves into the
  list and Enter selects the first module or function. Ctrl+Shift+A (Show Application
  View) now also focuses the list. The selected row has the focus ring when the list has
  focus.
- **Clicks** keep their meaning: a click opens or closes the entry and opens its source.
- **Selection and expansion survive model swaps**: expansion is kept by app directory,
  module name and (module, label); the selection by the same keys.

## Consequences
- No per-keystroke work beyond one pass over the names and the visible row list.
- The filter does not search clause heads or `deps/`; Ctrl+T covers `deps/`.
