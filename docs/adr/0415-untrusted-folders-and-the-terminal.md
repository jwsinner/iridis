# 0415 — Untrusted folders and the terminal: only on explicit action, the user's own shell, nothing added

**Status:** accepted
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-06, under spec §13.0 · **Tickets:** C-06 (spec §9.2, G9)

## Context
§9.2: an untrusted folder runs no version managers, Expert, Mix, tests or runtime; revoking
trust stops the project's owned processes. A terminal is different: the user types the
commands. But a shell started in a folder can run that folder's code without a keystroke:
rc hooks (direnv, asdf, mise, nvm-style auto-switching, a prompt that runs `git`) read files
in the current directory. G9 requires that opening an untrusted folder spawns nothing.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Untrusted: no terminal starts by itself (the tab shows why and a Start Terminal button; nothing is restored); a started shell is the user's own (no toolchain PATH, not recorded under a token), marked "untrusted" in its tab with a banner; run configurations disabled. Trusted: the first shell starts when the tab is first shown, with the toolchain env, recorded under the token; revoking trust stops those** | — | Works like VS Code's Restricted Mode, which allows the terminal | Clear state per tab | The user's rc hooks still run when they start a shell (said in the tab's text) |
| B. No terminal in untrusted folders | — | Users open another terminal app anyway | Blocks inspecting an untrusted project | — |
| C. Same as trusted | — | — | — | Breaks G9 (auto-start) and §9.2 (toolchain env runs version-manager shims) |

## Decision
Option A (`terminal::panel`, `workspace_terminal.rs`). Changing folders or quitting stops
every terminal (quit: parallel stops with a 1 s grace, then the crash reaper as the
backstop); revoking trust stops the trusted ones.

## Consequences
- G9 holds: opening an untrusted folder spawns no terminal.
- A trusted folder whose toolchain is not usable yet gets shells under the token but
  without toolchain env, with a banner saying so; no auto-start until it is usable.
