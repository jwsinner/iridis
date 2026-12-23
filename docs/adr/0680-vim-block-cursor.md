# 0680 — Normal mode shows a block cursor drawn as a filled range decoration

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for V-01, under spec §13.0 · **Tickets:** V-01 · **Related:** ADRs 0670, 0682

## Context
V-01: the cursor shape shows the mode. gpui-kit's editor draws a bar caret and has no
caret-shape option; patching the dependency is out of scope.

## Decision
In normal, visual and replace mode the adapter keeps one range decoration
(`RangeDecorationStyle::Fill`, the accent at 45% opacity) over the character after the
caret; insert mode clears it, so the editor's bar shows. Search matches use a second
decoration collection (warning tint), drawn for the visible lines ± 60.

## Alternatives considered
- **Patch gpui-kit for caret shapes.** Rejected: a fork of a dependency for one visual.
- **An overlay element positioned from layout.** Needs layout positions the editor does not
  expose.

## Consequences
- The bar caret still blinks inside the block; readable, and the badge names the mode.
