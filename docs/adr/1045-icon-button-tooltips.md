# 1045 — Every icon-only control has a tooltip, with its key when it has one

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch F, under spec §13.0 · **Tickets:** hardening F, U-01 · **Related:** design rule 6 (`docs/design/README.md`), ADRs 0454 (keys), 1022 (wording)

## Context
An audit of every icon-only control in `crates/ide-ui` covered `ui::icon_button`,
`git_ui::row_button`, gpui-kit `Button`s with an icon and no label, and clickable `div`s
whose only child is an icon or a glyph. It found:
- seven with no tooltip: the diff view's close, an editor tab's close and a pinned tab's
  pin, a terminal tab's "×", a run configuration's environment row "×", the console's
  per-entry copy, and the Tests tree's disclosure chevrons;
- four whose key exists but is not named: the Changes rows' Open (Enter), Discard
  (Delete), and Stage or Unstage (Space).

Every other icon-only control already had a tooltip, and the keys were named where they
exist (the toolbar, the debugger toolbar, the navigator icons, the close buttons with
Escape).

Conventions:
- **Apple HIG:** a toolbar item with no label needs a help tag.
- **IntelliJ:** every action button's tooltip names the action and its shortcut.
- **VS Code:** every icon action has a title, with its keybinding when it has one ("Close
  (Ctrl+W)").
- **Zed:** the same, with the binding drawn as key chips.
- Disclosure triangles in trees have no tooltip on any of these platforms.

## Alternatives

| Option | Developer experience | Risk |
|---|---|---|
| **A. Add the missing tooltips and the missing keys, using the wording style (command names in Title Case, explanations in sentence case); exclude tree disclosure chevrons** | every icon says what it does on hover; keys are learnt where they are used | a tooltip closure per tab and per console row, built when shown |
| B. A lint that fails on an icon-only control without a tooltip | catches new ones | the patterns vary (div + Icon, glyph "×"); false positives |
| C. Labels instead of icons | no hover needed | wider chrome; the tab strip and rows have no room |

## Decision
A.
- Diff view close: "Close (Escape)". Editor tab close: "Close Tab (Ctrl+W)", or ⌘W on
  macOS. A pinned tab's pin: "Unpin Tab". Terminal tab: "Close Terminal". Environment
  row: "Remove the variable". Console entry: "Copy the entry".
- Changes rows: "Open File (Enter)", "Discard Changes… (Delete)", "Stage (Space)", "Unstage
  (Space)". These keys act on the selected row in the Changes list.
- Tree disclosure chevrons (Tests, Files, Application) stay without a tooltip.
- Tooltip text is built when the tooltip opens (`shortcut_label` inside the closure), so
  frames that redraw the tab strip while typing build no strings.

## How to overrule
Remove the `.tooltip(…)` calls added in `diff_view.rs`, `editor/split.rs`,
`terminal/panel.rs`, `terminal/run_ui.rs` and `readable/mod.rs`.
