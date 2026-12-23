# 0675 — `ie`/`ae` and `%` on do…end take the block from the tree-sitter node the editor already has (ide-index `do_blocks_at`)

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for V-01, under spec §13.0 · **Tickets:** V-01 · **Related:** ADRs 0431, 0670

## Context
V-01: "`ie`/`ae` take the tree-sitter node, so `dae` deletes a `def…end`." The editor keeps
a `DocParse` per Elixir tab (ide-index's `ParsedFile`, updated synchronously on edits).
Keyword scans get `do:` one-liners, `fn … end`, strings and heredocs wrong.

## Decision
1. **ide-index** gains `ParsedFile::do_blocks_at(byte, &mut Vec<DoBlock>)`: the enclosing
   `call` nodes with a `do_block` child and `anonymous_function` nodes, innermost first,
   each as `DoBlock { outer, inner }` (outer: the call's start to after `end`; inner: the
   lines between `do` and `end`). It walks ancestors only: O(depth).
2. **`vim/syntax.rs`** wraps the tab's parse as the engine's `Syntax`, used only when the
   parse is whole (not the first-screen partial parse) and the tree's text equals the
   editor's rope (checked lazily, once per key).
3. **`ae`** is the outer range (linewise when it spans whole lines); **`ie`** the inner
   lines; a count picks an enclosing block (`2ae`), and repeating extends outward in
   visual mode.
4. **Fallback**: a keyword scan (`do`/`fn` … `end`, with strings and comments skipped)
   for other files and while no current tree exists.

## Alternatives considered
- **Keyword scan only.** Rejected by the ticket; wrong on heredocs and `do:`.
- **A Tree-sitter query in the engine.** The engine stays free of tree-sitter; ide-index
  owns the grammar and already has the parse.

## Consequences
- ide-index (a hot crate) gets one small function and a test; `check-hot` passes.
- `dae` on a `def` line deletes the whole function, `cie` empties its body.
