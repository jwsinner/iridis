# 0223 — No repository writes and no processes: in-memory index, filter drivers off, submodules checked by commit only; proven by an mtime and content test

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-09 (core), under spec §13.0 · **Tickets:** C-09 · **Related:** ADRs 0131 (untrusted projects), 0220, 0222

## Context
C-09: "no repository writes" (no index refresh, no lock files, none of the side effects
`git status` has). The terminal stays the path for stage, commit and merge (VC-01). An
IDE that writes `.git/index` races with the user's own git commands in the terminal
(`index.lock` exists errors) and changes mtimes that build tools watch.

## Research
Ways a read-only git client still writes or runs something:

1. **Index refresh.** `git status` saves refreshed stat data to `.git/index` via
   `index.lock`. gix's status returns the refresh as `Outcome::write_changes`, and only
   writes when that is called. ide-git never calls it. The refresh is applied to the
   engine's in-memory copy (ADR 0222).
2. **Filter drivers.** `filter.<name>.clean`, `.smudge` and `.process`, set in repository
   or global config (git-lfs installs one globally), start processes. That is config
   from an untrusted project running code (ADR 0131). `Repo::discover` removes every
   `filter.*` section from the **in-memory** config snapshot; nothing is written. gix
   never starts `git` itself either (`git_binary` is false by default). Built-in
   conversions (`eol`, `text`, `ident`, `working-tree-encoding`) still apply, so the
   bases are in worktree form. `OpenOptions::filter_drivers = true` restores the
   drivers for trusted projects.
3. **Submodules.** git's default status runs a status inside every submodule, which
   recursively has the same issues and costs. The default here is `Submodules::CommitOnly`
   (`diff.ignoreSubmodules=dirty`): only "checked-out commit differs". `Full` and
   `Ignore` are options.
4. **Untracked cache and fsmonitor.** gix reads neither extension's hooks and runs no
   fsmonitor hook.
5. **Discovery.** Read-only, and it honours `ceiling_dirs`.

**Proof** (`crates/ide-git/tests/no_writes.rs`):

- **Fixture.** A repository built so that `git status` *would* write: stat-dirty
  entries with identical bytes, a same-size modification written in the same instant as
  the index (racily clean), plus plain changes.
- **Sensitivity test** `git_status_itself_writes_the_index_and_the_snapshot_sees_it`:
  plain `git status` on that fixture changes `.git/index`, and the snapshot comparison
  detects it.
- **`nothing_ide_git_does_writes`.** The test snapshots every file and directory
  (kind, length, mtime, xxh3 of contents). It then runs:
  - discovery, and status in every untracked mode;
  - every kind of partial refresh;
  - `read_base` on both sides;
  - marker computation;
  - `diff_file` with every new side;
  - the `GitService` with its watcher, a worktree batch and a refresh.

  Meanwhile a notify recorder watches the whole repository recursively. Any event other
  than an access fails the test, which catches a lock file created and removed between
  snapshots. Finally the snapshot must equal the first one exactly, and a probe write
  checks that the recorder works.
- `tests/discovery.rs::filter_drivers_do_not_run`: a `filter.x.clean` / `smudge` driver
  that touches a marker file never runs during status, `read_base` or diff. With
  `filter_drivers: true` it does run, which shows the test can see it.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. In-memory stat refresh, filter drivers off by default, submodules by commit** | Racy files hashed once per session; no process start | Opt-in flag for trusted projects; tests prove the property | No `index.lock` races with the terminal | LFS files with changed stat data show as modified until git refreshes (documented on the option) |
| B. Use `git --no-optional-locks` semantics only | Re-hash on every refresh | — | — | Still runs filter drivers |
| C. Allow index refresh writes | Fastest restarts | — | `index.lock` errors in the terminal | Violates C-09 |

## Decision
Option A.

## Reasoning
1. **Performance.** Nothing is spawned, and the in-memory refresh keeps later refreshes
   fast without the write.
2. **Developer experience.** The guarantee is a test, not a convention. Any future code
   path that writes fails `no_writes.rs`.
3. **UI polish.** No interference with the user's own git commands.

## Consequences
- The GUI sets `filter_drivers` only for a project holding a `TrustedProject` (ide-mix,
  ADRs 0190–0191). ide-git takes a plain flag rather than the token, so it doesn't depend
  on ide-mix.
- New ide-git features must extend `nothing_ide_git_does_writes`.

## Refinement (C-09b, 2026-12-23)
C-09b adds writes on the user's command: ADR 0810 runs the installed `git` through the
process supervisor for stage, unstage, discard, commit, blame, branches, log and the
terminal's fetch/pull/push. What this ADR guarantees still holds for everything that is
not such a command: status, markers, diffs and the service write nothing and start no
process, and `tests/no_writes.rs` now also runs the new read commands (blame, branches,
log, show) and requires the same. Filter drivers stay off for status in untrusted folders;
git's own commands get ADR 0811's overrides instead.

## How to overrule
Set `OpenOptions::filter_drivers = true` and `StatusOptions::submodules = Full`.
Persisting the index would be a new, explicit API.
