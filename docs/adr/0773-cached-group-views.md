# 0773 — Each group is a cached view entity: typing repaints the focused group only

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for B-08, under spec §13.0 · **Tickets:** B-08 · **Related:** ADRs 0770, 0784

## Context
Budgets: `edit.input` unchanged with 1 and 3 groups; inactive groups must not re-render on
keystrokes in the focused group; no per-frame work in inactive views. GPUI re-renders a
view whose entity notified, and its ancestors; a notified `EditorState` re-renders the
`Editors` view that contains it.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Render all groups inside `Editors::render` | every keystroke rebuilds every group's tab strip, crumbs and editor element | simplest | — | `edit.input` grows with the number of groups |
| B. One `GroupView` entity per group, drawn with `AnyView::cached(size_full)`; it renders by calling back into `Editors` for its group; it observes `Editors`, so tab, dirty and layout changes repaint every group | a keystroke notifies the owner state, which is under the focused group's view only; the other groups' cached paint is reused | one indirection (`render_group`) | — | a stale group if a change does not notify `Editors` (all tab changes do) |

## Decision
B. A keystroke marks the focused `GroupView` and its ancestors dirty; the frame reuses the
other groups' last paint. While a tab is dragged, the drop zones need every group to
redraw, so a drag refreshes the window (no caching) until it ends.

The perf driver counts renders of unfocused groups while typing
(`inactive_group_renders`, ADR 0784). With different files in the other groups it is 2 in
200 keystrokes: one repaint of each other group on the first keystroke, when the file turns
dirty and `Editors` notifies (the tab strips show unsaved marks). With the same file in all
three, each mirror repaints because its text changed (that is the point of a mirror).

**Caret timers.** The first measurement gave 40: each unfocused group repainted every
500 ms. Its editor's caret was still blinking. gpui-kit's `EditorState::focus` starts the
blink timer at once, and only GPUI's blur event stops it. GPUI sends no blur when the
editor was focused and then left within one update (restoring groups, moving a tab to a new
group), or while the window is inactive (always the case under Xvfb, which has no window
manager). On main this leak was invisible: a tab that is not shown is not drawn. With
groups, the leaked timer repaints a visible group forever. The fix is `editor::focus_editor`
(used by `make_active` and `focus_active`). It moves focus with the focus handle alone, and
at the end of the update starts the caret only if the window is active and the editor still
has focus. GPUI's own focus event starts the caret when an inactive window becomes active.

## Reasoning
1. Performance: typing costs one group, however many are open.
2. Developer experience: the group's render is ordinary code in `editor/split.rs`.
3. UI polish: no difference.

## Consequences
- Anything that changes how an unfocused group looks must notify `Editors` (or the group).
- Events that notify `Editors` (opening or closing a file, a tab turning dirty, new
  diagnostics) repaint every group once. That is not per keystroke. A per-group key (repaint
  an unfocused group only when its tabs change) was considered and left out: mirrors read
  the owner's gutter (diagnostics, test and breakpoint icons) and repaint through this
  notification, so a key would need every gutter change to notify each mirror as well.
- Code that focuses an editor goes through `focus_editor`, not `EditorState::focus`.
  `set_cursor_position` also focuses, so it is only called on the active editor.
