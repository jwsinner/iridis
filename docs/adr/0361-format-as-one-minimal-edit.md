# 0361 — A formatter's result applied as one minimal, undoable edit; Format Selection by hunks; the highlighter reparses only the changed regions

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-07, under spec §13.0 · **Tickets:** C-07

## Context
Both formatters (ADR 0360) yield the whole formatted text (Expert's whole-line edits are
spliced into it on the session thread, `ide_lsp::apply_formatting`). Replacing the buffer
with it would put every cursor at the start, scroll to the top, re-send the whole file to
Expert and keep two copies of it in the undo history. ADR 0121 makes ide-doc canonical and
the editor a view: edits must go through gpui-kit's `EditorState`. gpui-base has no public
multi-edit transaction (`begin_transaction` is `pub(super)`; `apply_lsp_edits` makes one
undo step per edit), so "one undo step" means one `replace` of one range.

Expert 0.2.6 does not offer `textDocument/rangeFormatting`, and Elixir's formatter only
formats whole files.

Measured cost of that one `replace` on the 10k-line fixture (in the app, optimized debug
build with the UI driver): ~95–103 ms with 5 changed lines spread over the file, because
the editor's Elixir highlighter (`editor/syntax.rs`, one `ide_index::ParsedFile` per tab)
reparsed the whole span from the first change to the last (perf: all samples under
`ParsedFile::edit_deferred` → `ts_parser_parse`).

## Decision
1. **Plan off the UI thread** (`ide_doc::reformat::Reformat::plan`, pure): common
   prefix/suffix, then a histogram line diff (imara-diff, as ide-git) of the middle; hunks
   whose lines differ only in whitespace at their start or end are split into separate
   pieces; the edit is one range (first change to last) narrowed to differing bytes, plus
   the hunk list.
2. **Version check.** The plan is applied only if the document is still at the version the
   text was taken from; otherwise nothing changes ("the file changed while it was being
   formatted"). Expert's own `Stale` (ADR 0080) aborts earlier.
3. **One edit, one undo step.** `set_selected_range(range)` + `replace(text)` (gpui-kit's
   Atomic intent). Undo restores the old text in one step.
4. **Cursors follow the code.** Every selection is mapped with `Reformat::map`: outside
   hunks by the size change before it; inside a hunk by counting non-whitespace characters
   (before a token stays before it, after a token stays after it, in indentation moves to
   the next token). The view keeps its first visible line (scroll offset shifted by the
   lines added or removed above it).
5. **Line endings.** Formatters answer LF; a CRLF document gets the result converted to
   CRLF (`with_line_ending`) before planning, so a format never flips line endings.
6. **Format Selection** = format the whole document, then keep only hunks touching the
   selected lines (an empty selection: the cursor's line). A hunk spanning a selected and
   an unselected line applies whole (a formatter's change cannot be split safely inside a
   hunk). This is what the user expects of "format these lines", without range support in
   Expert or the Elixir formatter.
7. **Split reparse.** Just before the `replace`, the tab's parse gets a `Split` hint: the
   same edit as its changed regions (`Reformat::pieces`, narrowed per hunk). When the
   highlighter sees exactly that edit it applies the regions with
   `ParsedFile::edit_many_deferred` (one reparse, tree reused between regions) and checks
   that the result equals the editor's text (else a resync). Above 256 regions the single
   reparse costs about the same (each region moves the rest of the text), so no hint is
   sent. Measured on the 10k-line file (ide-index alone, release): 5 regions 0.4–0.6 ms vs
   40–42 ms; 77 regions 2.8 ms vs 50 ms; 317 regions 6.6 ms vs 46 ms; 1003 regions 46 vs
   49 ms. In the app the editor step for 5 lines went from ~95–103 ms to **4.5–5.1 ms**.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| **A. One planned edit + split reparse (chosen)** | 5 ms UI-thread for 5 lines in 10k; one LSP change | One undo step; cursors and scroll stay | Nothing jumps |
| B. Replace the whole text | Full reparse, full LSP change, 2 × file in undo | Cursor to start | View jumps to top |
| C. One `replace` per hunk | N reparses, N undo steps | Undo per hunk | — |
| D. Patch gpui-base for transactions | Best | Fork of a pinned dependency (=1.0.0) | — |
| E. Format Selection via `rangeFormatting` | — | Not offered by Expert 0.2.6 | — |

## Consequences
- A whole-file reformat (1,093 hunks in 10k lines) still costs ~65–73 ms on the UI thread
  (single reparse of the span, plus gpui-kit's own work): a one-off hitch for a rare
  action. Moving the reparse off the UI thread would need the highlighter to show a stale
  tree; not done.
- gpui-kit offering a public batched edit (`replace_text_in_ranges` is `pub(crate)`) would
  remove the need for the hint; noted for upstream.

## How to overrule
`Split::MAX_PIECES` in `crates/ide-ui/src/editor/syntax.rs`; drop the hint in
`Editors::apply_reformat` to go back to one span reparse.
