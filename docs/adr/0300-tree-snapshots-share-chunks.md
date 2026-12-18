# 0300 — Project-tree snapshots share storage: position-independent entries in `Arc` chunks, a paged ID table, a flat index kept

**Status:** accepted (lead, at merge)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for P-04, under spec §13.0 · **Tickets:** P-04

## Context
`ProjectTree` was one flat pre-order `Vec<Entry>`, with these position-dependent fields:
- the parent and subtree end as absolute indices;
- an `ids` table;
- the ordinary-file list with root-relative paths.

`refresh` rebuilt all of it, and the workspace thread then compared old and new trees
entry by entry before publishing. A one-file change on a 100k-entry tree cost 2.8–4.3 ms
to refresh and another 2.2–3.0 ms to publish, linear in tree size (base measurements
below). The GUI reads the tree by flat index: virtualized rows, `visit` for the expanded
rows, `index_of` by `EntryId`. That access must stay as fast and allocation-free.

## Decision
- **Entries do not depend on their position.** A `Node` (24 bytes) stores:
  - its parent as an `EntryId`;
  - its subtree as a length;
  - its name as an offset into its chunk's name text;
  - id, depth, kind and flags.

  The public `Entry` is returned by value: `subtree_end` and the parent index are computed
  from the chunk's start.
- **Chunks.** Entries live in `Arc<Chunk>`s. A chunk holds its nodes, names, the
  ordinary-file offsets (u16), those files' root-relative paths, and (P-03) sparse
  directory stamps. Sizes: TARGET 512, MIN 128, MAX 1024. Every chunk but the last has at
  least MIN entries. This invariant is what makes the page directory work (next point).
- **Flat index kept.** `starts` (the first index of each chunk) and a page directory
  (`pages`, one entry per 128 indices, naming the chunk that holds the first index of the
  page) make `entry(ix)` O(1): the chunk is the page's chunk or the next one.
  `file_entry(n)` / `file_rel_path(n)` use `file_starts` the same way.
- **IDs.** `IdTable` maps an `EntryId` to a packed `(chunk uid << 10) | offset`. It is
  stored in pages of 1,024 slots; pages are `Arc`-shared and copied on write once per run.
  `by_uid` maps a chunk uid to its position, and uids of dropped chunks are recycled.
  `index_of` checks `node.id == id`, so a stale slot reads as "gone", never as a wrong
  entry.
- **Refresh splices.** The builder emits `Piece::Fresh` and `Piece::Old` ranges:
  - `copy_children` jumps straight to the next dirty directory (binary search on the dirty
    list, then up through `parent()`), so untouched siblings are one `Old` range;
  - the packer reuses whole old chunks where it can, bulk-copies partial ones at the
    splice points, and splits anything over MAX;
  - a cold walk's fresh chunks are already TARGET-sized and pre-sized from their
    neighbours, so they move into the tree without a copy.
- **Publish without comparing.** `same_content` skips shared chunks by `Arc::ptr_eq`.
  `TreeDelta` records what a refresh changed: directories added and removed, and whether
  the set of unloaded directories changed. With it, `FsWatcher::apply_delta` updates
  watches (now a `BTreeSet<PathBuf>`) and the event filter is rebuilt only when needed,
  instead of re-syncing every directory on every refresh.
- **API.**
  - `entries()` is gone: use `entry(ix)` (by value), `iter()` and `visit(f)` (the GUI's
    row rebuild).
  - `Entry.parent` became `ProjectTree::parent(ix)`.
  - New: `delta()`, `chunk_count()`, `shared_chunks()`, `dir_stamp(ix)` (P-03).
  - ide-ui and ide-git (`untracked.rs`) were updated; the GUI check passed (clippy and 31
    tests).

## Equivalence
- `randomized_refreshes_match_fresh_walks`: 5 seeds × 60 steps, on trees of ~2,450 entries
  in 5 or more chunks. Each step makes random creates, deletes, renames, nested
  directories and ignore edits, then a refresh, and checks the result against a fresh
  walk. It also checks:
  - the invariants (parents, subtree ends, file numbering, relative paths);
  - ID stability;
  - the delta;
  - chunk sharing;
  - `same_content`.
- `truncated_refresh_rewalks`: a truncated tree is re-walked, never spliced.
- `tests/gui_contract.rs`: the GUI's access paths (`visit`, a 40-row window, `find`,
  `index_of`) stay allocation-free (`assert_allocs!` unchanged).

## Measurements
`cargo run --release -p ide-fs --example tree_refresh`, generated `phoenix-660` (10,061
entries) and `umbrella-10x660` (100,596). Medians of 41 runs; three interleaved
base/new runs at load average 6–12. The table gives the range over the three runs.

| | Base 10k | New 10k | Base 100k | New 100k |
|---|---:|---:|---:|---:|
| refresh, one file created/removed | 262–540 µs | 14–24 µs | 3,057–4,336 µs | 19–38 µs |
| publish (`same_content`) | 207–427 µs | 0.0 µs | 2,364–3,009 µs | 0.0 µs |
| rows, all expanded (`visit`) | 4.8–10.6 µs | 4.9–10.4 µs | 56–89 µs | 55–109 µs |
| rows, top level | 0.0 µs | 0.0–0.1 µs | 0.0 µs | 0.1–0.2 µs |
| 40-row window | 0.08–0.17 µs | 0.16–0.30 µs | 0.08–0.17 µs | 0.15–0.30 µs |
| `find` (deep path) | 0.64–1.17 µs | 0.75–1.32 µs | 0.67–1.32 µs | 0.75–1.61 µs |
| `index_of` | 0.7–1.6 ns | 2.3–4.1 ns | 0.7–1.3 ns | 2.0–4.7 ns |

Instruction counts (`cargo xtask bench instr --package ide-fs`, callgrind):
- `refresh_one_file` (new benchmark):
  - phoenix_10k: 136,994 Ir;
  - umbrella_100k: 242,855 Ir.

  The difference is the O(chunks) install tables (~30k Ir) and the partial-chunk copies at
  the splice point. These depend on where the change falls, not on the tree's size.
- An empty refresh costs 1.2 µs at 10k and 7.4 µs at 100k (the per-chunk tables).
- `walk_phoenix`: 25.78 M → 26.03 M Ir, +0.97%, under the 1% ratchet.
  P-03's directory stamps then added 0.2%, which put the walk over the ratchet. The branch
  now sorts listings by a precomputed 7-byte folded key (docs/perf/p-03-p-04.md). With
  that change the final walk is 20.80 M Ir (−19.3%) and `refresh_one_dir` is 7.05 M Ir.
- `refresh_one_dir`: 11.93 M → 9.67–10.02 M Ir (−16%).
- `fs.walk` (walk ÷ floor, `examples/walk_ratio.rs`), noisy:
  - phoenix-with-deps: 2.22–2.27 base, 2.27–2.38 new;
  - umbrella-10x660: ~1.6 for both.

  The budget is 3×.

A refresh of one file is now about 25 µs at 10k and at 100k, against 0.3–4.3 ms: its cost
no longer grows with the tree. The GUI's per-row reads cost a few ns more (a page lookup
and a by-value `Entry`). That is ~0.1 µs per 40-row frame, far below a frame's budget.
Whole-tree row rebuilds are unchanged.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| **A. Position-independent nodes in `Arc` chunks + paged ID table, flat index kept** | One-file refresh ~25 µs at 10k and 100k; publish O(changed chunks); flat access O(1) | GUI keeps flat rows; `entries()` → `entry`/`iter`/`visit` | No change |
| B. Persistent balanced tree (rope of entries, `im`-style) | O(log n) refresh; flat access O(log n) per row, with pointer chasing | A new dependency or a large hand-written structure; slices are gone | Row reads slower |
| C. Keep the flat `Vec`, `Arc` it, diff on publish | Refresh stays O(n) (2.8–4.3 ms at 100k) | No API change | — |
| D. Per-directory `Arc` nodes (a real tree) | Refresh O(depth) | No flat index: the GUI must flatten (O(visible)) and `index_of` needs a map | Flattening per frame |

A: the only option that is O(change) for refresh *and* keeps O(1) flat access.
