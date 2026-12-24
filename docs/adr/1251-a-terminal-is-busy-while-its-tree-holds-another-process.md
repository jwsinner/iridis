# 1251 — A terminal runs a command while its tree holds another process or its shell was replaced

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch X, under spec §13.0 · **Tickets:** hardening X (review of batches V and W, finding 1) · **Amends:** ADR 1230 · **Related:** ADRs 0210, 1250

## Context
ADR 1230's `PtyProcess::runs_a_command` on Unix compared the terminal's foreground process
group with the shell's pid (one `tcgetpgrp`). The review ran it against `bash -i` in a PTY:
`sleep 100` counted, but `sleep 100 &` (a background job: the prompt is in the
foreground), `exec sleep 100` (the root *is* the command now, in the shell's group) and
`set +m; sleep 100` (no job control: the command runs in the shell's group) all read as
idle. So `mix phx.server &`, `exec iex -S mix` or a shell without job control was ended
without a question by Refresh Project, and would be by every path ADR 1250 adds. A false
"busy" costs a question; a false "idle" ends the user's work.

## Decision
On Unix a shell's terminal runs a command when any of these holds:
1. the foreground process group is not the shell's (as before; one `tcgetpgrp`);
2. the session's tree (ide-proc's own member list: group, session and escaped
   descendants, ADR 0210) holds a live process besides the root, `epmd` excepted (never
   owned);
3. the root no longer runs the program it was started as (`exec`): its name (Linux `comm`,
   cut at 15 bytes; macOS `pbi_name`) is not the started program's file name.

2 and 3 take one process-table scan, only when 1 says idle, off the UI thread. Windows is
unchanged: the job already counts every process besides the shell and console hosts.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Foreground group, then the tree and the root's name (chosen)** | ~3 ms per idle terminal (one `/proc` scan), off the UI thread, only when leaving | Background jobs, `exec` and no-job-control shells count | — | Prompt helpers that stay running (a `gitstatusd` started by a zsh theme) make an idle shell count as busy: one extra question |
| B. Ask the shell (OSC 133 prompt marks, shell integration) | Free | Exact for integrated shells | — | Needs shell integration Iridis does not have (new behaviour, ADR 0711) |
| C. Count only the foreground group (main) | One syscall | — | — | Ends background jobs and `exec`ed programs without asking |
| D. Always ask while any terminal is open | — | Trains click-through (ADR 1230's B) | Noise | — |

## Tests
- `crates/ide-proc/tests/unix.rs::pty_counts_background_exec_and_no_job_control_commands`:
  `/bin/sh -i` with `sleep 100 &`, `exec sleep 100` and `set +m; sleep 100` each counts
  as running a command (an idle prompt does not). With main's check: failed,
  "not counted as running a command: [\"background job\", \"exec\", \"no job control\"]".
  Each check took 2.9–3.7 ms (load about 6 on 16 threads).
- `pty_says_when_its_shell_runs_a_command` (ADR 1230) still passes: an idle shell, a
  foreground `sleep`, Ctrl+C, and a bare `sleep` as the session's root (its own program:
  not a command).
- `sys::unix::program_name_tests`: a cut `comm` still names its program.

## Consequences
- Refresh Project, Open Folder, Quit and the close button all use the widened check (one
  function, `busy_terminals` in `workspace_refresh.rs`).
- A shell started through a wrapper that `exec`s another binary under a different name
  (some Nix wrappers) counts as busy: one question. Listed in the known limitations.
