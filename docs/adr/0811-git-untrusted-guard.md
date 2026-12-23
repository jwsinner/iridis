# 0811 — Untrusted folders: hooks from an empty folder and the repository's own program-valued config replaced by `-c` overrides; keys with no safe value refuse the command

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-09b, under spec §13.0 · **Tickets:** C-09b · **Related:** ADRs 0131 (untrusted projects), 0223, 0810

## Context
C-09b: "untrusted folders allow these, but a commit in an untrusted folder runs git with
`core.hooksPath` pointing at an empty folder, and the UI says so." A downloaded project
carries `.git/hooks` *and* `.git/config`. The config can name programs git runs on
ordinary commands, so pointing hooks elsewhere is not enough on its own.

## Research
Program-valued keys git reads during the commands Iridis runs (git 2.43 docs and source
reading of option names only; no code used):

| Key | Runs during |
|---|---|
| `core.hooksPath`, `.git/hooks/*` | commit, switch, push, merge (pull) |
| `core.fsmonitor` (a path = a hook program) | every command that reads the index |
| `filter.<d>.clean/.smudge/.process` | add, hash-object, restore, switch |
| `merge.<d>.driver` | pull |
| `diff.<d>.textconv/.command`, `diff.external` | blame, show (disabled by `--no-textconv --no-ext-diff`) |
| `gpg.program`, `gpg.<fmt>.program`, `gpg.ssh.defaultKeyCommand` | commit (signing) |
| `core.sshCommand`, `core.gitProxy`, `core.askPass`, `credential.helper` | fetch, pull, push |
| `core.editor`, `sequence.editor` | commit without `-F`, rebase (not run by Iridis) |
| `core.alternateRefsCommand` | push |

`git config --list --show-scope -z` names the scope of each value (`system`, `global`,
`local`, `worktree`, `command`), including values from `include.path` files, under the
scope of the file that included them. One short process per command group.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `-c` overrides after every config file: empty hooks folder always; each repository-set program key replaced by the user's own value (another scope), git's default, or empty; keys without a safe value refuse** | One `git config --list` per operation (≈ 2 ms) | The user's own signing and credential helpers still work | The commit box says hooks don't run; the outcome names the hooks skipped | A new program-valued key in a future git is not covered (the list is in one place) |
| B. Only `core.hooksPath` | None | Simple | — | `core.fsmonitor` or a filter in `.git/config` runs on `git add` |
| C. `GIT_CONFIG_NOSYSTEM` + a temporary copy of the config without the repository's | Copying config per command | Includes and conditional includes break | — | Changes what git reads beyond the keys at risk |
| D. Refuse all writes in untrusted folders | None | Contradicts the ticket | — | — |

## Decision
**A.** `ide_git::guard::overrides` builds an `Overrides` (args and env) from the config
list:
- Always: `core.hooksPath=<data dir>/git/no-hooks` (created empty; a non-empty folder
  refuses the command), `core.fsmonitor=false`, `protocol.ext.allow=never`,
  `submodule.recurse=false`, `fetch.recurseSubmodules=false`, `push.recurseSubmodules=no`.
- For a key the repository sets (`local`/`worktree` scope): the user's own value from
  `global`/`system` if there is one, else git's default (`gpg.program=gpg`,
  `core.sshCommand=ssh`), else the empty value where git reads empty as none (filter and
  merge drivers, `core.askPass`). `credential.helper` is reset (`-c credential.helper=`)
  and the user's own helpers are re-added in order.
- `core.gitProxy`, `gpg.ssh.defaultKeyCommand` and `core.alternateRefsCommand` set by the
  repository have no safe stand-in: the command is refused with `ErrorKind::Untrusted` and a
  message naming the key and how to trust the folder.
- The terminal variant (fetch, pull, push in a TERMINAL tab) gets the same overrides plus
  `GIT_EDITOR`/`GIT_SEQUENCE_EDITOR` through the environment, since a terminal may prompt.

## Consequences
- Proven by `tests/writes.rs::untrusted_commits_run_no_hooks_and_no_repository_programs`:
  a repository with a `pre-commit` hook, `core.fsmonitor`, a clean filter and
  `gpg.program`, all touching marker files, commits in untrusted mode with no marker;
  the same commit trusted runs the hook (the test can see it).
- Unit tests cover the key list, scopes and refusals (`guard.rs`).
- Trusting the folder (ADR 0131) removes the overrides; nothing else changes.

## How to overrule
Edit the key table in `guard.rs`; `RunOptions::trusted = true` skips the guard.
