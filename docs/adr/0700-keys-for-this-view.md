# 0700 — Keys for This View: a sheet built from the live keymap, with a provider hook for Vim mode

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for N-01, under spec §13.0 · **Tickets:** N-01 · **Related:** ADRs 0454, 0634; V-01 (Vim mode) implements the hook

## Context
The ticket asks for a "Keys for this view" sheet, opened with `?`, for the Vim and the
default keymaps. V-01 (Vim mode) is in progress in parallel, and its files must not be
touched here.

## Research
- `Window::context_stack()` gives the focused element's key contexts.
- `KeyBindingContextPredicate::depth_of` says how deep a binding's context matches,
  which is how GPUI picks the winning binding for a keystroke.
- `?` as a binding matches Shift+/ through the keystroke's `key_char` on every OS.

## Decision
1. **Opening it.**
   - `KeysForThisView` is bound to `?` in `Workspace && !Input && !Terminal`, so it is
     never typed into a text field, the terminal or a picker.
   - It is also bound to Ctrl/Cmd+K Ctrl/Cmd+S (VS Code's chord) in the workspace, and is
     in the palette.
   - From the palette, the picker's contexts are dropped, so the sheet describes the view
     underneath.
2. **Rows from data.**
   - For each keystroke sequence, the winning binding for the focused contexts is used:
     the deepest match, then the last added, so user keymap lines win. `NoAction` and
     `Unbind` remove a row.
   - Rows are named from the palette's `COMMANDS`, and otherwise from the action name
     ("Move to start of line").
   - Rows sharing a label are merged ("Ctrl+Shift+P or F1").
   - Plain movement and editing keys are left out: arrows, Home/End, PgUp/PgDn,
     Backspace, Delete, Enter, Tab and Space, alone or with Shift.
   - The sections are the focused view's keys ("Files", "Editor", "Terminal" …), then
     "Everywhere".
3. **The hook for V-01.**
   - `crate::learn_ui::keys::register(cx, Rc<dyn KeysProvider>)` adds a provider.
   - `KeysProvider::sections(&self, contexts: &[KeyContext], cx: &App) -> Vec<KeySection>`
     is asked when the sheet opens. Its sections (`{title, note, rows: [{keys, label}]}`)
     come first, in registration order.
   - Vim mode registers one provider at startup. It returns, for example,
     "Vim: Normal mode" with `gd`, `gr`, `K`, `[d` and the space leader when the
     focused editor is in Vim mode, and nothing otherwise.
   - If Vim's keys are also GPUI bindings under a `vim_mode == normal` context, they show
     in the view's section without a provider. A provider is for keys that are not in
     the keymap, or that need explaining.

## Alternatives considered
- **A hand-written list per view.** Rejected: it drifts from the keymap, and the user
  keymap would not show.
- **`?` everywhere.** Rejected: it would take the character from text fields. In Vim
  normal mode `?` is search backward; the editor's `Input` context excludes it here.
- **GPUI's `available_actions`.** Rejected: it lists actions, not keys, and includes
  actions with no binding.
