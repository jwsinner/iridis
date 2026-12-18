# 0354 — Linux warm open: publish the validated tree first, then add the per-directory watches and re-stat every directory once

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for P-06, under spec §13.0 · **Tickets:** P-06 (amends the P-03 warm open, ADR 0301)

## Context
On Linux the watcher has one inotify watch per directory (`WatchMode::PerDirectory`).
P-03's warm open in `ide_fs::service` added a watch to every directory of the saved tree
*before* validating it. Its reasoning: a directory that changes after its `stat` raises an
event, and the validation covers everything before.

P-03 measured `TreeCache::open` in a loop inside one process (ADR 0304: 0.31 ms on
phoenix-with-deps), without a watcher. The app opens a folder once per process. Measured
in a fresh process (`FsWorkspace::open_with`, release build, page cache warm):

| phoenix-with-deps (1,689 entries, 201 dirs) | ms |
|---|---:|
| discover the repository's rules | 0.12 |
| load and check the saved tree | 0.63 |
| **create the watcher and add 201 watches** | **4.2–4.5** |
| validate (one `stat` per directory) | 0.90 |
| first tree, warm (all of the above) | 6.5–6.8 |
| first tree, cold walk | 5.3–6.6 |

With the watches first, the warm open was no faster than walking. On a generated tree of
101,101 entries in 1,102 directories it took 18.6–39.9 ms against a 30.6 ms cold walk.
Adding the watches was 11–20 ms of that.

## Decision
- On a per-directory watcher, a warm open validates the saved tree **without** watches,
  publishes it as the first `Tree` event, then starts the watcher and adds the tree's
  watches (`sync_dirs`).
- Then every directory is stated once more (`Restat`) against the published tree, and the
  dirty directories are refreshed like any change batch (`State::apply`). A directory whose
  listing changed between the validation's `stat` and its watch has a new stamp, or a racy
  one, which is never trusted, so it is re-listed. Any change after its watch is an event.
- The cold path is unchanged: walk, publish, add watches, re-list each newly watched
  directory once. Recursive watchers (macOS, Windows) are unchanged: they start before
  the walk or the load.
- Cost after the first tree, on the ide-fs thread: the watches (4 ms on phoenix-with-deps)
  plus one `stat` per directory (about 1 ms). Before this change both were paid before the
  first tree.

## Alternatives considered
- **A. Keep the watches first (P-03).** Correct, but the warm open is then slower than
  walking on a 1,700-entry project and saves little on a large one. Rejected.
- **B. Publish the saved tree before validating it, and send the validated tree as an
  update.** The fastest first tree, but the UI would show entries that may no longer
  exist. Rejected: ADR 0301's rule that the first tree equals a walk's still holds.
- **C. Add watches on a second thread while validating.** Saves the 1 ms re-stat, but two
  threads then share the watcher, whose watch list must match the tree it is synced
  from. Rejected for 1 ms.
- **D. One recursive inotify watch (`notify` recursive mode).** notify implements it as one
  watch per directory as well, added before it returns. Same cost. Rejected.

## Consequences
- In a fresh process the warm first tree takes 0.66–2.1 ms on phoenix-with-deps (cold
  5.3–6.1). On 101 k entries it takes 6.8–11.6 ms (cold about 30).
- In the app, on the Intel GPU, a 102,790-entry project (phoenix-with-deps plus 100 k
  generated files) reaches `ttw.s1` in 46.8 ms warm against 144.2 ms on a cold walk (main:
  135–141 ms either way; `docs/perf/p-06-caches.md`). On the software renderer the first
  frame (~85 ms) hides the walk at that size.
- An edit to a `.gitignore` between the load (which re-reads the ignore files) and its
  directory's watch is still not noticed until the next change there. The window grows by
  the validation (about 1 ms); under P-03 it already existed.
- `tests/warm_open.rs::workspace_saves_on_close_and_opens_warm` writes a file right after
  the first tree, which is usually before its directory's watch exists now. It passes
  through the re-stat.
</content>
</invoke>
