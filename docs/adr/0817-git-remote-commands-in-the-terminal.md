# 0817 — Fetch, pull and push run in a TERMINAL tab (a real pty) with git's own output and prompts; credentials stay with git's helpers; a branch without an upstream gets one on the only remote

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-09b, under spec §13.0 · **Tickets:** C-09b · **Related:** ADRs 0810, 0811; terminal (T-01)

## Context
"Fetch, pull, push run git in the terminal style, output shown, credentials left to git's
own helpers; Iridis never stores credentials."

## Research
- Remote commands may ask for a username/password, an SSH passphrase or host-key
  confirmation, or a 2FA code through a helper. Run without a terminal
  (`GIT_TERMINAL_PROMPT=0`) they fail instead. In a pty, git and ssh prompt as they do in
  the user's own terminal, and credential helpers (osxkeychain, manager, libsecret,
  `cache`) work unchanged. Iridis only draws the bytes.
- Iridis's terminal (T-01) already runs processes through the supervisor in a pty with
  the user's environment (`shell::terminal_env`) and shows them as tabs.
- `git push` on a branch with no upstream fails with a hint to run
  `git push --set-upstream <remote> <branch>`. With exactly one remote that is
  unambiguous; with several, git's message asks which.
- `--progress` keeps git's progress meter when stderr is a pty (it is) and makes it
  explicit.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A TERMINAL tab per command: `git [overrides] fetch/pull/push --progress` in a pty** | One process; no parsing | Prompts, helpers, hooks (`pre-push`) as in a terminal | Live progress; the tab stays to read | The user sees raw git output |
| B. Pipe output into a panel, no pty | — | Prompts impossible: auth over HTTPS without a helper fails | Progress lines need parsing | — |
| C. Iridis asks for credentials and passes them through `GIT_ASKPASS` | — | Iridis would handle secrets | Native dialog | Against "never stores credentials"; a secret in our process |

## Decision
**A.** `GitCli::terminal_spec` builds the command (with ADR 0811's overrides in an
untrusted folder, and the editor variables through the environment); the TERMINAL
panel's `run_git` starts it as a "git" tab named after the command, and focuses it.
`refs::remote_args` adds `--set-upstream <remote> <branch>` to a push only when the branch
has no upstream and there is exactly one remote. After the command, the status service
picks up the new refs through its watcher, like any terminal git command (C-09).

## Consequences
- No credential ever passes through Iridis.
- `tests/writes.rs::branches_switch_create_log_show_and_a_local_push` pushes to a local
  bare repository (never a network remote) with the same arguments.
- A `pre-push` hook runs only in a trusted folder.

## How to overrule
`remote_args` and `run_git` are the two places.
