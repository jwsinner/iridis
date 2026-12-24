# 1168 — The Keys sheet with no view focused is "Keyboard Shortcuts"

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch O, under spec §13.0 · **Tickets:** hardening O (U-01 polish, from batches F and G) · **Related:** ADRs 0700, 1022, 1044

## Context
With no panel or editor focused (a folder just opened, no tab), the Keys sheet said
"Keys for Workspace". "Workspace" is the window's key context, a name no user sees
anywhere (`docs/demo/img/ho-keys-sheet-before.png`).

## Decision
When no view has the keyboard, the sheet is titled **Keyboard Shortcuts**, and its one
section, Everywhere, says: "These keys work everywhere. Click a panel or the editor,
then open this sheet again for its own keys." With a view focused, the sheet stays
"Keys for <view>". The alpha journey accepts either title where the Tests view may not
name itself.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. "Keyboard Shortcuts" with a note (chosen)** | — | Says what the list is and how to get more | Plain words | — |
| B. "Keys for This Window" | — | Vague | — | — |
| C. "Keys for Everywhere" | — | — | Not English | — |

## Tests
- `crates/ide-ui/src/learn_ui/keys.rs::tests::with_no_view_focused_the_sheet_is_keyboard_shortcuts`
  checks the title, the empty stack and that the editor still gets "Keys for Editor".
- `docs/demo/img/ho-keys-sheet-{before,after}.png` (1280×720, dark).
