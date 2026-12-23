# 0810 — Git writes run the installed `git` (absolute path, ≥ 2.26) through the process supervisor with fixed arguments, no terminal, a timeout and cancel; status stays in-process

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-09b, under spec §13.0 · **Tickets:** C-09b · **Related:** ADRs 0220 (gix backend), 0223 (no writes), 0811, 0814 · **Refines:** ADR 0223

## Context
C-09 reads git in-process with gix and never starts a process (ADR 0223). C-09b adds
writes: stage, unstage, discard, commit, amend, branches, fetch, pull and push. The ticket
says commit "runs the installed `git` with controlled arguments, so hooks and signing work
as the user configured them", and that a commit must never hang the UI. Git is GPL-2.0:
running the `git` program is fine, linking or porting its code is not.

## Research
- **gix 0.91 writes.** gix can write an index and create commits, but it runs no hooks,
  does not sign (`commit.gpgsign`, `gpg.format=ssh`), and ignores `commit.template`,
  `commit.cleanup` and `core.hooksPath`. Matching what the user configured would mean
  re-implementing each of those, and every gap would show as "my hook didn't run".
- **libgit2 / git2-rs.** libgit2 is GPL-2.0 with a linking exception; it also runs no
  hooks and does not sign. A second git engine beside gix for no gain.
- **The `git` program.** Every user who commits from a terminal has one. Its behaviour
  is what "as configured" means. A process start costs 1–3 ms on Linux and is paid only
  for commands the user gives.
- **Options needed, and the git that has them:** `git config --show-scope` (2.26),
  `--pathspec-from-file` for `add`/`restore` (2.25/2.26), `git restore` and `git switch`
  (2.23). So 2.26 (March 2020) is the minimum. Debian 11 has 2.30, Ubuntu 20.04 has 2.25
  (too old: the error names the version), macOS's Command Line Tools have 2.39+.
- **Hangs.** git waits on a terminal for credentials (`GIT_TERMINAL_PROMPT`), an editor
  (`GIT_EDITOR`, `GIT_SEQUENCE_EDITOR`), a pager, and for gpg's curses pinentry through
  `GPG_TTY`. With stdin closed after its input and these set, it fails instead of waiting.
  A hook or signing program can still block, so every run has a timeout and a cancel that
  stops the whole tree (`ide_proc::Supervisor`: process group, Job Object on Windows).
- **A `git` planted in the project.** A `PATH` with `.` or a relative entry would run
  `./git`. `Git::locate` takes absolute `PATH` entries only, skips entries inside the
  repository when asked, then tries the usual install places (macOS GUI apps don't get the
  shell's `PATH`: Homebrew, `/usr/bin`; Git for Windows under `Program Files`).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. The installed `git`, absolute path, through the supervisor; fixed args; user text on stdin or after `--`; `--literal-pathspecs`; no terminal; timeout + cancel** | One process per command (1–3 ms start), off the UI thread | Hooks, signing, templates, `core.autocrlf` behave as in the terminal | Errors are git's own words | Needs git installed (clear error naming the install) |
| B. gix writes (index, commit objects) | No process | Hooks and signing missing; templates and cleanup differ | "Works in the terminal, not here" | A re-implementation of git's commit rules |
| C. libgit2 (git2-rs) | No process | Same gaps as B | Same as B | A second engine; C dependency |
| D. `git` through a shell (`sh -c`) | Same as A | Quoting bugs | — | Injection through file names or messages |

## Decision
**A.** `ide_git::cli` (`Git`, `GitCli`, `Cancel`, `RunOptions`):

- `Git::open` locates `git`, runs `git --version` once and refuses a version below
  `MIN_VERSION` (2.26.0) with a message naming both. The UI keeps the found `Git` for the
  session (`installed_git()`; a failure is not cached, so installing git and retrying works).
- Every command: `git -c color.ui=false -c core.quotePath=false <args>`; `LC_ALL=C` for
  commands whose output is parsed; `GIT_TERMINAL_PROMPT=0`, `GIT_EDITOR=:`,
  `GIT_SEQUENCE_EDITOR=:`, `GIT_PAGER=cat`, `GPG_TTY` removed; reads add
  `GIT_OPTIONAL_LOCKS=0` so they never take `index.lock`.
- Timeouts: reads and index writes 60 s, commit 600 s (hooks may run test suites); the
  timeout and Cancel stop the process tree. A stopped run is `ErrorKind::TimedOut` or
  `Cancelled`; nothing is retried.
- Status, markers and diffs stay in gix (ADR 0220): no process for them, and the C-09
  status refresh is unchanged (paired runs in docs/progress.md, C-09b).

## Consequences
- ADR 0223's "no processes" now reads "no processes except for a command the user gave".
  `tests/no_writes.rs` still proves the read paths write nothing; it now also runs the new
  read commands (blame, branches, log, show) and requires the same.
- `ide-git` depends on `ide-proc` (the supervisor); both are in-tree.
- Users without git get a clear message on the first write; reading still works.

## How to overrule
Swap `GitCli::run` for another backend; the operations in `write`, `commit`, `blame` and
`refs` take a `GitCli` and nothing else from it.
