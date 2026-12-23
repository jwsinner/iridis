# ide-git

Git integration in two halves.

- **In-process, read-only** (spec VC-01, ticket C-09): repository discovery, status
  (branch, upstream, file states), gutter change markers of the editor buffer against the
  index or `HEAD`, unified diff data, and refresh after external `git` commands. This half
  never writes to the repository and never starts a process (ADR 0223).
- **The installed `git`, on the user's command** (ticket C-09b): stage, unstage and
  discard files, hunks and lines; commit and amend (hooks and signing as configured);
  blame; branches (list with ahead/behind, switch, create); log and one commit's patch;
  and the command lines the terminal runs for fetch, pull and push. Every process goes
  through the caller's `ide_proc::Supervisor` (audit, stop on cancel or timeout), with
  fixed arguments and no terminal; in an untrusted folder hooks point at an empty folder
  and the repository's own programs are neutralised (`guard`). Nothing runs on a timer.

UI-independent (tickets §4); hot-crate rules apply (§3.4, ADR 0225, proposed).

Decisions: [0220](../../docs/adr/0220-git-backend.md) backend (gix),
[0221](../../docs/adr/0221-git-markers-and-diff.md) markers and diff,
[0222](../../docs/adr/0222-git-status-refresh.md) status refresh,
[0223](../../docs/adr/0223-git-no-writes.md) no writes,
[0224](../../docs/adr/0224-git-service-and-watching.md) service and watching,
[0225](../../docs/adr/0225-ide-git-hot-crate-proposal.md) hot crate,
[0263](../../docs/adr/0263-git-untracked-from-project-tree.md) untracked files from the
project tree (P-02), [0302](../../docs/adr/0302-git-index-stat-cache.md) stat data kept
across refreshes and sessions (P-03); C-09b:
[0810](../../docs/adr/0810-git-cli-runner.md) running git,
[0811](../../docs/adr/0811-git-untrusted-guard.md) untrusted folders,
[0812](../../docs/adr/0812-git-whole-file-operations.md) whole files,
[0813](../../docs/adr/0813-git-partial-staging.md) hunks and lines,
[0814](../../docs/adr/0814-git-commit-amend-signing.md) commit and signing,
[0815](../../docs/adr/0815-git-blame-and-budget.md) blame (10k lines: p95 234 ms),
[0816](../../docs/adr/0816-git-branches.md) branches,
[0817](../../docs/adr/0817-git-remote-commands-in-the-terminal.md) fetch/pull/push.
Performance: [docs/perf/c-09-git.md](../../docs/perf/c-09-git.md):
- status takes 2.2 ms on a clean 1.5k-file checkout (git: 3.0 ms) and 11.5 ms on a
  stat-dirty one (git: 69 ms);
- one-path refreshes take under 1.5 ms;
- with ide-fs's project tree (P-02), the first status on a 100k-file repository takes
  37 ms (gix's own walk: 64 ms; git: 50 ms);
- a keystroke costs about 4k instructions for the gutter, with zero allocations.

## API

| Item | What |
|---|---|
| `Repo::discover(root, &OpenOptions)` → `Discovery` | `NoRepository`, `Bare{git_dir}` (no status), or `Found(Repo)`. Handles linked worktrees, submodules and `.git` files (`RepoInfo::kind`, `gitdir_file`); `project_prefix` when the project is a subdirectory of the repository |
| `Repo::rel_path(abs)`, `abs_path(rel)` | Repository-relative paths are `BString`s with `/` |
| `Repo::read_base(abs, BaseSide)` → `BaseRead` | The index (default) or `HEAD` blob in worktree form (eol/attributes applied, BOM stripped), or `Missing`, `Conflicted`, `NotAFile` or `Binary` |
| `StatusEngine::new(&repo, StatusOptions)`, `.refresh(&Refresh)` → `Status` | Status computation, scoped by `Refresh` (ADR 0222) |
| `StatusEngine::refresh_with_tree(&Refresh, &ProjectTree)` | The same result; a whole-worktree pass takes untracked files from ide-fs's walk instead of walking again (ADR 0263). Falls back to `refresh` when the tree is not usable. `last_stats().untracked_from_tree` says which path ran |
| `Status` | `head` (branch, detached or unborn), `upstream` (ahead/behind, `capped`), `operation` (merge, rebase, …), `generation`, `bases_changed`. Lookups: `entries()` (sorted by path), `get(path)`, `state_of(path)`, `dir_state(dir)` (strongest state below, for tree badges), `counts()` |
| `Entry` | `path`, `orig_path` (renames), `staged`, `unstaged`, `kind`. `state()` gives one `FileState` for badges; `xy()` gives porcelain-v2 letters |
| `GitService::start(repo, ServiceConfig, sink)` | Background thread, git-dir watcher, coalesced scoped refreshes. The sink receives `GitUpdate::{Status(Arc<Status>), Error, WatchUnavailable}`. Calls: `worktree_changed(&FsBatch)`, `paths_changed`, `worktree_rescan`, `refresh` |
| `GitService::start_with_tree(repo, config, Arc<ProjectTree>, sink)`, `tree_changed(Arc<ProjectTree>)` | The service with ide-fs's tree: whole-worktree passes use it while it is current (ADR 0263) |
| `StatusEngine::save_stats(dir)`, `load_stats(dir)`; `ServiceConfig::stat_cache` | The index stat data and timestamp this engine proved, saved per index checksum and restored on the next open when `.git/index` is unchanged (ADR 0302); `statcache::default_dir()` is the user cache dir. `last_stats().stats_restored` reports it. After every whole pass the in-memory index timestamp is set to the pass's start, so files already checked are not hashed again |
| `BaseLines::new(Arc<[u8]>)` | Base text split into hashed lines; share one per file between tabs |
| `LineMarkers::new(base, &rope)` | Gutter state. `update(&rope, ByteChange)` per edit; `markers(rows)` per paint; `hunks()`, `hunk_at`, `next_hunk`, `prev_hunk`. `needs_recompute()` → `recompute(&rope)`; `set_base` when the base changes |
| `ByteChange::from_edits(old_len, [(start, old_end, inserted_len)])`, `from_doc_edits` | The edit summary `update` takes |
| `diff_file(&repo, abs, BaseSide, NewSide, DiffOptions)` → `FileDiff` | Diff-view data. `NewSide::{Worktree, Buffer(&Rope), Index}`. `hunks()`, `lines()` (kind plus 1-based old/new numbers), `text(line)`, `stats()`, `is_binary()`, `to_unified()` |
| `classify_git_path`, `scope_paths` | The service's building blocks, public for custom drivers |
| `Git::open(&sup, path, env)`, `Git::locate` | The installed `git` (absolute path; relative `PATH` entries and ones inside the repository skipped), version ≥ 2.26 checked |
| `GitCli::new(git, sup, &repo, RunOptions{trusted, no_hooks_dir, env})` | Runs git for one repository: `run`/`run_ok` with stdin, timeout and `Cancel`; `prepare` reads the config once for the untrusted overrides; `terminal_spec` for a pty; `hooks_present` |
| `write::{stage_paths, unstage_paths, discard_paths}` | Whole files (literal pathspecs on stdin) |
| `write::{stage_selection, unstage_selection, discard_selection}`, `LineSelection`, `merge` | Hunks or lines of a `FileDiff`; `ErrorKind::Stale` when the index or file moved |
| `commit::commit(&cli, &CommitRequest{message, amend, timeout}, &cancel)` → `Committed` | `git commit -F -`; `ErrorKind::{Signing, NothingToCommit, TimedOut, Cancelled}`; `skipped_hooks` when untrusted |
| `blame::blame(&cli, rel, contents, &cancel)` → `Blame` | `git blame --porcelain` (buffer text with `--contents -`); `commits`, `lines`, `commit_of(row)` |
| `refs::{branches, switch, create_branch, check_branch_name, log, show, remotes, remote_args}` | Branches with upstream and ahead/behind, history, one commit's patch, fetch/pull/push arguments |
| `guard::overrides` | The untrusted-folder `-c` overrides from `git config --list --show-scope` |

## GUI integration checklist (in order)

All twelve are done in `crates/ide-ui` (`workspace_git.rs`, `git_ui/`, `editor/git_marks.rs`,
`diff_view.rs`; ADRs 0320–0322, measurements in `docs/perf/c-gui.md`). Differences: step 9's
hover is a click on the gutter bar (gpui-base 1.0.0 exposes clicks on the decoration strip,
not hover), which opens the diff view at the hunk; step 11 (settings) keeps the defaults;
the service gets `ServiceConfig::stat_cache` (P-03). Filter drivers follow trust.

1. **Discover on project open.** Off the UI thread, call
   `Repo::discover(&root, &OpenOptions::default())`.
   - `NoRepository`: no git UI at all.
   - `Bare`: show "bare repository: no working tree" once.
   - `Found(repo)`: continue.
   - Set `filter_drivers: true` only when the project holds a `TrustedProject`
     (ide-mix, ADRs 0190–0191). After a trust grant or revoke, rediscover and restart the
     service.
2. **Start the service.** Call `GitService::start(repo.clone(), ServiceConfig::default(), sink)`.
   With the project tree (P-02, preferred), wait for the ide-fs service's first
   `WorkspaceEvent::Tree(tree)` and call
   `GitService::start_with_tree(repo.clone(), ServiceConfig::default(), tree.clone(), sink)`
   instead. Use it only when the tree's root is the repository's top level
   (`repo.info().workdir`), with no `project_prefix`. For a project in a subdirectory of
   the repository, use `start`: the tree does not cover the whole worktree, and
   `refresh_with_tree` would fall back anyway. Waiting for the tree puts the first status
   after the walk, which the file tree needs anyway. It saves the second walk's CPU and
   I/O (about 27 ms on 100k files), not wall time from open to the first status. Either
   order is correct: `start` followed by `tree_changed` also works, and only later
   whole-worktree passes then use the tree.
   The sink runs on the `ide-git` thread: post each `GitUpdate` to the UI event loop and
   do nothing else there. Keep the `GitService` in the workspace; dropping it stops the
   thread and the watcher. On `WatchUnavailable(reason)`, log it once and call
   `refresh()` when the window regains focus.
3. **Forward worktree changes.** Every `FsBatch` from the project's ide-fs `FsWatcher`
   (the tree's watcher; ide-ui has none yet, so start one with the tree) goes to
   `git.worktree_changed(&batch)`. Editor saves are seen there too, so no separate call
   is needed.
   With the project tree: forward every later `WorkspaceEvent::Tree(tree)` with
   `git.tree_changed(tree.clone())` **before** the `WorkspaceEvent::Changes(batch)` that
   follows it. That way a `.gitignore` edit is classified against the tree that already
   applies the new rules. Check that the first status reports
   `last_stats().untracked_from_tree == true` (for example in a debug log line).
4. **Status bar: branch.** From `Status::head`:
   - `Branch{name}`: the name;
   - `Detached{commit}`: the short id (first 7 hex characters of `commit`);
   - `Unborn{name}`: the name, plus "no commits".

   Append `operation` (for example "REBASING") and `upstream.ahead_behind` as ↑a ↓b,
   with "+" when `capped`. Clicking it can call `refresh()`.
5. **File tree badges.** For each visible file, `status.state_of(rel)`; for collapsed
   folders, `dir_state(rel)`.
   - Map `FileState` to badge and colour: modified, added, deleted, renamed, untracked,
     conflicted. Ignored files never appear.
   - Paths come from `repo.rel_path(abs)`. When `project_prefix` is set, the project is
     a subdirectory of the repository; `rel_path` already accounts for that.
   - Snapshots are `Arc`s: swap the pointer, never copy.
6. **Dirty count / changes list.** `status.counts()` for the summary; `entries()` (sorted)
   for a list with `xy()` letters.
7. **Gutter markers per open tab.**
   - On open, off the UI thread: `repo.read_base(abs, BaseSide::Index)`. `Text(bytes)`
     gives `Arc::new(BaseLines::new(bytes))` and `LineMarkers::new(base, &rope)`. For
     `Missing` (untracked or new), show no markers or mark everything added, as UI polish
     decides. `Conflicted` and `Binary` mean no markers.
   - On every edit (`Editors::on_edits`), with the same sequence passed to
     `doc.sync_from_view`, call
     `markers.update(&rope, ByteChange::from_edits(old_len, edits.map(|e| (e.start_byte, e.old_end_byte, e.new_end_byte - e.start_byte))))`.
     The edits must be sequential, each in the coordinates the previous one produced.
     Pass `old_len`, the length before the batch. This is about 1 µs; it runs on the UI
     thread.
   - If `markers.needs_recompute()` is set afterwards, clone the rope (O(1)) and run
     `recompute` on a background task. Until then, the coarse block is still correct.
   - Paint: `markers.markers(first_row..last_row)` yields `Marker{kind, rows}`. `Deleted`
     has an empty row range: draw a wedge between rows. 60 rows cost about 1k
     instructions.
8. **Base changes.** When a `GitUpdate::Status` arrives with `bases_changed`, re-read the
   base of every open tab off the UI thread and call `set_base`. A foreign `git status`
   does not set the flag.
9. **Hunk navigation and hover.** "Next/previous change" uses
   `next_hunk(row)`/`prev_hunk(row)`. Hover on a marker uses `hunk_at(row)`; the old
   text is `base.lines(h.base_lines())`.
10. **Diff view.** Call `diff_file(&repo, abs, BaseSide::Index, NewSide::Buffer(&rope), DiffOptions::default())`
    off the UI thread, or `NewSide::Worktree` for unopened files. For a staged diff, use
    `BaseSide::Head` with `NewSide::Index`.
    - Render `hunks()` with `lines()[hunk.lines]`, line numbers from `DiffLine`, and
      text from `text(line)` (bytes; decode lossily).
    - For `is_binary()`, show "binary files differ". "Copy as patch" uses
      `to_unified(a, b)`.
11. **Settings (optional).** In `StatusOptions`:
    - `untracked: Untracked::None` for huge repositories;
    - `submodules` (`CommitOnly` by default);
    - `ahead_behind_limit`.
12. **Shutdown.** Drop the `GitService` before the workspace, which joins the thread.

## Tests

| Test | What |
|---|---|
| `tests/status_parity.rs` | Results equal `git status --porcelain=v2` (git as oracle): changes, ignore rules, conflicts, detached/unborn, modes, symlinks, submodules, partial refreshes, ahead/behind |
| `tests/untracked_tree.rs` | The project-tree path equals `git status` (git as oracle) on randomized repositories, both untracked modes; fallbacks (`.ignore` files, another root) |
| `tests/no_writes.rs` | Every read operation (in-process, and git's blame, log, show, branches) leaves mtimes, lengths and contents unchanged, and no file-system events occur; a sensitivity test shows plain `git status` writes |
| `tests/writes.rs` | Temporary repositories with a test identity and isolated config: stage a hunk and commit (status clears), lines, CRLF/BOM/new files, whole files, unstage before the first commit, amend, untrusted commits run no hooks or repository programs, signing failures and hangs, blame equals `git blame --line-porcelain` (rename, uncommitted lines), branches and a push to a local bare repository, the service sees the writes |
| `tests/service.rs` | External `add`, `commit`, `checkout -b`, `stash`, `reset`, `fetch`, merge and foreign `git status` are picked up; linked worktree |
| `tests/discovery.rs` | Repository kinds, bases (BOM, `eol=crlf`, binary, missing), filter drivers never run |
| `tests/stat_cache.rs` | Whole passes mark checked files clean (a same-second edit is still found); saved stat data is used for the same index only, results equal `git status`; damaged files are deleted |
| `tests/allocs.rs` | Zero allocations per marker update and paint |
| `benches/instr_git.rs` | Instruction counts for the keystroke path |
| `examples/blame_timing.rs` | Blame timing on the generated `blame-10k` fixture (ADR 0815) |
