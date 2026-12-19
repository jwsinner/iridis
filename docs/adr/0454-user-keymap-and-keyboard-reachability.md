# 0454 — User keymap file, per-OS defaults, and a test that every action is reachable by keyboard

**Status:** accepted
**Date:** 2026-12-18 · **Decided by:** implementing agent for U-01/B-07, under spec §13.0 · **Tickets:** B-07

## Context
Defaults already follow the OS (`secondary-` is Cmd on macOS, Ctrl elsewhere; ADR 0372 for
the macOS exceptions). B-07 asks for user rebinding and for every command to be reachable
by keyboard, with a test.

GPUI 0.3 can add bindings (`bind_keys`) and clear all of them (`clear_key_bindings`), but
not remove one. Bindings added later win. `NoAction` disables a key in a context.
gpui-kit's components (text input, menus, lists, dialogs) bind their own keys in their
`init`, which Iridis cannot re-run.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `keymap.txt` (`<keys> <action> [context]`, `none` to unbind), read once at startup after every default; palette labels from the live keymap for actions it touches** | One failed `open` when there is no file (the common case) | Same plain format as settings and session files; no JSON | Shortcuts shown are the ones that work | Changes apply at the next launch |
| B. Live reload by clearing and rebinding | — | Changes apply on save | — | Drops gpui-kit's bindings (text editing breaks) unless we duplicate them all |
| C. JSON keymap like VS Code/Zed | serde_json already a dep | Familiar to some | — | More syntax to get wrong; schema to maintain |

## Decision
Option A.

- File `keymap.txt` in the app-data directory, header `iridis-keymap 1`, then lines
  `<keys> <action> [context]`. Keys in GPUI notation (`ctrl-`, `alt-`, `shift-`, `cmd-`,
  `secondary-`), chords separated by spaces. The action is an Iridis action name
  (`QuickOpen`) or a full name (`picker::Confirm`); `none` unbinds. The context defaults to
  `Workspace`. `#` starts a comment. Bad lines are logged and skipped; the rest apply.
- `Open Keymap File` creates it with the format and the list of every action, and opens it.
  Saving it reports the first bad line, or that it applies at the next start.
- The palette's shortcut column shows the built-in label unless the keymap touches that
  action (or unbinds anything), in which case it shows the keymap's highest-precedence
  binding for it (⇧⌘P style on macOS, Ctrl+Shift+P elsewhere).
- New default bindings: Zoom In/Out/Reset (secondary `=`/`+`, `-`, `0`), Open Settings
  File (secondary `,`).
- **Tests:** `every_action_is_reachable_by_keyboard` walks GPUI's registry of all actions
  and fails for any `iridis::` action that has neither a default binding nor a palette
  entry (the palette itself is bound); the macOS application-menu actions are the only
  exemption. `palette_shortcuts_are_the_default_bindings` checks that each shortcut the
  palette shows is a default binding of those keys to that action (or to the editor
  action it forwards to). Keymap parsing, label formatting and the template are tested.
- **Visible focus:** gpui-kit's controls draw a focus ring; the trees draw the focused
  selection in the accent tint and the unfocused one grey; the palette's selected row is
  the accent tint.

## Consequences
- Rebinding works without a rebuild; removing a line needs a restart. If GPUI gains
  binding removal, live reload becomes a small change.
