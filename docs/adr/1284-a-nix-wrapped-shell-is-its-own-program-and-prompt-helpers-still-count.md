# 1284 — A Nix-wrapped shell is its own program; a prompt's helpers still count as a command

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AA, under spec §13.0 · **Tickets:** hardening AA (review of batches X and Y, finding 6) · **Amends:** ADR 1251 · **Related:** ADR 1250

## Context
ADR 1251 counts a shell's terminal as running a command when its tree holds another live
process or its root no longer runs the program it was started as. The review listed false
"busy" answers, each costing one question on every quit (the safe direction):

1. **A `$SHELL` wrapper that `exec`s a binary under another name.** Nix's `makeWrapper` and
   `wrapProgram` install `bin/zsh` as a script that `exec`s `.zsh-wrapped`; the root's name
   (`comm`) then reads as an `exec`ed program.
2. **`/bin/sh` → `dash`.** Checked on Linux: `comm` is the base name of the path given to
   `execve`, not of the link's target (`/bin/sh -c 'cat /proc/$$/comm'` prints `sh` where
   `/bin/sh` links to `dash`). Not a false "busy" on Linux. On macOS `/bin/sh` is a small
   program that `exec`s the shell `/private/var/select/sh` names (bash by default), so a
   `$SHELL` of `/bin/sh` reads as busy there; macOS's default shell is `/bin/zsh`.
3. **A prompt's background helpers.** powerlevel10k's `gitstatusd` is started, per
   `gitstatus.plugin.zsh` (read for its process layout only, not copied), from a process
   substitution that backgrounds a zsh subshell (`&!`), which runs `gitstatusd`: the tree
   holds two zsh processes besides the root, and the helper. zsh-async workers (the pure
   prompt) are zsh subshells waiting on a `zpty`.

## Decision
1. **Recognise Nix's wrapper name.** A root named `.<program>-wrapped` (cut at 15 bytes as
   `comm` is) runs its program. A command a user `exec`s is named after itself, never after
   the shell with Nix's prefix and suffix, so no real command turns "idle".
2. **Prompt helpers still count.** A name list would have to cover the zsh subshells around
   `gitstatusd` and the zsh-async workers, and a zsh subshell is what `( while :; do …;
   done ) &` makes too: told apart only by guessing, which could end a real background job
   without asking. Kept as "busy" (one question too many), listed as not done.
3. **macOS `/bin/sh`** stays as it is (rare `$SHELL`; telling it apart needs the shell that
   `/private/var/select/sh` names). Not done.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Nix's wrapper name only (chosen)** | A byte comparison | NixOS shells stop asking at every quit | — | Prompt helpers still ask once more |
| B. Compare the root's resolved executable (`/proc/<pid>/exe`) with the started program's | One `readlink` | A script wrapper's binary is not the script: no help | — | — |
| C. A known list of helper names (`gitstatusd`) | A comparison per member | The zsh subshells around it still count | — | — |
| D. Ignore members with the shell's own name | — | Covers helpers and workers | — | A subshell running a builtin loop is a real job and would end without asking |
| E. Remember the root's name at the shell's first output | One read per terminal | Covers every wrapper | — | New plumbing between the terminal and ide-proc in the hardening window (ADR 0711); a wrapper that `exec`s after printing fools it |

## Tests
- `crates/ide-proc/tests/unix.rs::pty_a_wrapped_shell_at_its_prompt_is_idle`: the shell
  is a script `sh` that `exec`s a `.sh-wrapped` link to `/bin/sh`; at its prompt it is idle,
  and `exec sleep 100` still counts. **Main:** failed, "the wrapped shell at its prompt
  counted as running a command".
- `sys::unix::program_name_tests::a_nix_wrapped_binary_is_its_program` (the 15-byte cut,
  other programs' wrapped names).
- ADR 1251's `pty_counts_background_exec_and_no_job_control_commands` still passes.
