# 0301 — Saved project trees validated on open: directory stamps taken at listing, re-stat on Linux and as the fallback, journals behind a trait (FSEvents and USN deferred)

**Status:** accepted (lead, at merge)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for P-03, under spec §13.0 · **Tickets:** P-03

## Context
Every open walks the whole project: on Linux the workspace then lists every directory a
second time, after its inotify watch is added (`service.rs`, the per-directory watcher
race). Between two sessions almost nothing changes. P-03 asks for the tree to be saved
on close and validated on open: by FSEvents event-ID replay on macOS, by the NTFS USN
journal on Windows, and on Linux by re-stat (never re-read) of the saved entries. The
results must equal a cold open, and journal gaps must fall back to a full scan.

## Decision
**Stamps at listing.** With `WalkOptions::dir_stamps`, every listed directory records a
`DirStamp` (mtime, ctime, inode, ns) taken by `fstat` on the open directory *before*
`getdents`. A change during the listing therefore makes the stamp stale, never the
listing. A stamp is *racy* when taken within 2 s of the directory's last change (FAT's
granularity; the same rule as ADR 0260's racy files). A racy stamp is never trusted.
Stamps are stored sparsely per chunk (ADR 0300), so they cost nothing for files, and they
travel with shared chunks and kept subtrees on refresh.

**Snapshot file.** One file per root in the user cache directory (`…/iridis/tree/<xxh3-128
of the root>.tree`, the dependency cache's base, ADR 0260). The format is depcache's:
- a 64-byte header with magic, format, key, payload length and xxh3-64 checksum;
- a flat pre-order payload of entry records, stamps, loaded directories, ignore-file
  digests and names.

The key hashes everything the tree's validity depends on besides the disk:
- the format and crate version;
- the root;
- every `WalkOptions` field;
- `RepoRules::fingerprint()` (prefix, case folding, digest and base of each file above
  the root: `info/exclude`, global excludes, parent `.gitignore`s).

Decoding checks everything before anything is used:
- depths form a pre-order tree, and nothing sits under an unloaded directory;
- IDs are unique, non-zero and below `next_id`;
- names are valid UTF-8 path components;
- stamps are on directories and in order;
- loaded IDs and rule directories exist.

A file that fails any check is deleted, and the project is walked. Truncated trees are not
saved. The tree is rebuilt through the same `Fresh` → `install` path as a walk, so every
invariant of ADR 0300 holds.

**Ignore files.** Editing a `.gitignore` in place leaves its directory's stamp unchanged.
So the snapshot stores, for each ignore file, the directory, which file it is
(`.gitignore` or `.ignore`) and the xxh3-64 of its content (`IgnoreFile::digest`). Loading
re-reads and re-parses each one; a different digest, or a file that is gone, refreshes that
directory deeply.

**Validation behind a trait.** `snapshot::ChangeSource` has two methods:
- `cursor()` returns the journal position saved with a snapshot;
- `changes(tree, cursor)` returns `Changes::Dirs { dirty, checked }` or `Changes::Gap`.

A gap means walk. The dirty directories go to `ProjectTree::refresh` (Shallow), so the
warm tree keeps every EntryId that did not move.

The backends:

| Backend | Where | How | Status |
|---|---|---|---|
| `Restat` | Linux, and the portable fallback on every OS | `stat` the root and every walked directory (one `statx` each, split over up to 8 threads above 1,024 directories) and compare with the saved stamp. A changed stamp, or no stamp, re-lists that directory. A directory that is gone or is no longer a directory re-lists its parent. A root that is gone is a gap | **tested** (`tests/warm_open.rs`) |
| FSEvents event-ID replay | macOS | `FSEventStreamCreate` with `sinceWhen` = the saved event ID; `kFSEventStreamEventFlagHistoryDone`; `MustScanSubDirs`/`RootChanged`/an ID from another `FSEventsCopyUUIDForDevice` = gap | **follow-up** |
| NTFS USN journal | Windows | `FSCTL_QUERY_USN_JOURNAL`, then `FSCTL_READ_USN_JOURNAL` from the saved USN; a different journal ID, or a first USN beyond the saved one (wrapped) = gap; map file reference numbers to directories | **follow-up** |

Why re-stat is enough on Linux: a directory's listing changes only when an entry is
added, removed or renamed, and each of those sets the directory's mtime (POSIX; also APFS
and NTFS). The inode and ctime catch a directory replaced by another, or its mtime set
back. File contents do not matter to the tree. Linux has no journal readable without
privileges: fanotify needs `CAP_SYS_ADMIN` and does not persist across a closed process.
So re-stat is the Linux backend, not a stopgap.

**Workspace.** `FsWorkspace::open_with(…, Some(Persist))` works as follows:
1. load the snapshot;
2. on a per-directory watcher, watch every directory of the saved tree *before*
   validating, so any change after its stat is an event;
3. validate and refresh what changed;
4. publish that tree as the first `Tree` event;
5. sync watches through the refreshed tree's delta;
6. save on stop or drop.

`FsWorkspace::open` is unchanged (no persistence). Wiring `open_with` into ide-ui is left
to the GUI lane: one line in `fsws.rs`, `Persist::default()`.

**Dependency.** ide-fs now depends on `xxhash-rust` 0.8.21 (`xxh3`) directly, for the
checksum, the key and the ignore-file digests. It is already in the graph at that version
through ide-doc, ide-git and ide-index; MIT. No new crate.

### Why the macOS and Windows journals are deferred
- **No macOS compile check exists** in this environment, so FSEvents code would ship
  unbuilt. The rule is: don't ship untested complexity. FSEvents replay also needs the
  CoreServices bindings (`fsevent-sys`, through notify) and a run loop, and is not small.
- **USN needs volume handles.** `FSCTL_READ_USN_JOURNAL` needs a handle to the volume
  (`\\.\C:`), which normally requires administrator rights.
  `FSCTL_READ_UNPRIVILEGED_USN_JOURNAL` (Windows 10 1709+) lifts that, but only returns
  records for files the caller can open, and the cross-build here can only compile-check
  it. Mapping file reference numbers back to tree directories needs a table that the
  snapshot would have to carry.
- **The trait, the cursor slot and the gap fallback are in place and tested** with a fake
  journal (`journal_cursor_round_trips_and_gap_walks`). A backend is a `ChangeSource`
  impl, and the format already stores its 24-byte cursor.
- **Meanwhile `Restat` runs on macOS and Windows too.** APFS and NTFS update directory
  mtimes the same way. Its cost is one stat per walked directory: 0.17 ms for
  phoenix-with-deps.

## Equivalence (tests/warm_open.rs)
On the generated `phoenix-40` and on hard-linked copies of the fetched `phoenix-with-deps`
and `umbrella-with-deps` (ignore files copied, so they can be edited in place), a
stamped walk with `deps/` loaded is saved. The test waits out the racy window, then
scripts these changes "while closed":
- a file created;
- a file deleted;
- a file replaced by a directory with contents;
- a nested subtree created;
- a directory renamed;
- a directory deleted;
- the root `.gitignore` appended in place;
- a new `.ignore` deeper down;
- a file added inside a loaded dependency.

The warm open then:
- equals a cold walk with the same directories loaded (paths, kinds, flags and the file
  list);
- stat'ed every walked directory and re-listed at most the touched ones (11 of 1,180 on
  phoenix-with-deps);
- keeps the IDs of unmoved entries;
- carries stamps on every walked directory;
- saves and reopens to itself.

Other tests cover:
- racy stamps (everything re-listed, still equal);
- the journal cursor round-trip and gap → walk;
- truncated, empty, bit-flipped and bad-magic files (deleted, then walked);
- other options (`Missing`, file kept);
- truncated trees (not saved);
- a disabled cache;
- the service: save on drop, warm reopen, IDs kept across the restart, and watching still
  works after a warm open.

## Measurements
`cargo run --release -p ide-fs --example warm_open`, medians of 15, page cache warm,
load average 6–30 (see docs/perf/p-03-p-04.md for the full table):

| Tree | Entries | Walked dirs | Cold walk | Warm open | Warm ÷ cold | Load | Re-stat | 1 dir changed | File |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| phoenix-with-deps | 1,689 | 201 | 1.63 ms | 0.31 ms | 0.19 | 0.07 ms | 0.17 ms | 0.37 ms | 63 KiB |
| umbrella-with-deps | 1,254 | 168 | 1.19 ms | 0.25 ms | 0.21 | 0.07 ms | 0.20 ms | 0.34 ms | 45 KiB |
| phoenix-660 | 10,061 | 1,426 | 9.51 ms | 1.23 ms | 0.13 | 0.44 ms | 0.95 ms | 1.32 ms | 330 KiB |
| umbrella-10x660 | 100,596 | 14,262 | 95.6 ms | 10.6 ms | 0.11 | 4.16 ms | 8.57 ms | 12.7 ms | 3.3 MiB |

Before the parallel re-stat, the 100k warm open was 23.4 ms (re-stat 18.7 ms serial).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| **A. Stamp at listing, re-stat every walked directory; journals behind a trait** | 0.11–0.21× a cold walk; no reads; stat parallel above 1,024 dirs | One portable path tested on Linux; journals add a `ChangeSource` impl, not a new open path | Correct tree in the first frame |
| B. Stamp at save time (stat every directory when saving) | Same open cost | A change between the listing and the save is lost silently: racy by construction | — |
| C. Fingerprint per directory of its children's names and types (no stat trust) | Needs the listing: a re-read, the cost this ticket removes | Simple | — |
| D. Publish the saved tree at once, then fix it up | First frame ~0.1 ms sooner | The UI sees a wrong tree, then a correction; tests must allow two answers | Flicker on change |
| E. FSEvents and USN now | Fewer stats on huge trees | macOS cannot be compile-checked here; USN needs admin or an unprivileged API with partial records; untested complexity | — |

A. B is the classic bug that this design avoids. D is rejected because a correct first
tree costs only ~0.2 ms on the budget fixture.
