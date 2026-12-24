# 1330 — Once Iridis is ending, only Ctrl+C pressed again cuts it short

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AF, under spec §13.0 · **Tickets:** hardening AF (independent review of batch AC, finding 1) · **Amends:** ADR 1300 (decision 4) · **Related:** ADRs 0211, 1331–1334

## Context
ADR 1300 made a second ending signal exit at once (`_exit(128 + signal)`, signal-hook's
conditional shutdown armed by the first one), so that a stuck end could be cut short the
way a double Ctrl+C cuts short most terminal programs. The review found that the commonest
way of ending Iridis from a terminal sends two signals by itself:

- **Closing the terminal window.** The pseudo-terminal hangs up and the kernel sends
  `SIGHUP` to the session leader, the shell. An interactive bash (zsh alike) passes `SIGHUP`
  on to every job (`hangup_all_jobs`) and exits; when the session leader exits, the kernel
  (`disassociate_ctty`) sends `SIGHUP` again to the foreground process group it had when the
  terminal hung up. Iridis, the foreground job, gets two `SIGHUP`s a few milliseconds apart
  (the reviewer's trace: `SI_USER`, then `SI_KERNEL`, then `exit_group(129)`).
- **A logout with `SendSIGHUP=yes`** (logind): `SIGTERM`, then `SIGHUP`.

The second one ended Iridis before the first one's end had kept anything.

Reproduced with three new crash cases on main's code (d0ffff7):

| Case | Main |
|---|---|
| `sighup-twice-mid-edit` (`kill -HUP` twice, 3 ms apart) | "the app ended by the signal itself (exit status: 129); the next start offered no unsaved text" |
| `sigterm-then-sighup-mid-edit` (2.5 ms apart) | the same |
| `terminal-closed-mid-edit` (Iridis the foreground job of `bash -i` in a pty, the terminal closed) | the same in 2 runs of 3; the third passed: the two `SIGHUP`s arrived before Iridis handled the first, and the kernel merged them |

A first version of the terminal case passed every time on main: `script` runs `$SHELL -c`,
and with `/bin/sh` (dash) as the session leader nothing passes the hangup on, so there was
one `SIGHUP`. The case now `exec`s bash so the interactive shell leads the session, as a
terminal window's shell does.

## Decision
1. **The signal thread decides, not the handler.** Signal-hook's iterator (its self-pipe) is
   the only handler. The first `SIGTERM`, `SIGHUP` or `SIGINT` wakes the app, which keeps the
   work and quits (ADR 1300), and starts the 4 s budget on a thread of its own.
2. **Later signals are ignored, logged** ("system end: SIGHUP 5 ms after the first signal:
   already ending"), except one: **`SIGINT` 1 s or more after the first signal exits at
   once** (`_exit(130)`). That is Ctrl+C pressed again by someone waiting on a stuck end.
   A `SIGINT` sooner than that is the same press delivered twice (a wrapper such as `timeout`
   forwards it to a group that the terminal signalled already).
3. **The 4 s budget is unchanged**: whatever ends Iridis, it exits by then.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Only Ctrl+C again, after 1 s, exits at once (chosen)** | No cost; the end takes 0.1–0.6 s | A closed terminal or a logout keeps the text; a second Ctrl+C still works | — | A real second Ctrl+C within 1 s is ignored: the end is done in well under 1 s anyway, and the budget bounds it |
| B. Any second signal after a delay (e.g. 1 s) | Same | `SIGHUP`'s second copy is ms behind the first, so this works too | — | logind's `SIGTERM` then `SIGHUP` can be further apart, and a `kill` repeated by a supervisor would still cut the end short |
| C. Ignore every second signal; only the budget exits | Same | No way to stop a stuck end but `kill -9` | — | — |
| D. Tell the kernel's `SIGHUP` apart by `si_code` (`SI_KERNEL`) | — | Needs `SA_SIGINFO` handlers of our own instead of signal-hook | — | bash's copy is `SI_USER`, the same as a person's `kill -HUP` |
| E. Leave it (ADR 1300) | — | Closing the terminal Iridis was started from loses the newest text most of the time | — | Data loss |

## Tests
- Crash cases `sighup-twice-mid-edit`, `sigterm-then-sighup-mid-edit`,
  `terminal-closed-mid-edit` (Linux; `App::start_in_terminal`: `script` from util-linux runs
  `exec bash --norc --noprofile -i`, which runs Iridis as its foreground job with the
  driver's input and output on FIFOs; `close_terminal` kills `script`, so the pty hangs up).
  **Main:** as in the table above. **Now:** each exits with status 0 in 0.2 s, the log says
  the second `SIGHUP` came "0 ms" or "5 ms after the first signal: already ending", and the
  next start offers the text.
- `sighup-mid-edit` and `sigterm-mid-edit` pass unchanged.
- `system_end::unix::tests::only_ctrl_c_pressed_again_exits_at_once`.
- macOS: `check-macos`; founder steps in `docs/demo/README-macos.md` ("Review of the system
  end (hardening AF)").
