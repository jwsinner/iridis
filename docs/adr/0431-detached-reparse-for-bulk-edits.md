# 0431 — Bulk edits reparse off the UI thread: the old tree is moved with the edits, exact near the view, and the worker's parse is installed by a pointer swap

**Status:** accepted
**Date:** 2026-12-18 · **Decided by:** implementing agent for P-08, under spec §13.0 · **Tickets:** P-08 (also B-05, C-07)

## Context
A whole-file reformat of the 10k-line fixture (2,863 hunks) took **50–54 ms** on the UI
thread on `main` (llvmpipe, quiet host; 98–149 ms at load 20–34). Undo took 58–61 ms,
redo 46–53 ms, and a project replace in one file (387 hunks, B-05) 46–51 ms. Per-handler
timing in the in-app driver (`IRIDIS_PERF_EDIT`, ADR 0153, extended for P-08) put
**48–50 ms** of the reformat in the highlighter's reparse. The rest was gpui-kit's
`replace` (~3–4 ms) and the pause handler (8–15 ms: symbols, outline and folds on the UI
thread).

The editor applies the reformat as one `replace` of the span from the first change to the
last (ADR 0361). It tells the highlighter which regions really changed with a `Split` hint.
Above 256 regions (`MAX_PIECES`) there was no hint, so one span edit reparsed most of the
file. With a hint, `edit_many_deferred` costs about as much at this size (38–47 ms host,
release): each region moves the rest of the text.

Measured in ide-index alone (host, release, 2,976 line edits on `LARGE_FILE_10K`):

| Operation | Wall time |
|---|---:|
| fresh parse of the result | 43–58 ms |
| `edit_many_deferred` (one pass per edit) | 38–47 ms |
| `edit_disjoint_deferred` (one pass, then one incremental reparse) | 33–41 ms |
| incremental reparse alone, after the edits | 31–49 ms |

So the incremental reparse itself is the cost. Tree-sitter's reuse does not help when
changes are spread over the whole file, and no reordering on the UI thread brings it
under a frame.

## Research
- **tree-sitter 0.27** `ts_tree_edit` only moves nodes. The tree stays valid for queries and
  traversals, and its positions are right outside the edited ranges. `ts_subtree_edit`
  visits every node that overlaps an edit. One coarse edit spanning the file (our first
  try) cost **8–10 ms**, but several small edits cost microseconds.
- **Dropping** a 10k-line tree (`ts_subtree_release`) costs milliseconds. Our first install
  took 4–10 ms on the UI thread because it dropped the old tree there.
- A `Tree` is `Send` and cloning it is O(1) (refcounted). `Parser` is `Send` but not
  shared, so the worker creates its own (`new_parser`, ~µs).
- **Editors that do this:** Zed (GPL, design only, no code read) reparses on a background
  thread, with a short synchronous budget first, and interpolates its syntax map until the
  parse lands. Helix and Neovim parse on the UI thread, with a timeout.

## Alternatives

| Option | 1. Performance (UI thread, reformat of 10k lines) | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Detached reparse: move the old tree with the edits (exact in the view, one small edit per run outside it), parse on a worker, install by swap, replay edits made meanwhile** | handler 3.3–11.6 ms, of which the highlighter is ≤ 4.6 ms; the edit's work in any stall ≤ 15.5 ms on Intel (ADR 0434) | One more state (`is_interpolated`) in `ParsedFile`; tested against fresh parses | Highlighting near the view is right at once; off-screen it is right ~30–90 ms later | Symbols, outline and the bracket pair wait for the install |
| B. Reparse on the UI thread, but faster (`edit_disjoint_deferred`) | 33–41 ms | Simple | — | Still 2–3 frames |
| C. Freeze highlighting until a background parse lands (no interpolation) | ~1 ms | Simple | Visible lines lose or shift colours for 30–90 ms | — |
| D. Interpolate with every edit (no focus) | 8–10 ms (ts_subtree_edit over every region) | Simpler than A | Same as A | Over half a frame |
| E. Reparse only the visible part on the UI thread | ~2 ms | A second parse per tab | Outside the view: wrong until the full parse | Two trees to keep consistent |

## Decision
Option A, in `ide_index::ParsedFile` (hot crate) and `ide-ui/src/editor/syntax.rs`:

1. **When.** The file is larger than `FULL_PARSE_MAX_BYTES` (48 KB), and the edit has more
   than 16 regions or changes more than 16 KB (`DETACH_PIECES`, `DETACH_BYTES`). Below
   that, the incremental reparse on the UI thread costs about as much as a keystroke
   (1–3 ms on 10k lines) and stays there. A single large span (e.g. a paste over 16 KB) is
   detached too, with no focus.
2. **On the UI thread** (`edit_disjoint_detached`): one pass builds the new text and its
   line index. The tree from before the edit is cloned for the worker. On the UI's tree,
   edits inside the focus are applied exactly. The focus is the last highlighted range
   ±16 KB (`FOCUS_MARGIN`). Each run of edits wholly before or after the focus becomes one
   small edit at the run's end, which shifts everything after it, floored to a character
   boundary. Cost: **0.44–0.68 ms** for 2,976 edits (host).
3. **On the worker** (`Reparse::run`): it drops the replaced tree, applies every fine edit
   to the clone of the old tree, and parses incrementally. Then it extracts symbols, fold
   ranges (`folds_into`) and the outline (`outline::adapter::from_symbols`), so the UI does
   none of that.
4. **Install** (`ParsedFile::install` → `Installed::{Current, Replayed, Stale}`):
   - **Current:** nothing changed since, so the new tree and symbols are swapped in.
   - **Replayed:** edits made meanwhile (`Pending::since`) are applied to the new tree and
     reparsed incrementally on the UI thread (a few keystrokes: ~1–3 ms).
   - **Stale:** a newer detached reparse or a `set_text` superseded it, and it is dropped.

   The replaced tree and symbols come back as a `#[must_use] Retired`, dropped on the
   background executor. The swap costs µs. The whole install handler, which also hands
   the worker's fold candidates to gpui-kit and updates the cursor facts, took ≤ 0.3 ms in
   49 of 56 measured edits and 1–5 ms in the other 7.
5. **While interpolated:**
   - `reparse` / `refresh_symbols` skip symbol work. The pause handler skips symbols and
     outline.
   - The bracket pair under the cursor is not shown.
   - `Highlighter::highlight` snaps runs to character boundaries: a moved node can end
     inside a multi-byte character, so continuation bytes take the previous byte's
     colour.
   - Folds and `context_at` keep working on the moved tree.
6. **Correctness:** `tests/incremental.rs` covers this.
   - `disjoint_edits_match_a_fresh_parse`.
   - `a_detached_reparse_installs_current_or_replays_edits_since`: 40 steps, typing during
     every other reparse; spans in bounds and on char boundaries; folds and context after
     each install equal a fresh parse.
   - `only_the_newest_detached_reparse_installs`.
   - After the edit, `syntax.rs` checks the text against the editor's and resyncs if they
     differ (`resync_detached`), as ADR 0361 does.

## Consequences
- The reformat, its undo and redo, and a project replace in one file and its undo each
  cost the UI thread a 3.3–11.6 ms handler (median 3.7–7.9 ms over 14 rounds per
  renderer; one redo at 38.5 ms in gpui-kit's replay at load ~17). On `main` the same
  handlers took 46–149 ms. Measurements are in docs/perf/p-08-large-file.md.
- Symbols, the outline and the bracket pair update 30–90 ms after a bulk edit (the
  driver's `settled_ms`), not at once. Diagnostics and LSP are not affected; they never
  used this tree.
- `ParsedFile`'s invariant gains one exception (documented on the struct): while
  `is_interpolated()`, the tree is a moved tree, not a parse of the text.
- The new benches `bulk_detached`, `bulk_disjoint_deferred` and `bulk_many_deferred` in
  `benches/instr_index.rs` keep the three paths' costs visible.

## How to overrule
Set `DETACH_PIECES` and `DETACH_BYTES` to `usize::MAX` in `editor/syntax.rs`. Every edit
then reparses on the UI thread as before (with ADR 0432's regions still used).
