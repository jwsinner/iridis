# 0150 — Elixir editor syntax from the document's one ide-index parse

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** lead agent (Claude) under spec §13.0 · **Tickets:** B-02 (ED-01, ED-02, C0), A-13 finding 1

## Context
B-02 binds the editor to `ide-doc` (ADR 0121) and asks for an Application view and
breadcrumbs that follow typing, C0 comforts (bracket matching, folding, auto-pairing), and a
fix for A-13's largest `ttw.s1` cost: gpui-component's `SyntaxHighlighter::new("elixir")`
compiles its highlight query on the UI thread for every tab (~80–90 ms on llvmpipe CI, the
difference between `ttw.s1` ≈ 180 ms and its floor of ≈ 85 ms). Budgets: `edit.input` one
frame p95, `edit.open` (10k lines, cached) 16 ms p95 (`perf/budgets.toml`).

Before B-02 an open `.ex` file had two parsers: gpui-component's tree-sitter highlighter
(its own tree, its own `Query` per instance) and, on save only, ide-index's `ParsedFile` for
the outline.

## Research
- gpui-component 1.0.0 `highlighter/highlighter.rs`: `SyntaxHighlighter` owns a `Query` built
  in `new` (no cache; `disable_pattern` mutates it, so it can't simply be shared). Its
  `TreeSitterSyntaxContext` (auto-pair context) reparses the whole file whenever the text
  changed, capped at 5 ms per call.
- gpui-base 1.0.0 `InputHighlighter` trait (`update`, `update_batch`, `styles`,
  `fold_ranges`, `fold_ranges_for_edit`) and `EditorState::set_highlighter_factory`: a tab can
  install its own highlighter; `Input`'s render only fills in a factory when none is set.
- ide-index already has an incremental `ParsedFile` (`edit_deferred`: tree only, symbols on
  demand) and a range highlighter whose queries are process-wide `OnceLock`s (ADR 0009).
  Measured on the dev box: 3k-line cold parse + extract 12.9 ms; 50k lines: cold 247 ms,
  `edit_deferred` 0.5 ms, highlight of a 60-line window 0.27 ms.
- First draw of a 10k-line file was 30 ms (50k: 140 ms) with gpui-base's default soft wrap:
  the wrap map measures every line on the first layout. With `soft_wrap(false)`: 2.3 ms
  (50k: 3.8 ms). Measured with the ADR 0153 driver.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Keep gpui-component's highlighter; warm its query on a background thread | Saves the first compile only if the language registry caches it (it doesn't: per instance); still two parses per file, 5 ms context reparses | No new code | Same colors | Fighting upstream internals |
| B. Patch/fork gpui-component to cache queries | Removes the compile; still two parsers per file | Vendored fork to maintain | Same | Fork drift |
| **C. ide-index highlighter per Elixir tab over one shared `ParsedFile`** | Queries compiled once at startup off the UI thread; one incremental parse feeds highlight, folds, brackets, context, outline, breadcrumbs | Uses public traits only; one place to fix Elixir syntax | Colors mapped to the same theme names | Must keep the parse in step with the editor (guards below) |

## Decision
C. For Elixir tabs (`.ex`, `.exs`, `mix.lock`):

- `editor::syntax::ElixirHighlighter` is installed with `set_highlighter_factory`. It holds
  the tab's `DocParse` (`Rc<RefCell<…>>` shared with the tab) and applies each editor edit
  with `ParsedFile::edit_deferred`. `styles` runs ide-index's range highlighter on the
  visible range (cached per parse version and range) and maps `HighlightKind` to the theme
  names gpui-component's own highlighter resolves for the same captures.
- `ide_index::prepare_highlighting` compiles the queries on a thread spawned in `main()`
  before GPUI init.
- Typing pause (150 ms): `refresh_symbols`, patch that file in the Application view (only if
  its outline changed), update breadcrumbs. Bracket pairs, folds and the auto-pair context
  come from the same tree (ADR 0151).
- Files over 48 KB open with a parse of their first screen (target line + 400 lines) and
  parse whole in the background; the result is installed only if no edit happened
  meanwhile (otherwise it is redone). Until then the rest of the file is unhighlighted.
- Editor tabs don't soft-wrap (VS Code's default for code).
- Guards: the first highlighter update compares the parse with the editor's text; an edit
  whose lengths don't add up resyncs; on each pause the parse is compared with the ide-doc
  rope (~40 µs/MB) and reparsed on mismatch (logged as a bug).

**Deviation from ADR 0121 step 4:** the index is fed by the highlighter from the editor's
edits (the same `InputEdit`s ide-doc's `sync_from_view` receives), not from an
`ide_doc::Cursor`. The highlighter must be current inside the editor's layout for the frame
that shows the keystroke; a cursor polled from the `InputEditsEvent` subscriber would run
after it. The pause guard checks that both stay equal. Step 5 (LSP `didChange`) is not done:
the GUI has no edit-time LSP integration yet (C-04).

## Reasoning
1. **Performance.** `ttw.s1` (library fixture, llvmpipe): 178 → 95 ms p50 cold, 181 → 96 ms
   warm (×floor 2.1 → 1.12), back-to-back runs in the same container. `edit.open` 10k:
   9.7 ms p50, 14.6 ms p95 (budget 16); 49 ms p50 with soft wrap on. Typing costs one incremental reparse (no symbol
   extraction until the pause) and no second parser.
2. **Developer experience.** Elixir syntax facts have one owner (ide-index) and one parse to
   debug; the UI only maps kinds to theme names.
3. **UI polish.** Same theme colors; folds of modules, functions, `fn`, multi-line
   collections and heredocs; bracket-match frames; live outline and breadcrumbs.

## Consequences
- HEEx (`.heex`) and other languages still use gpui-component's highlighter (first `.heex`
  open compiles its query on the UI thread). Follow-up: an ide-index HEEx highlighter.
- No soft wrap in editors. A future "wrap" setting must budget the first-layout cost.
- Licences: this follows only the public trait contracts of gpui-base/gpui-component
  (Apache-2.0) and ide-index's own code. Nothing was ported from Zed or any GPL source.

## How to overrule
Drop the factory call in `Editors::insert_tab` and the `prepare_highlighting` thread in
`main.rs`: tabs fall back to gpui-component's highlighter (and its UI-thread compile). The
outline/breadcrumb updates can keep their own `ParsedFile`. Soft wrap: remove
`.soft_wrap(false)`.
