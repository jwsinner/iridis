# 0874 — Pairs and lists take their first element's line; conditions, elements and filters on their own lines are wrapped

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for DBG-06, under spec §13.0 · **Tickets:** DBG-06 · **Related:** ADRs 0870, 0872

## Context
- A pair `{x, y}` and a list `[a, b]` have no metadata in Elixir's AST; `elixir_erl` gives
  them the annotation its caller passed down. A function ending in `{x, y}` on line 48 had
  the `def`'s `do` position (line 44): 48 was not breakable and 44 got a stray stop. Tuples
  of other sizes (`{:{}, Meta, …}`) have their own position.
- `sys_coverage` puts a `debug_line` before body expressions and non-atomic call
  arguments, not before a `case`'s subject, a tuple or map element, or a list element:
  `cond`'s conditions (nested `case`s), a comprehension's filter, an element on its own
  line got none.
- A comprehension's body is the head of a cons in a lifted `fn` (`[Body | Acc]`).
- Found on the way: `iridis_dbg_table:max_line/2` walked annotations, so a `{Line,
  Column}`'s column counted as a line and widened function extents (fixed here, ADR 0879).

## Decision
- **Pairs and lists**: when the annotation's line is before the first element's (or is 0
  or the parent's), the annotation takes the first element's position (inherited
  annotations of literal elements do not count). Other tuples only when their annotation
  is 0 or the parent's.
- **Wrapping**: a non-atomic `case` subject, tuple element, list head or map value that
  starts on a later line than its construct becomes a one-expression block: the block's
  body gets its `debug_line`; it compiles to the same code.
- The comprehension's body (the cons head) and filter (a generated `case`'s subject) get
  their lines this way.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Move inherited annotations, wrap later-line parts (chosen)** | Nothing at run time | `{x, y}` last lines, `cond` conditions, comprehension bodies and filters breakable | — | A multi-line pair stops on its first element's line, not on `{` (no position exists for `{`) |
| B. Only body expressions | — | The listed gaps stay | — | — |

## Consequences
- values_elixir's comprehension case now stops on its body line (89) in the lifted `fn`,
  once per element that passed the filter (it moved to 92 before).

## How to overrule
Return the expression unchanged from `fix_anno/5` and `wrap/4`.
