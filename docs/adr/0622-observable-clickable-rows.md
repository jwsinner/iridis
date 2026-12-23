# 0622 — Clickable rows and cards get an accessibility role and `.test_support()`; TEST RESULTS opened with nothing selected shows the first failing test

**Status:** accepted
**Date:** 2026-12-19 · **Decided by:** implementing agent for F-03a, under spec §13.0 · **Tickets:** F-03a · **Related:** ADRs 0620, 0621, 0453

## Context
Journeys click what a user clicks. The gpui-kit driver only sees elements that call
`.test_support()`. Several clickable elements are plain `div().id(..).on_click(..)` with
no role or label, so they were invisible to the driver and to assistive technology:

- the New Project template cards;
- the failure location and the stack frames;
- the hex search rows;
- the generator kind tiles;
- the Runtime view's tabs, process rows, inspector rows and its compact outline buttons.

Separately, the failure-cockpit journey (W2) found that TEST RESULTS opened from the
palette after a failing run shows "Select a test in the TESTS view to see its latest
result." The failure is one more click away, in another view.

## Research
- **AccessKit roles.** GPUI's `div` has `.role(Role::X)`, `.aria_label(..)` and
  `.aria_selected(..)`. Screen readers on macOS and Windows read them.
- **gpui-kit `TestSupportExt::test_support()`.** Without the `test-support` feature it
  returns the element unchanged, at no cost in release builds. It must be the last call,
  because it returns a wrapper that implements only `Element`.
- **VS Code's Test Results view** shows the most recent failure when it opens after a
  run. **IntelliJ's** test runner selects the first failed test when a run ends.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Give clickable rows a role (Link, ListItem, Row, TreeItem, RadioButton, Tab, Button) and a label, end the chain with `.test_support()`; TEST RESULTS with no selection shows the first failing test** | No cost in release; one catalog scan when the panel opens | Journeys click by id like a user | Screen readers announce the rows; W2 lands on the failure | None |
| B. Click by coordinates from screenshots | — | Breaks with layout changes | — | — |
| C. Replace the rows with gpui-kit Buttons | — | — | Restyles dense rows | Larger change for no user gain |

## Decision
- **A.**
- **Roles added:**
  - New Project template cards and generator tiles: RadioButton, labelled with the title;
  - the failure location: Link, labelled `file:line`;
  - stack frames that open source: Link;
  - hex rows: ListItem, labelled with the package name;
  - project search rows: ListItem;
  - Runtime tree rows: TreeItem;
  - process rows: Row;
  - inspector rows: TreeItem;
  - Runtime tabs: Tab, with `aria_selected`;
  - Runtime outline buttons (`runtime_ui::view::button`): Button, labelled. The helper
    now returns `AnyElement`.
- `ResultsPanel::show_first_failure` runs on Show Test Results. With nothing selected it
  shows the first failing node. A test the user picked stays shown.

## Consequences
- Search rows and the Runtime tree rows have a role but no `.test_support()`. Their
  builder chains end in several arms, and no journey needs them yet.
- New clickable rows should follow this pattern.

## How to overrule
Remove the `.role`/`.test_support()` calls (the journeys then cannot click those
elements). Drop the `show_first_failure` call in the `ShowTestResults` handler in
`workspace.rs`.
