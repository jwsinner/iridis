# 0320 — Git in the GUI: ide-git in the app, discovery and the status service off the UI thread, badges and rows built by one background job

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for the Phase C GUI, under spec §13.0 · **Tickets:** C-09 GUI (`crates/ide-git/README.md` checklist steps 1–7, 12)

## Context
C-09 delivered `ide-git` (gix, read-only, ADRs 0220–0225, 0263, 0302) and left the GUI half:
discovery on open, the status service fed with ide-fs's tree and watcher batches, the
branch in the status bar, Files badges, a changes list. The budgets rule out per-frame
work proportional to the tree and any blocking of the UI thread.

## Research
- `GitService` already runs its own thread and posts `GitUpdate`s through a sink closure
  (`FnMut + Send`); `Status` is an `Arc` snapshot with sorted entries, `state_of`/`dir_state`
  and `counts()`.
- A Files row needs a state by `EntryId`. `dir_state` per visible row walks the status's
  entries under the folder (O(changes) per row per frame); a precomputed map from
  `EntryId` to the strongest state of the subtree costs O(changes × depth) once per
  snapshot and O(1) per row.
- The tree and the status change independently (a file save produces a tree snapshot and
  a status); building per pair with coalescing (one job in flight, the newest pair next)
  bounds the work to one build per burst.
- `ide-git` brings gix (already in the workspace lockfile, MIT/Apache-2.0, `cargo deny`
  clean). The stripped release binary grows from 58.1 to 65.1 MB (+6.97 MB) for this lane's
  whole branch: gix plus the git, Hex and session UI (measured, docs/perf/c-gui.md).
- Untrusted folders: in-process status reads are allowed (spec §9.2, ADR 0223); clean/smudge
  filter drivers are project-configured programs, so `OpenOptions::filter_drivers` follows
  trust and the repository is rediscovered when trust is granted or revoked.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Badges map (`EntryId` → `FileState`, plus untracked folders) and CHANGES rows built together off-thread per (status, tree); rows look up O(1)/O(depth)** | One O(changes) build per burst; rows O(1); nothing on the UI thread but swapping two `Arc`s | One place (`git_ui::Badges`) to test against a real repository | Folder dots, coloured names, porcelain letters | A frame can show the previous snapshot's badges for one build (~ms) |
| B. `Status::dir_state` per visible row while rendering | O(changes) per row per frame | No extra structure | Same | Violates "no per-frame work proportional to the tree/changes" |
| C. Spawn `git status` | Process per refresh | Familiar output | Same | Spawning in untrusted folders is not allowed; slower (ADR 0220) |

## Decision
Option A.

- `ide-ui` depends on `ide-git`. `Workspace::git_open(root)` runs `Repo::discover` on the
  background executor with `filter_drivers = trusted`; `became_trusted`/`revoked` call it
  again. `NoRepository`/`Bare`/errors go to the CHANGES panel's state.
- The service starts once both the repository and the first tree exist:
  `start_with_tree` when `workdir == tree.root()` and `project_prefix` is empty, else
  `start`; `ServiceConfig::stat_cache` is the user cache (or `IRIDIS_DATA_DIR/cache/git`).
  The sink `try_send`s into an unbounded async channel; one UI task drains it in batches
  and keeps the newest status. `tree_changed` is called in `tree_updated`/`set_tree`
  before the following batch's `worktree_changed`.
- Each new status or tree asks for one view job (`Badges::build` + `change_rows`); while one
  runs, a flag requests one more with the newest pair. The result is swapped into the
  Files tree (`set_git`, `Arc::ptr_eq` short-circuit; an empty map is dropped so clean
  trees skip the lookup) and the CHANGES panel.
- Status bar: branch (`Branch`, 7-hex `Detached`, `"<name> (no commits)"`), operation
  (`REBASING` …), `↑a ↓b` with `+` when capped, `· n changed`; click shows CHANGES and
  refreshes. Without a git-dir watcher (`WatchUnavailable`) the window's activation refreshes.
- The service is dropped off the UI thread on folder change; the `git` field is declared
  before `fs` so the service stops before the file workspace when the window goes.

## Reasoning
1. **Performance.** Per frame only O(visible rows) map lookups; the build is linear in the
   changed paths; startup unaffected (discovery runs after the first frame's work, the
   service after the first tree; measured in docs/perf/c-gui.md).
2. **Developer experience.** The data flow (service → channel → newest status → one job →
   two `Arc` swaps) is in one file, `workspace_git.rs`.
3. **UI polish.** Badges, branch and list come from the same snapshot.

## Consequences
- The binary includes gix: the stripped release binary is +6.97 MB for the whole Phase C GUI
  branch (gix and the new UI code; not split further).
- `git_ui::Badges::build` must keep its "deepest listed folder" rule for paths under
  unloaded folders (`deps/`), tested in `badges_follow_status`.
- The badge test runs `git` and holds `g9::PROCESS_TABLE` so the G9 process-table test
  sees only its own children.

## How to overrule
Render with `Status::dir_state` per row (B) by replacing `FileTree::git` with the status;
or remove the `ide-git` dependency and the `git_*` calls in `workspace.rs`.
