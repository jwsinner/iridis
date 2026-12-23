# 0774 — Focus and the mouse in groups: the focused group shows the accent; a press in another group focuses it without losing the click

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for B-08, under spec §13.0 · **Tickets:** B-08 · **Related:** ADRs 0453, 0771

## Context
The focused group must be clear at a glance (the polish bar names a focused-group
indicator). A click in another group must focus it, and a click or drag in it must place the
caret or select text as usual, but that group may be showing a mirror (ADR 0771), which has
to become the owner.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Swap at mouse down, then let the press through | — | — | — | the press lands on an entity that just moved groups: lost click, broken drag selection |
| B. Mirror takes a left press and drag as itself (it is an ordinary read-only editor), and the swap happens at mouse up, deferred; other buttons swap first and place the caret by hit test | — | `press_unfocused`, `settle_pending` | clicks and drag selections behave as in the focused group | none found |

## Decision
B. If the group shows its owner already, it simply takes focus at mouse down. Right click
focuses with the caret at the click, so the context menu acts there.

Focus indicator: the active tab's accent underline (U-01's tab style, ADR 0453) is drawn
in the focused group only; other groups' active tabs keep the editor background with muted
text and icon. Unfocused groups show the file's path in a plain crumb row of the same
height, so nothing shifts when focus moves.

## Reasoning
3. UI polish: matches IntelliJ (one highlighted tab across splits) and keeps clicks exact.

## Consequences
- The breadcrumbs entity (symbols, Expert) follows the focused group only.
