# 0201 — Edit-local symbol refresh: shift facts when an edit stays inside a factless block

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent (Claude) under spec §13.0 · **Tickets:** A-10 (`index.reparse`), B-02

## Context
With ADR 0200 the tree-sitter reparse is 0.05 ms on `parse-3k`. The rest of `ParsedFile::edit`
is the symbol extraction, which walks every module-level node: 0.6 ms at 3k lines, 2.2 ms
at 10k, 15 ms at 50k, 73 ms at 200k. That's 88% of `index.reparse` and grows with the
file. The editor (ADR 0150) uses `edit_deferred` per keystroke and calls `refresh_symbols`
on the UI thread when typing pauses (150 ms). That means a dropped frame on every pause at 50k
lines and five at 200k, for the Application view and breadcrumbs.

## Research
- The extractor already skips function, test and `quote` bodies unless they may hold a fact
  (`~H`, a nested module in a test, a syntax error): they define nothing. Most keystrokes
  land in those bodies.
- `Tree::changed_ranges(old, new)` reports where the syntax changed between two trees. It
  needs the old tree edited with the same `InputEdit`s.
- Trees are cheap to keep: `ParsedFile` already drops the previous tree on every reparse.
  Keeping that tree (once, right after an extraction) costs no allocation, and later edits
  are applied to it too (O(depth) each).
- Measured on the corpus: in ~22% of keystrokes at random block indentation in the 4,525
  fixture files, the edit-local conditions hold. Most of the rest are inside `@moduledoc`
  heredocs (the module's block holds facts) or broke the syntax on purpose. In valid typing
  inside function bodies of `parse-3k` (insert a line, edit it, delete it) all 210 refreshes
  were edit-local.
- tree-sitter's incremental and fresh parses can recover differently on *invalid* code,
  with or without ADR 0200's patch (seen in the fuzz test: same text, different trees). So the
  reference for correctness is a full extraction of the same tree, not a fresh parse.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| **A. Edit-local refresh: if every edit and changed range lies strictly inside one factless `do … end` body, shift the old facts' spans; else extract in full** | `edit` on parse-3k 1.68 M instructions (was 9.0 M with a full extraction); pause refresh 0.07 ms at 3k, 0.15 ms at 10k, ~1 ms at 50k (mostly the outline sort) | ~300 lines in `src/reextract.rs`; same API; differential tests | Outline and breadcrumbs could follow every keystroke |
| B. Extraction on a worker thread (tree clone + text copy, install by version) | UI thread free; 15–73 ms of CPU per pause still spent | New API and GUI change (ide-ui is out of scope here); stale outline until the job lands | Outline lags by the job's time |
| C. The linear `Scanner` for open documents | 3.8 ms at 50k, 15 ms at 200k, per refresh | Differs from tree-sitter on invalid code (ADR 0071): the outline would change shape while typing | Outline jumps between two engines' recoveries |
| D. Re-extract only the edited top-level form and splice it into the vectors | Fast whenever the form is small, any edit | Index fix-ups across modules, function grouping across clause siblings, `deps` and `uses Mix.Project` state; much harder to prove correct | Same as A |

## Decision
Option A (`src/reextract.rs`, called from `ParsedFile::reparse` and `refresh_symbols`).

`ParsedFile` keeps the tree the symbols came from (`ext_tree`, edited along), its line
count and a `Dirty` range (the edited bytes, old text and new text). After a reparse:

1. Walking down from the root to the dirty range, the first `def`-family, `test` or `quote`
   call decides (the extractor stops there). Before it, any other call with a `do` block
   qualifies if its body has none of `def`, `test`, `describe`, `@`, `~H`, `Mix.Project`.
   The dirty range must lie strictly inside that body (`do`'s end < start, end < `end`'s
   start).
2. The same call, with the same byte range and `do`/`end` positions, must exist in the old
   tree. Neither may contain a syntax error. A skipped body must not contain `~H` (nor, for
   a test, `defmodule`/`defprotocol`/`defimpl`), and no old fact may start or end inside
   the body.
3. Every `changed_ranges` entry lies inside the body, and the call isn't the `deps/0` clause.
4. Then every span endpoint after the dirty range moves by the byte delta and the line delta,
   and positions on the dirty range's last line get their column recomputed. Otherwise the
   extraction runs in full, as before.

## Reasoning
1. **Performance.** The common keystroke now costs O(facts) cheap integer updates instead
   of a tree walk. On `parse-3k`, `index.reparse` (edit + symbols) is p95 0.10 ms, against
   0.66 ms with ADR 0200 alone and 6.6 ms before. 10k: 0.24 ms (was 2.4). 50k: 1.7 ms (was
   16). The pause refresh at 50k drops from 15–19 ms to ~1.1 ms, so it fits a frame. No
   allocation is added: the kept tree is the one that was being dropped. `tests/alloc.rs`
   still sees 0 Rust allocations, and tree-sitter's per-edit allocations fell from ~369 to ~135.
2. **Developer experience.** No API change. ide-ui gets the speed-up without edits.
   `ParsedFile::refresh_counts()` (hidden) tells tests which path ran. Correctness is pinned
   three ways, each comparing with a full extraction of the same tree: a random-typing fuzz
   (including structure-breaking fragments; 3,335 edit-local refreshes in a 20k-step run, no
   difference), valid typing in `parse-3k` (210/210 edit-local), and an opt-in corpus run
   over 4,525 files (18,144 edit-local refreshes, no difference).
3. **UI polish.** Because a refresh is now this cheap, the GUI could refresh symbols on
   every keystroke for live breadcrumbs (see `crates/ide-index/README.md`, optional GUI
   step). Today it refreshes on pause, which stays correct.

## Consequences
- Edits in module-level code (heads, attributes, `@doc`), structure-changing edits and
  edits in files with a syntax error around them fall back to the full extraction (same
  cost as before).
- At 200k lines the pause refresh is still 18–22 ms: `outline_into` sorts ~100k rows
  (that's the outline, not extraction). The editor's outline adapter in ide-ui is a
  separate cost.

## Sources
tree-sitter 0.27 `Tree::changed_ranges` documentation (MIT). Own design; no code followed.
