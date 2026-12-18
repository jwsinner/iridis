# 0303 — Project files in the index cache: one entry per root, per-file `lstat` fields taken before the read, checked on the workers

**Status:** accepted (lead, at merge)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for P-03, under spec §13.0 · **Tickets:** P-03

## Context
With the dependency cache (ADR 0260), a warm open of phoenix-with-deps still reads and
scans all 1,110 project files (7.3 MB). Dependency rows come from the cache, but project
files had no cache at all: a project changes often, so a single fingerprint for the whole
project, like the stat-validated dependency entries use, would almost never hit. P-03
asks for the project index to be saved on close and validated on open.

## Decision
- **One entry per project root:** `p-<key>.idx`, next to the dependency entries and pruned
  with them. The key is the dependency cache's facts version (`FACTS_REVISION`, crate,
  grammar, engine, salt) plus the root path.
- **Format:** a depcache format entry of new kind 3 (`Kind::Project`). Its files are the
  project's own files, with paths relative to the root; rows are sorted by file. After it
  comes a trailer: six `lstat` fields per file (size, mtime, ctime, inode; all zero means
  "never matches") and the xxh3-64 of that section. All of the dependency entry's checks
  apply, plus:
  - the trailer has exactly that length and checksum;
  - rows are in file order;
  - paths are unique.

  A failure deletes the entry; it counts as `discarded`.
- **Fields taken before the read.** A file modified within 2 s of the walk (racy, as in
  ADR 0260) is stored with zero fields, so it is scanned again next time. A file that
  could not be read is also stored with zero fields.
- **Checked on the workers.** The walk thread only enumerates: consecutive project files
  become a `Work::Project` job of up to 32 files. A worker `lstat`s each file and looks
  its path up (binary search over the saved paths, copied once at load). Then:
  - if the fields match, the file's rows come from the entry (names interned lazily,
    through one remap kept per worker);
  - otherwise the worker reads and scans the file in place, as for a batch.

  A first version did the `lstat` on the walking thread: 1,110 serial `lstat`s added 2.2 ms
  to the walk and made the warm open *slower* than scanning on 16 threads. On the workers,
  the checks run in parallel with everything else.
- **Rewrite only when needed.** The entry is written, on the dependency cache's write
  thread, when a file was scanned or the project's file count changed.
- **Opt-in:** `DepCache::with_project_cache(true)`. `index_workspace_cached`'s default
  behaviour and its ADR 0262 budget are unchanged. Nothing in the product calls the cached
  index yet; the caller that wires it should turn this on.
- **Plumbing.** `CachedPaths` now carries a dependency flag (cached files were all
  dependencies before). `DepCacheStats` gains `project_hits` and `project_misses`, and the
  hits are also counted in `cached_files`.

## Equivalence (tests/project_cache.rs)
- **Committed fixtures** (library, phoenix, umbrella, otp, parse) **and fetched fixtures**
  (phoenix-with-deps, umbrella-with-deps): a warm open with the project entry equals a
  fresh `index_workspace` (files, names, rows, in order) with all threads, 1 and 3, and
  every project file is a hit.
- **Edits while closed:**
  - one file edited (aged, so not racy), one added, one removed: the next open scans
    exactly the two changed files and equals a fresh scan; the open after it hits every
    file;
  - a racy file is scanned on every open;
  - a damaged entry is discarded, then rewritten.
- **Off by default:** no project hits or misses without `with_project_cache`.
- `tests/depcache.rs` passes unchanged.

## Measurements
`cargo run --release -p ide-index --example depcache_report -- 21`. "warm" is the
dependency cache only (ADR 0262); "warm + project" adds the project entry, with every
project file a hit. Load average 6–12.

| Fixture | Threads | fresh | warm | warm + project |
|---|---:|---:|---:|---:|
| phoenix-with-deps (2,868 files, 1,110 project) | 1 | 77.3 ms | 33.3 ms | **22.7 ms** (−32%) |
| phoenix-with-deps | 4 | 21.3 ms | 10.5 ms | **8.0 ms** (−23%) |
| phoenix-with-deps | 16 | 14.2 ms | 6.83 ms | 6.86 ms (=) |
| umbrella-with-deps (1,657 files, 1,014 project) | 1 | 31.0 ms | 16.6 ms | **12.2 ms** (−27%) |
| umbrella-with-deps | 4 | 9.9 ms | 6.1 ms | **5.0 ms** (−19%) |
| umbrella-with-deps | 16 | 7.1 ms | 5.13 ms | **4.69 ms** (−9%) |

On 16 threads the project scan was already parallel and short. What remains is the walk
(2.8 ms, which includes the dependency lookup) and the merge (1.2 ms), and neither changes.
On the 4–8 cores of a typical laptop, and with the tree-sitter engine's much slower
extraction, the project entry is a clear win.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| **A. One entry per root with per-file `lstat` fields, checked on workers** | −20–30% warm open on 1–4 threads, neutral on 16; one changed file costs one scan | Reuses the depcache format and checks; one new job type | Symbols sooner on small machines |
| B. Per-directory stat-validated entries (as for dependencies) | An edit invalidates its whole directory (`lib/` holds most files) | Code exists | — |
| C. Content hashes instead of `lstat` | Must read every file: most of the scan's cost | Simplest validity | — |
| D. `lstat` on the walking thread | Serial: +2.2 ms on the walk, slower than scanning on 16 threads (measured) | Simpler job | — |
| E. Cache the merged table as a whole | Fastest when nothing changed; any change rebuilds everything | Needs the merge's internals persisted | — |

A.
