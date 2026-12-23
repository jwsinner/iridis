# 0771 — One file in two groups: one owner editor with the undo history, read-only mirror views that follow it, swapped on focus

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for B-08, under spec §13.0 · **Tickets:** B-08 · **Related:** ADRs 0001, 0772, 0774

## Context
The same file can be open in two groups; each view has its own cursor and scroll, the text is
shared and there is one undo history. An Iridis tab is a `Tab` holding one gpui-kit
`EditorState` (the text, the selections, the undo manager, the highlighter, the gutter and
range decorations, LSP providers, the Vim adapter's target). `EditorState` owns its text:
two `Editor` elements cannot show one state (the element keeps per-state layout caches), and
there is no shared-rope editor in gpui-kit.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Two independent states, each mirroring the other's edits | every edit applied twice, both ways | each view records undo: two histories; undo in one view would replay as an edit in the other | — | divergent undo; echo loops |
| B. One state drawn twice | none extra | — | — | the element's layout state is per entity: two sizes fight; cursor and scroll cannot differ |
| C. A "focused twin": every feature asks for the active view's state | — | ~100 call sites use `tabs[i].state` (LSP, Vim, gutter, decorations, refactors, debugger): each would need the right view | — | high regression risk |
| D. One **owner** state per file (undo, decorations, providers, highlighter that edits the parse) and **read-only mirrors** in other groups that take each owner edit; the focused group always shows the owner (focus swaps cursor, scroll and folds between the two) | an edit costs one silent replace per mirror; no mirror without a split | every existing feature keeps using `tabs[active].state` unchanged | each view keeps its own cursor, scroll and folds | the swap must be exact (tested by the perf run's checks, ADR 0772) |

## Decision
D.
- A mirror is an `EditorState` with the file's language, `readonly`, the follower
  highlighter (`syntax::follower_factory`: it reads the shared parse and never edits it), the
  owner's fold candidates, and the owner's line-decoration provider (`Rc<DiagGutter>`:
  diagnostic, test and breakpoint gutter icons) plus a copy of the git change bars. Inline
  squiggles and bracket frames are drawn in the owner only.
- An owner edit (`InputEditsEvent`) is replayed into each mirror in order:
  `set_selected_range(start..old_end)` then `replace(text)`. The mirror is read-only, so the
  replace goes through the editor's edits-allowed path and records no undo. The mirror's own
  selections are mapped through the edit; its scroll keeps the same lines in view (an edit
  above the viewport shifts it by the lines added or removed).
- Focusing a group whose tab is a mirror swaps the two views' selections, scroll and folds,
  and swaps the two entities between the groups' tabs. The owner moves into the focused
  group, so typing, undo, Vim, completion, the debugger gutter and refactors all run where
  the user is. The swap is invisible: both views show exactly what they showed.
- Closing a view of a file with other views closes only that view. If it was the owner, the
  remaining view that is on screen takes over (its view state moves into the owner).

## Reasoning
1. Performance: no work at all without a split; with a split, one replace per mirror per
   edit, on the UI thread, measured in ADR 0784.
2. Developer experience: no feature had to learn about views.
3. UI polish: the views are independent, as in IntelliJ and VS Code.

## Consequences
- A mouse press in a mirror must make the swap before or after the press, never during it
  (ADR 0774).
- Hover and completion popups show only in the focused group (the owner), which is where
  the keyboard is.
