# 0033 — Demo highlighting stays on gpui-kit's tree-sitter highlighter; the outline comes from ide-index

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** lead agent (Claude) under spec §13.0 · **Tickets:** A-04, A-10

## Context
A-10 landed `ide-index` with two pieces:

- a structural extractor (`FileIndexer` → `FileSymbols`);
- a range-limited highlighter (`Highlighter`, ADR 0009).

The A-04 shell already highlights Elixir, HEEx and `~H` through gpui-kit's editor. It also
had a stub outline query of its own. The lead asked us to:

1. move the outline to ide-index and delete the stub;
2. keep the built-in highlighting unless switching is quick and measurably better.

## Research
- gpui-kit's editor highlights through `gpui_component::highlighter` (see
  `highlighter.rs` and `input_adapter.rs` in gpui-component 1.0.0). It does:
  - an incremental tree-sitter reparse on each edit (2 ms sync budget, 16 ms for the first
    parse, background beyond that, 150 ms debounce);
  - `QueryCursor::set_byte_range` over the visible range;
  - injection layers.

  That is the technique ADR 0009 picked. `Cargo.lock` has one `tree-sitter` (0.27.3) and one
  copy of each grammar, so we don't ship two parsers.
- Switching means implementing gpui-base's `InputHighlighter` trait for `ide_index::Highlighter`
  and installing it through an `InputHighlighterFactory`. The trait covers:
  - edits against a `ropey::Rope`
  - style runs that fully cover a range
  - fold ranges
  - syntax context for auto-pairing

  We would also need to map ide-index's capture classes onto gpui-component's
  `HighlightTheme` names. That is several hundred lines, not a quick swap. And since both
  sides use the same approach, there's no measurable win to expect.
- Outline: the stub ran a tree-sitter query in the UI crate. ide-index already resolves the
  hard cases:
  - nested module names
  - `defprotocol`/`defimpl` (including `for:` and the implicit enclosing module)
  - arity ranges from default arguments
  - clause grouping

  On `fixtures/library`, `FileIndexer` (one per worker thread, reused) outlines 16 files in
  3.7 ms (debug build), including the file reads.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Highlight with gpui-kit; outline from ide-index | Same technique as ADR 0009; the outline costs one extra parse per file (sub-ms) | No adapter code for highlighting; outline adapter is ~150 lines | Highlight colors follow the theme automatically | Two parses of an open file (editor + index) |
| B. Highlight and outline both from ide-index | One parse per file in theory, but the editor still needs its own incremental tree per buffer | Several hundred lines of `InputHighlighter` glue + capture mapping | Risk of mismatched colors | Delays the demo |
| C. Keep the UI-side stub outline | Similar | Duplicate extractor to maintain | Wrong on protocols and defaults | Divergence from the index |

## Decision
Option A.

- `outline::adapter::IndexSource` wraps `ide_index::FileIndexer` behind the `OutlineSource`
  trait.
- The stub query and the direct `tree-sitter` / `tree-sitter-elixir` dependencies of
  `ide-ui` are deleted.
- The outline is labeled "syntactic" in the UI. It rebuilds per file on save, and in full on
  **Refresh Project**.
- Highlighting stays on gpui-kit. We only register the HEEx grammar with
  `LanguageRegistry`.

## Reasoning
1. Performance: equal by construction, and the outline is sub-millisecond per file off the
   UI thread.
2. Developer experience: one extractor (ide-index) is the source of truth for symbols. We
   wrote no highlighting glue.
3. UI polish: syntax colors stay in step with the theme switch.

## Consequences
- When the editor buffer moves to ide-doc (ADR 0031), revisit sharing one incremental tree
  between the editor and the index. That is the point where option B pays off.
- Semantic (Expert/compiler) facts will replace or annotate the syntactic outline behind the
  same `OutlineSource` trait.

## How to overrule
- For highlighting: implement `InputHighlighter` over `ide_index::Highlighter` and install
  the factory in `languages.rs`.
- For the outline: swap `default_source()`.
