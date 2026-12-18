# B-03 — Workspace walk: speed-of-light analysis and measurements

Ticket B-03 (core) and B-06 (watchers, session) · Budgets: `ttw.s1` (share), new `fs.walk`
(proposed: ≤ 3× floor, ADR 0145) · Crate: `ide-fs` (hot from this ticket on, ADR 0145) ·
Decisions: ADR 0140–0147

**Machine (Tier 0, informational per tickets §3.5):** the Linux reference, Intel
i7-11850H, 8 cores / 16 threads, 32 GiB RAM, NVMe, ext4 on LVM, Ubuntu, Linux 6.8;
rustc 1.100.1, release profile. Wall-clock numbers were taken while other agents were
building (load average ≈ 2) and carry roughly ±15% noise; instruction counts are exact.

Reproduce:

```text
cargo run --release -p ide-fs --example walk_ratio            # table below, any OS
cargo run --release -p ide-fs --example walk_ratio -- <dir>…  # other trees
cargo bench -p ide-fs --bench wall_fs                         # criterion
cargo xtask bench instr --package ide-fs                      # instruction counts
cargo test -p ide-fs --test watch -- --nocapture              # storm numbers
```

**Fixtures** (`crates/ide-fs/tests/common/fixture.rs`, generated under `target/tmp`, nothing
committed):

- `phoenix-660`: a Phoenix-shaped project — 40 contexts, 660 resources (schema, controller,
  HTML module, four HEEx templates, three LiveView modules, two tests, a migration each),
  config, assets, priv, Phoenix's own `.gitignore` — plus what a real checkout has after
  `mix deps.get && mix compile && mix test --cover && mix docs`: `deps/` (60 packages ×
  33 files), `_build/` (60 × 31 beams), `cover/`, `doc/`, `erl_crash.dump`, `.git/objects`
  (256 dirs). **10,061 entries walked**, 1,426 directories listed; ≈16,000 entries on disk.
- `umbrella-10x660`: ten such apps under `apps/`, root `deps/`/`_build/` shared, each app
  with its own `.gitignore`. **100,596 entries walked**, 14,262 directories; ≈150,000 on
  disk. This is the "large" fixture.
- The conformance corpora (`corpus`, `corpus-extra`: 978 and 1,283 entries) are too small to
  say anything about walk throughput; `~/.cargo/registry/src` (87k entries, 1,299 real
  crates with real `.gitignore` files) was used as a real-world cross-check while choosing
  the design (ADR 0140).

## Speed-of-light analysis

```text
Operation:          Enumerate the workspace honoring ignore rules, producing the flat sorted
                    tree (pre-order arena, names interned once, parent indices, stable IDs)
                    and the ordinary-file list for quick-open. Warm page/dentry cache (the
                    ttw.s1 warm case; a cold walk is bounded by the same syscalls plus
                    metadata block reads).
Fixture:            phoenix-660 (10,061 entries, 1,426 dirs); umbrella-10x660 (100,596, 14,262).
Data volume:        Phoenix: 12,914 dirents (incl. "." and "..") of ~32 B each ≈ 0.4 MB
                    of getdents output; names ≈ 0.2 MB. Large: 129k dirents ≈ 4 MB.
Minimal work:       Per directory: open it, read all entries, close it. Per entry: nothing
                    beyond what the directory read returns — the kind must come from the
                    listing itself, not a stat.
                      Linux:   openat(parent_fd, name) + getdents64 × 2 (one returns the
                               entries, the second returns 0 = end) + close = 4 syscalls per
                               directory; d_type gives the kind: 0 syscalls per entry
                               (statx only for DT_UNKNOWN and for symlinks).
                      macOS:   open + getattrlistbulk (or getdirentries64 as readdir uses) ×
                               ≥ 2 + close; d_type / ATTR_CMN_OBJTYPE gives the kind.
                      Windows: FindFirstFileExW(FindExInfoBasic, FIND_FIRST_EX_LARGE_FETCH) +
                               FindNextFileW until ERROR_NO_MORE_FILES + FindClose; the
                               attributes give the kind. Without LARGE_FETCH the kernel
                               returns ~4 KiB of FILE_*_INFORMATION per call (~40 entries),
                               with it ~64 KiB (one call for typical directories).
                    Ignore rules: read each .gitignore/.ignore that the listing shows (one
                    open/read/close each); match each entry's path once against the rules
                    in scope. Sorting: one sort per directory (n log n, n ≈ 9 here).
Hardware bounds:    The floor is kernel CPU, not I/O: on a warm cache each syscall is
                    ~0.3–1 µs (path lookup in openat, dcache iteration and filldir copy in
                    getdents: ~50–100 ns per dirent). Memory bandwidth is irrelevant
                    (≤ 4 MB touched).
Floor:              Measured, not estimated: the same directories listed with exactly the
                    minimal syscalls above and nothing else (no names stored, no sort, no
                    matching) — benches/floor.rs.
                      Phoenix: 1,426 × 4 = 5,704 syscalls → 4.08 ms (0.41 µs per dirent).
                      Large:  14,262 × 4 = 57,048 syscalls → 58.3 ms (0.45 µs per dirent).
                    strace of one `walk` of the Phoenix fixture: 2,853 getdents64, 1,436
                    openat, 1,433 close, 11 read (the .gitignore and git config) — i.e. the
                    floor's syscalls plus one file read per ignore file.
Target:             fs.walk ≤ 3× floor (ticket B-03 acceptance; proposed budget, ADR 0145).
Data layout:        One Vec<Entry> (24 B: name offset/len, parent, subtree_end, EntryId,
                    depth, is_dir, flags) in pre-order; all names in one String arena;
                    files[] + one String of root-relative paths for quick-open; EntryId →
                    index table (Vec<u32>); ignore files per directory in a sorted
                    Vec<(EntryId, Arc<IgnoreFile>)>; one 64 KiB getdents buffer and one
                    listing scratch per depth, reused. Ignore patterns: gix-glob's compiled
                    pattern list per file (parsed once per walk); matching allocates
                    nothing.
Known overheads:    (1) Per-directory sort with an ASCII-case-insensitive comparator (the
                    display order). (2) Ignore matching: each entry against every pattern of
                    every ignore file in scope, newest first (last match wins per file, so
                    no early exit across patterns); ≈ 714 instructions per path against the
                    13-pattern Phoenix .gitignore with gix-ignore (ADR 0140). (3) The
                    finishing pass that builds the ID table and the quick-open path list.
                    (4) Repository discovery: up to five small config/ignore file reads.
                    Together ≈ 2,560 user-space instructions per walked entry (Callgrind),
                    accepted: they are what makes the result usable without a second pass.
```

## Measured

`walk_ratio` (median of 15 warm runs after 3 warm-ups; walk = `ide_fs::walk` with
`WalkOptions::default()`; walk+deps = the same tree with nothing lazy and no ignore rules,
i.e. also walking `deps/`, `_build/`, `cover/`, `doc/`; ignore crate = ripgrep's `ignore`
0.4.35 `WalkBuilder`, one thread, standard filters):

| Tree | Entries walked | Dirs | Floor | `fs.walk` | **Achieved ÷ floor** | Walk + deps | ignore crate (1 thread) |
|---|---|---|---|---|---|---|---|
| phoenix-660 | 10,061 | 1,426 | 4.13 ms | 7.01 ms | **1.70×** | 7.26 ms | 19.2 ms (2.7× ours) |
| umbrella-10x660 | 100,596 | 14,262 | 59.3 ms | 89.2 ms | **1.50×** | 77.3 ms | 218 ms (2.4× ours) |

These are the first of six runs with the gix-ignore matcher (load average 7–9 from other
agents' builds); across the six the ratio ranged 1.42–1.70× (median 1.62×) on phoenix-660
and 1.44–1.80× (median 1.48×) on umbrella-10x660. The first version of the matcher (a
translation of git's C code, removed for licence reasons, ADR 0140 option F) measured
1.60× / 1.48× under less load; the exact comparison is the instruction count below
(−4.8% for the walk with gix). Both are within the ≤ 3× target and far from the ≥ 10×
review trigger.

During design (ADR 0140), on `~/.cargo/registry/src` (87,161 entries): raw getdents walk
48 ms, `std::fs::read_dir` walk 64 ms (1.35×: per-entry `CString` + `Arc` and full-path
re-resolution per directory), `ignore` without filters 74 ms, `ignore` with gitignore
146 ms (3.0× the raw walk).

Instruction counts (`cargo xtask bench instr --package ide-fs`, Callgrind, user space only):

| Benchmark | Instructions | Per unit |
|---|---:|---|
| `walk_phoenix.phoenix_10k` | 25,750,386 | 2,560 per entry |
| `refresh_one_dir.phoenix_10k` (one directory re-listed, rest copied) | 11,906,168 | 1,180 per entry copied |
| `ignore_match.phoenix_gitignore_1k` (13 patterns × 1,000 paths, gix-ignore) | 713,850 | 714 per path |
| `ignore_match_ignore_crate.phoenix_gitignore_1k` (same, `ignore::gitignore`, comparator) | 1,135,590 | 1,136 per path |
| `session_parse.docs_50` | 142,771 | — |

With the discarded matcher (ADR 0140 option F) the same benchmarks counted 27,055,166
(walk), 12,117,327 (refresh) and 887,746 (match).

Session read before the first frame (50 documents with stamps and view state, 2 KB of
layout: a 13.8 KB file; 200 warm loads): **median 20 µs, p99 34 µs**; `load_last` (two
small reads + parse) 24 µs. Criterion's `session_load_50_docs` in `benches/wall_fs.rs`
gates it. A cold read adds one small-file read from disk (≈ 0.1 ms on NVMe).

### Other OSes

The table is produced by the same example on macOS and Windows (Tier 3, `walk_ratio`); not
measured yet (no machine here). The floor there is `read_dir`, which on Windows uses
`FindFirstFileExW(FindExInfoBasic)` **without** `FIND_FIRST_EX_LARGE_FETCH` and on macOS
`readdir` (getdirentries64) rather than `getattrlistbulk`; both walk through std. If the
Windows reference run shows the walk far above a LARGE_FETCH floor, a Windows-specific
listing in `sys.rs` is the follow-up (ADR 0140, "Consequences").

## Watchers (B-06)

`tests/watch.rs::storm_of_10k_changes_is_bounded_and_ends_correct`, Linux inotify,
`WatchConfig::default()` (debounce 50 ms, max delay 300 ms, 2,048 paths, 256 dirs, queue
16,384):

| | |
|---|---|
| Files written (100 directories, as fast as possible) | 10,000 in 123 ms |
| OS events received | 40,607 |
| Events dropped (queue full) | 0 |
| Distinct paths held at the peak | 2,049 (the bound: `max_paths` + 1, then collapsed) |
| Storm collapses | 1 (→ directory rescans) |
| Tree snapshots published to the UI | 1 |
| Tree correct (10,001 files) after | 204 ms from the first write |
| Longest UI-thread poll (`try_recv` drain) | 6 µs |

Memory is bounded by construction (ADR 0143): ≤ `queue` raw events in the channel,
≤ `max_paths` coalesced paths, ≤ `max_dirs` rescan directories; beyond that, a single root
rescan.
