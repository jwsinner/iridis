# 0220 — Git backend: gix (MIT OR Apache-2.0) for repository, index, objects and status walks; own marker engine; no git2, no git CLI

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-09 (core), under spec §13.0 · **Tickets:** C-09 · **Spec:** VC-01 · **Related:** ADRs 0140 (gix-ignore), 0142–0143 (watchers), 0221–0225

## Context
VC-01: "Branch, dirty files, changed-line gutter markers, diff view and status refresh;
terminal remains the path for stage/commit/merge." C-09 adds: status refresh after
external `git` commands and **no repository writes**. Status runs on project open and
after every external git command. The markers run on every keystroke in a file under
version control. So the backend sits on two hot paths with different shapes:

- **Status:** read the index, diff `HEAD^{tree}` against the index, diff the index against
  the worktree (stat, then content for racy entries), and walk untracked files with
  `.gitignore` exactly as git does.
- **Markers:** diff the *buffer text*, which is not on disk, against the index or HEAD
  blob, incrementally.

Licence rules: no GPL/LGPL/AGPL/SSPL code and no translation of git's C source (git is
GPL-2.0). Every dependency must pass `cargo deny check` with the current `deny.toml`.

## Research
Measured on the Linux reference machine (i7-11850H, 16 threads, NVMe, ext4; load average
4–8 from other agents, about ±15% noise). Details and more cases are in
docs/perf/c-09-git.md, from `examples/status_vs_git.rs`. The comparator is
`git --no-optional-locks status --porcelain=v2 -z` (git 2.43.0); median of 20 runs.

| Repository | ide-git full status | `git status` | Notes |
|---|---:|---:|---|
| `phoenix-with-deps` copy (1,488 tracked files, every entry stat-dirty after `cp -a`) | **11.5 ms** | 69.2 ms | git re-hashes every racy file each time, because `--no-optional-locks` stops it saving the refresh. ide-git keeps the refreshed stat in memory |
| same, index refreshed (`git update-index --refresh`) | **2.2 ms** | 3.0 ms | |
| synthetic `big100k` (100,001 tracked, 81 changes, packed) | 63–67 ms | **51.5 ms** | read 10.7, `HEAD`-tree vs index 25, worktree 53 ms (parallel). gix-dir's untracked walk is most of the worktree phase; with `-uno` the total is 36.7 ms |

After the first status, the refreshes the service actually performs:

| Refresh | phoenix | big100k |
|---|---:|---:|
| index rewritten with the same entries (another tool ran `git status`) | 0.19 ms | 8.1 ms |
| one worktree path changed | 0.73 ms | 1.34 ms |
| `HEAD` / refs only | 0.015 ms | — |
| discovery | 0.085 ms | — |
| spawning `git --version` alone | 0.6 ms | |

Options considered:

- **gix 0.91** (gitoxide, MIT OR Apache-2.0, pure Rust). It uses gix-ignore 0.25, the
  same crate and version ide-fs uses for its tree (ADR 0140), so the tree and git
  status agree on ignored files by construction. The lower-level APIs
  (`index_worktree_status` with our own `VisitEntry` delegate, `tree_index_status`) let us
  keep the stat refresh in memory and never call `Outcome::write_changes`. It brings 53
  `gix-*` crates; with `default-features = false` and only `status`, `sha1`, `parallel`
  enabled, nothing touches the network or credentials. `cargo deny check licenses`
  passes with `deny.toml` unchanged.
- **git2 / libgit2.** libgit2 is "GPL-2.0 with linking exception". That licence is not in
  the `deny.toml` allow list, and editing `deny.toml` is off-limits. It also needs a C
  toolchain for three OSes and has no in-memory-only stat refresh: `git_status_list_new`
  refreshes the index and, depending on options, may write it. **Rejected on licence**;
  not benchmarked.
- **git CLI** (`git --no-optional-locks status --porcelain=v2 -z`, `git diff`,
  `git cat-file`). This is git's own behaviour, but:
  1. every refresh costs a process spawn (about 0.6 ms on Linux, more on Windows and
     macOS) plus the full status; there is no partial refresh beyond pathspecs;
  2. with `--no-optional-locks` git cannot save its stat refresh, so a stat-dirty
     repository (after a checkout, a copy or a clock skew) re-hashes every racy file on
     every refresh: 69 ms against our 11.5 ms on phoenix;
  3. git must be on `PATH` with a known version, and output must be parsed;
  4. without `--no-optional-locks`, `git status` itself writes `.git/index`
     (`tests/no_writes.rs` shows this), which breaks "no repository writes".
  The CLI stays the **oracle in tests**: `tests/status_parity.rs` compares our results
  with git's porcelain v2.
- **Own code on gix-index + imara-diff** (own walk, own tree diff). That is the end state
  if the 100k numbers matter: ide-fs's walk of `big100k` takes 29–31 ms against gix-dir's
  ~50 ms. But it is a re-implementation of git's untracked/ignored semantics (directory
  collapsing, `status.showUntrackedFiles`, submodule and nested-repository rules) for
  about 20 ms at 100k files and nothing at 10k. **Deferred** (Consequences).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. gix, lower-level status APIs; in-memory stat refresh; own marker engine (ADR 0221)** | 5–6× faster than git on stat-dirty trees, 1.4× on clean 1.5k-file trees, 0.8× at 100k; sub-ms partial refreshes | Pure Rust, same ignore crate as ide-fs, typed API; 53 crates of compile time | — | gix behaviour differences (one found and worked around, ADR 0222) |
| B. git2 | Comparable status speed | C build on three OSes | — | Licence not allowed; would need a `deny.toml` change |
| C. git CLI | Spawn per refresh, full status only, re-hash of racy files | Matches git exactly; parsing; version drift | — | `git` on `PATH`; plain `git status` writes the index |
| D. Own code on gix-index + ide-fs walk | Best at 100k (est. −20 ms) | Re-implements git's untracked rules | — | Behaviour drift from git |

## Decision
Option A. `crates/ide-git` depends on `gix` 0.91 (`default-features = false`,
`features = ["status", "sha1", "parallel"]`) and `imara-diff` 0.2 (Apache-2.0). It uses
no git2 and does not run `git` (apart from tests, where it is the oracle).

## Reasoning
1. **Performance.** Status is faster than git everywhere a user can feel it: stat-dirty
   trees, the common post-checkout case. The keystroke path (markers) never touches gix.
   The one loss, a 100k-file full status (65 against 52 ms), happens on open and after
   ignore-rule changes, off the UI thread. Partial refreshes cover the frequent cases.
2. **Developer experience.** One Rust dependency with the ignore semantics ide-fs
   already uses. Tests compare against the real git CLI.
3. **UI polish.** None directly; faster refreshes mean the gutter and the file tree's
   badges settle sooner after a `git checkout`.

## Consequences
- Upgrading gix must keep gix-ignore in step with ide-fs (both at 0.25 today).
- Follow-up when 100k-file repositories become a target: an own untracked walk on
  ide-fs's walker plus a directory-mtime cache, and a cache-tree (`TREE` extension)
  shortcut for the `HEAD`-tree-vs-index diff. Together they are estimated at about 50%
  of the full status on `big100k`.

## How to overrule
Replace the `gix` dependency with the CLI. `Repo`, `StatusEngine` and `Status` are backend
neutral, so a CLI implementation can sit behind the same types (porcelain v2 maps
one-to-one onto `Entry`). The no-write tests then need `--no-optional-locks` on every
invocation.
