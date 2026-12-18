# 0302 — Git status keeps what it checked: index timestamp set after whole passes, stat data saved per index checksum

**Status:** accepted (lead, at merge)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for P-03, under spec §13.0 · **Tickets:** P-03

## Context
Iridis never writes `.git/index` (ADR 0220, 0223). The tracked-file check hashes a file
whenever its stat data is inconclusive. Two cases matter:
- **racily clean:** mtime ≥ the index's timestamp, as for every file written in the same
  second as the index, for example after a clone or checkout;
- **stat-dirty but unchanged:** the file was touched.

The engine kept the refreshed stat data in its in-memory index (ADR 0222), but that work
was lost in three ways:
1. **`Refresh::all` re-read the index and dropped the in-memory copy,** even when the file
   was byte-identical. On phoenix-with-deps (a copied checkout whose stat data is stale)
   all 1,487 files were hashed again on every whole pass: "status again" took 11.8 ms, no
   faster than the first status.
2. **The in-memory index timestamp was never set,** so a racily clean file stayed racy and
   was hashed on every pass even while the copy was kept.
3. **Nothing survived a restart.**

P-03 asks for the git stat cache to be saved on close and validated on open.

## Decision
- **Racy-git protocol in memory.** After a whole-worktree pass the engine sets its index
  timestamp to the instant the pass *started*, if that is later than the current timestamp
  (`State::set_timestamp`; gix-index documents the race). This is what git does when it
  writes the index. Every entry was compared after that instant, and stat data was updated
  where the content was unchanged. So an entry whose file was last modified before the
  pass started is clean while its stat data matches. An edit after the pass gets an mtime
  that is not before the timestamp, so it stays racy and is hashed (tested:
  same-second, same-size edit).
- **Same file, same copy.** When the index is re-read and its checksum equals the held
  copy's, the held copy (with this session's refinements) is kept.
- **Saved across sessions** (`statcache.rs`, depcache conventions):
  - file: `…/iridis/git/<xxh3-128 of git dir + workdir>.stat`;
  - content:
    - a 64-byte header with magic, format, key, length and xxh3-64;
    - the on-disk index's checksum;
    - the entry count;
    - the entry fingerprint (paths, ids, modes, flags; ADR 0222);
    - the timestamp;
    - nine u32 stat fields per entry.

  `StatusEngine::save_stats(dir)` writes it atomically. `load_stats(dir)` reads it before
  the first refresh. When that refresh reads `.git/index`, the saved stat data and
  timestamp replace the file's only if three things match: the checksum, the entry count
  and the fingerprint. The saved state is exactly what the engine held in memory, so a file
  changed while closed fails the stat comparison just as it would have in the running
  session.
- **Rejected or unused files.**
  - A damaged file is deleted.
  - An index without a checksum (`index.skipHash`) is never cached.
  - Any other index (a `git add`, a checkout) ignores the saved data.
  - `RefreshStats::stats_restored` reports a restore.
- **Service.** `ServiceConfig::stat_cache: Option<PathBuf>` (default `None`):
  - loads before the first refresh;
  - saves on stop or disconnect;
  - `statcache::default_dir()` is the user cache directory.
- **Dependency.** `filetime` is not added. `SystemTime` converts into gix's `FileTime`
  through its `From` impl.

## Equivalence (tests/stat_cache.rs, plus every existing ide-git test)
- `whole_pass_marks_checked_files_clean`:
  - the first pass hashes the 40 racily clean files;
  - a second whole pass and a worktree pass hash none;
  - a same-second, same-size edit right after a pass is still reported, and the status
    equals `git status`.
- `saved_stats_are_used_for_the_same_index_only`:
  - a warm engine restores the saved data, hashes nothing, and equals both `git status`
    and a cold engine (which hashes again), with an edit and a new file made while closed;
  - after `git add` the data is not used;
  - a corrupted file is deleted and not used.
- `status_parity`, `untracked_tree` (randomized, git as the oracle), `no_writes` and
  `service` pass unchanged.

## Measurements
`cargo run --release -p ide-git --example status_vs_git -- <phoenix-with-deps> 15`: 1,488
tracked files, every entry's stat data stale (the fixture is a copied checkout,
docs/perf/c-09-git.md), so 1,487 files are hashed on a cold pass:

| | Base | New |
|---|---:|---:|
| status first (cold engine) | 11.7 ms (stat_updates 1,487) | 11.6–15.3 ms (1,487) |
| status again, `Refresh::all` | 11.8 ms (1,487 hashed again) | **2.6 ms** (0) |
| first status with the last session's stat data | — (11.7 ms) | **4.7 ms min**, 10.2 ms median at load ~30 (0 hashed) |

Base: medians of 15 at load average 6–8. New: the "again" median at load 6–30; the
saved-data line was measured under heavy load, so its minimum is the comparable number.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| **A. Set the timestamp after whole passes; save stats keyed by the index checksum** | Repeat and warm passes hash nothing already proven; 11.8 → 2.6 ms in session | Two small functions; one file per repository | Status sooner on reopen |
| B. Write `.git/index` like `git status` does | Same effect, persistent for git too | Breaks the never-write rule (ADR 0223) and races with git's lock | — |
| C. Save only the entries updated this session | Smaller file (most entries unchanged) | Needs the on-disk stat to diff against at save time, or a dirty bit per entry | — |
| D. Content-hash cache keyed by (path, stat) | Survives index rewrites | A second validity model beside git's | — |

A. C is a later size optimization (the file is 36 bytes per entry: 130 KB for 3,600
entries).
