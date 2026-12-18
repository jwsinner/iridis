# 0444 — Confirm steps keep their primary action in a footer that does not scroll (package view and remove view)

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-15, under spec §13.0 · **Tickets:** C-15, U-01 (partial)

## Context
On the first macOS run the founder did not see **Add Dependency**. It was there, but it
appeared only after Preview Change, below a 220 px diff, at the bottom of a scrolling body.
At the default window height it was below the fold. U-01 states the rule: "Primary actions
must be visible without scrolling, for example in a sticky footer. Apply the same rule to
every view with a confirm step". C-15 adds a new confirm step (Remove) and asks for the
rule there.

## Research
- **macOS HIG (sheets, panels):** the default button and Cancel sit at the bottom-right of
  the sheet, always visible. Content scrolls above them.
- **IntelliJ New UI** dialogs and tool-window confirmations (Commit, Settings) use a
  footer bar with a top border and the primary button. **Xcode**'s "Add Package" sheet has
  the same footer.
- **The add flow's steps.** Before preview the action is Preview Change. After preview it
  is Add Dependency or Trust…. While applying it is a spinner with Cancel. Exactly one
  primary action per state, which fits a footer.

## Alternatives
| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other |
|---|---|---|---|---|
| A. Scroll the body to the button after Preview | None | A scroll handle and timing | The view jumps, and the form scrolls out of sight | Fragile at small window sizes |
| B. Put the buttons above the diff | None | Small | The decision comes before seeing what it does | |
| **C. A `flex_none` footer under the scrolling body (`border_t`, background), holding the state's primary action, Cancel and a one-line note** | None (same elements) | One `render_footer` per view | Matches HIG/IntelliJ; the action is always in the same place | |

## Decision
Option C for the package view and the new remove view, in the current visual style. Colours
and spacing are not restyled here: U-01 and B-07 own the look.
- **Package view (`hex_ui/detail.rs`).** The footer shows one of three states:
  - before a plan: **Preview Change**, with the reason when it is unavailable;
  - after preview: **Add Dependency** (or "Trust this folder to add dependencies"), Cancel,
    and "mix deps.get in <root> runs next, through the job queue; compiling stays a
    separate step";
  - while applying: a spinner, the step text and Cancel.

  The diff gets a "CHANGE TO MIX.EXS" label, like the remove view.
- **Remove view:** see ADR 0443.
- The footer is shown once the package has loaded. While loading, or on a load error, the
  body's own Retry is the only action.

## Consequences
- The founder's "button not visible" case is fixed for adding and removing. The
  screenshots are `docs/demo/img/hex-add-footer.png` and `hex-remove-confirm.png`.
- The fetch panel, toolchain install and search-and-replace views were not changed here.
  U-01 still has to check them against the same rule.
