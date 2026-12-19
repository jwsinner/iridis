# 0590 — Completions: Tab and Enter both insert (configurable), and multi-line completions take the line's indent

**Status:** accepted
**Date:** 2026-12-19 · **Decided by:** lead, under spec §13.0 · **Tickets:** C-21 (founder report)

## Context
The founder reported two things about completion:

1. They reach for Tab to insert the selected completion, but only Enter does. They asked
   for the key to be configurable.
2. When a completion expands to several lines (`def … do` / `end`), the `end` lands at
   column 0 instead of under the line that holds the `do`.

Both come from the editor component. gpui-kit's editor sends Enter, Escape and Up/Down to
an open completion menu (`handle_action_for_context_menu`), while Tab is bound to
`IndentInline`, which never asks the menu. The component has no setting for the accept
key. Expert's snippets are written from column 0 (`do\n  $0\nend`). The component inserts
completion text verbatim (ADR 0244), so nothing indents the continuation lines.

## Decision
**Accept keys.** A setting `editor.completion_accept both|tab|enter` in settings.txt
(ADR 0274) chooses the keys. The default is **both**.

- **Tab** with the menu open, when Tab accepts: the editor area catches `IndentInline` in
  the capture phase, before the editor sees it. It hands the menu a primary `Enter`
  through the component's public `route_overlay_action`. That is the same path Enter
  takes, so the menu closes and the snippet placeholder is selected exactly as before.
  With no menu open, Tab indents as it always did.
- **Enter** with the menu open, when only Tab accepts: the menu closes
  (`dismiss_lsp_overlays`) and Enter goes on to start a new line.

The choice lives on `Editors` and is read from disk once, at startup, off the UI thread.
A key press reads no file. Three palette commands set it and save it: "Completion: Accept
with Tab or Enter", "… Tab Only" and "… Enter Only".

**Indentation.** The completion provider indents a multi-line completion like the line
it goes into, before the editor gets it. This is LSP's `insertTextMode:
adjustIndentation`:

- Each line after the first is prefixed with the current line's leading whitespace.
- In a snippet, each leading `\t` on those lines becomes one Elixir indent (two spaces).
- Lines that were empty stay empty, so no trailing whitespace is added, unless the cursor
  goes on that line.
- The placeholder selection moves with its text.

The indent is computed once per menu response, not once per item.

## Alternatives
- **Enter only, as now:** the founder's report says this is wrong for them.
- **Tab only by default:** IntelliJ, VS Code and Zed all accept with both keys by
  default, so a user coming from any of them expects Enter to work too. Both keys work
  out of the box, and the setting turns either one off.
- **Rebind Tab to Enter in the key map** (`"tab" → input::Enter` in `Input mode=editor`):
  Tab would then always behave as Enter and could no longer indent. The component has no
  key-context predicate for "menu open" to limit the binding.
- **Fork the component's completion menu** to accept Tab: no fork (as in ADR 0433). The
  capture-phase shim uses only public API.
- **Re-indent after insertion** (watch the edit, then rewrite its lines): that is a
  second edit and a second undo step, and the text would flicker. Re-indenting the text
  before it is inserted is a single edit.
- **Use `insertTextMode` from the server:** Expert does not send it. The LSP default is
  `asIs`, but editors re-indent snippets anyway (VS Code always does). Re-indenting only
  when the server asks would leave the bug in place.

## Consequences
- Tab inserts the completion by default. Users who prefer IntelliJ's Enter-only habit can
  pick "Accept with Enter Only".
- Later tab stops are still not navigable (ADR 0244). That needs a snippet session, which
  the component does not have.
- Expert's indentation is assumed to be two spaces. Elixir and HEEx are the only
  languages served.
