# 0783 — Not landed in B-08: relative line numbers and zen mode

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for B-08, under spec §13.0 · **Tickets:** B-08 · **Related:** ADRs 0778

## Context
Stretch goals: relative line numbers, soft wrap, zen mode. Soft wrap landed (ADR 0778).

## Relative line numbers
gpui-kit's line-number column draws absolute numbers; its renderer is `doc(hidden)` and
does not know the cursor row. Drawing relative numbers would mean a custom gutter column
repainted on every cursor move (a per-frame cost on the hot path) or a gpui-kit change.
Deferred; the LazyVim import names it ("Iridis has no relative line numbers yet").

## Zen mode
Hiding the navigator, status bar and docks and maximising the focused group touches the
workspace chrome (other lanes' files) and needs its own polish pass. Deferred; the import
keeps "Iridis has no zen or zoom mode yet".
