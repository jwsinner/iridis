# 0143 — Debounce, storm handling and external-change decisions for open documents

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for B-03/B-06, under spec §13.0 (lead agent reviews) · **Tickets:** B-06 (ED-04, G8, UX-02)

## Context
B-06: debounce (coalesce bursts), "a watcher storm (10k files changed by `git checkout`)
doesn't stall the UI" with bounded queue and coalescing into "rescan subtree"; decisions
for open documents via ide-doc disk stamps (ADR 0124): clean + changed → reload, dirty +
changed → compare/reload/keep, deleted → mark. ED-04: a dirty buffer is never silently
overwritten. Hot-crate rules (§3.4): bounded queues, no locks on hot paths.

## Research
- Editors save with temp file + rename (inotify: CREATE tmp, MODIFY tmp, MOVED_FROM tmp,
  MOVED_TO target); `git checkout` writes thousands of files in ≈ 100 ms; `mix format`
  rewrites many files in place. Event sequences differ per OS; the final state on disk is
  the only thing that does not.
- Measured (tests/watch.rs, Linux): 10,000 files in 100 directories → 40,607 OS events in
  ≈ 120 ms. With a 2,048-path bound the batch collapsed once into 100 directory rescans,
  one tree snapshot was published 204 ms after the first write, the UI-side drain took
  6 µs.
- 50 ms of quiet catches an editor's save sequence and a `git` operation's bursts; human
  perception of "the tree updated after I saved" is fine up to ≈ 100–300 ms.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Bounded `sync_channel` from the OS thread (`try_send`, overflow flag → root rescan); per-path coalescing up to `max_paths`, then directories up to `max_dirs`, then the root; trailing debounce 50 ms, max delay 300 ms; kinds from the final state (`symlink_metadata` at flush)** | Memory ≤ queue + 2,048 paths + 256 dirs whatever the rate; OS thread never blocks | Deterministic, testable without an OS (unit test drives the coalescer) | One tree update per burst; renames paired where the OS pairs them | A storm turns precise changes into subtree rescans (correct, slightly more I/O) |
| B. Forward every event | Unbounded work on the UI thread during storms | Simple | Flicker, stalls | Fails the B-06 acceptance |
| C. Fixed-interval batching (every 100 ms) | Bounded | Simple | Adds latency to single saves | — |
| D. Unbounded channel + coalescing | Bounded UI work, unbounded memory | Simple | Same as A | OOM under a pathological storm |

Document decisions:

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Stamp-based (`Document::check_disk`: `stat`, hash only if length/mtime differ); `Touched` (same bytes) adopts the stamp silently** | One `stat` per touched open document per batch | One function, a decision table, headless tests | No false conflicts from `touch` or checkouts of identical bytes | — |
| B. Trust event kinds | No I/O | — | False conflicts (mtime-only changes, our own saves) | Data-loss risk if a modify is missed |

## Decision
Both A. `watch::WatchConfig::default()`: debounce 50 ms, max delay 300 ms, `max_paths`
2,048, `max_dirs` 256, queue 16,384. `FsBatch { changes: Vec<FsChange>, rescan:
Vec<PathBuf> }` with `FsChange::{Created, Modified, Removed, Renamed{from,to}}`; a path
created and deleted within one batch is not reported.

`docs::decide(&Document) -> DocAction` and `docs::decide_batch(&DocStore, &FsBatch,
saving)`:

| Buffer | Disk | `DocAction` |
|---|---|---|
| any | same stamp | `Unchanged` (left out of batch results) |
| any | new mtime, same bytes | `AdoptStamp(stamp)` |
| clean | different bytes | `Reload(stamp)` |
| dirty | different bytes | `Conflict(stamp)` → user: compare / reload / keep mine |
| any | renamed (paired by the OS) | `Moved { to }` |
| any | gone | `Deleted { dirty }` (text kept; saving asks to recreate) |
| any | own save in flight | `Deferred` (decide again after `finish_save`) |

`docs::resolve(doc, Choice::{Reload, KeepMine}, stamp)` applies a choice headless;
`Reload` is one undoable change (ide-doc `Document::reload`), so even a mistaken reload
can be undone; `KeepMine` adopts the disk stamp so the next save overwrites on purpose.

## Reasoning
1. **Performance.** Bounded memory and one UI update per burst regardless of event rate;
  the stamp check reads a file only when it really may have changed.
2. **Developer experience.** The coalescer is a plain struct with a unit test; the
  decision table is one function over ide-doc's existing API.
3. **UI polish.** No flicker during `git checkout`; no false "file changed" prompts after
  `touch`, `git stash && git stash pop` of identical content, or our own saves.

## Consequences
- The GUI implements the conflict prompt and the compare view (README, "GUI
  integration"); `docs::read_disk_text` gives the disk side.
- A storm under a directory with open documents makes `decide_batch` check those
  documents (the rescan covers them).

## How to overrule
The limits are `WatchConfig` fields; changing the decision table means changing
`docs::decide` and its test.
