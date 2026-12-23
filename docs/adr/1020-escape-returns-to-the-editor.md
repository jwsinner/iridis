# 1020 — Escape in a sidebar or dock panel returns the keyboard to the editor

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch E, under spec §13.0 · **Tickets:** hardening E, V-01 · **Related:** ADRs 0711 (hardening window), 0670 and 0671 (Vim mode and its key interception)

## Context
At 1440×900, Escape in the Search field, the Problems list, the outline filter or a dock
panel did nothing visible: the keyboard stayed in the panel, so the next `j` or `dd`
went into a text field. A Neovim user, one of the alpha testers, expects Escape to take
them back to the buffer. The only way back was the mouse.

Conventions:
- **IntelliJ:** Escape in any tool window returns focus to the editor. This is the
  documented way back. Shift+Escape also hides the window.
- **VS Code:** no Escape binding. *View: Focus Active Editor Group* (Ctrl+1) is the way.
- **Zed:** Escape closes a panel's menus and filters; returning to the editor is a
  separate *Focus* or *Toggle* dock action.
- **Xcode:** "Move Focus to Editor" is a menu item with its own shortcut.

## Alternatives

| Option | Developer experience | Risk |
|---|---|---|
| **A. Escape binds `FocusEditor` in the `Navigator` and `Dock` contexts (not the Terminal), after a field's own Escape has had its turn** | IntelliJ's rule: one key, every panel | a panel that needs Escape for itself must handle it first (fields clear on the first Escape, menus close) |
| B. A separate shortcut only (VS Code's Ctrl+1) | no key conflicts | Vim users do not discover it; the bug stays as it is |
| C. Escape hides the panel too (IntelliJ's Shift+Escape) | fewer panels open | loses the panel's state; more than asked |

## Decision
A.
- Escape is bound to the new `FocusEditor` action in the `Navigator` context and in
  `Dock && !Terminal`. The terminal keeps Escape for the shell and for Vim inside it.
- Input fields keep their own first Escape: clear, or close a completion menu. The
  outline filter clears first, then passes the next Escape on.
- `FocusEditor` focuses the editor area's open view: the active editor, or a full-area
  view such as Runtime or Routes.
- It is also in the palette as *Focus Editor* (Esc).

Bindings resolve before key-down listeners, so the dialogs and sheets that close on
Escape (Generate, New Project, Refactor) are unchanged: they sit in the editor area, not
in these contexts. Cost: one context entry per panel render, nothing per keystroke.

## How to overrule
Remove the two `escape` bindings in `actions.rs`, or unbind them in `keymap.txt`:
`escape none Dock`.
