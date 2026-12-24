# 1165 — A long breakpoint location gives way from the middle of its path

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch O, under spec §13.0 · **Tickets:** hardening O (U-01 polish, from batches F and G) · **Related:** ADRs 0574, 1022

## Context
At 1280×720 the Breakpoints tab showed `lib/shop_web/controllers/product_controller.ex:7`
cut at the end: the line number, the part that tells breakpoints in one file apart, was
lost (`docs/demo/img/ho-breakpoints-before.png`). The location was `flex_none`, so it
pushed the function name out and overflowed the row.

## Decision
The location may shrink, and when it does it is cut in the middle (gpui's
`text_ellipsis_middle`): `lib/shop_web/controllers/pro…ontroller.ex:7`. The start of the
path and the file's end with the line stay. The function name takes what is left and
truncates at the end, as before. The row's tooltip still has the whole location.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Middle ellipsis on the location (chosen)** | gpui's own text truncation | The line number is always there | One field, one cut | — |
| B. Split folder and file name, cut the folder | Two text runs | Same | The cut sits at a folder boundary | More layout per row |
| C. File name only, path in the tooltip | — | Two `router.ex` files look alike | — | — |

## Evidence
`docs/demo/img/ho-breakpoints-{before,after}.png` (1280×720, dark). Checked in both themes
and both sizes.
