# 0551 — Debug starts the app through the runtime service with `+D`, OTP 29 or later

**Status:** accepted
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-10, under spec §13.0 · **Tickets:** DBG-10 · **Related:** ADRs 0520, 0525, 0534, G9

## Context
The DBG-02 engine needs OTP 29's `+D` emulator flag, which enables the `erl_debugger`
module. The app must also run under the instrumented runtime helper (C-02), whose DEBUG
lane the session binds. Users start apps four ways:
- Run, or the toolbar's play button: `RuntimeService`, `mix phx.server` or
  `mix run --no-halt`.
- Run configurations: C-06, which runs a bare PTY.
- The Phoenix server.
- The warm VM: C-08, compile only, with no long-lived VM.

## Research
- `RuntimeService::start` already spawns through `RuntimeRun` with the helper in
  `ERL_AFLAGS` (`ide_runtime::helper::effective_erl_aflags`). The DEBUG lane comes from
  `take_debug_lane` after the helper attaches.
- `+D` is an emulator flag. In `ERL_AFLAGS` it applies to every `erl` the command starts,
  including Mix's own VM, which is the app. OTP 27 and 28 reject `+D`
  ("bad flag"), so the version must be checked before starting.
- C-06 configurations spawn a PTY without the helper, so they cannot be debugged that way.
- G9: nothing from an untrusted folder runs. `mix_context()` refuses before trust.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `RuntimeService::start_with(Launch { debug, custom })`: `+D` prepended once; run configurations as a custom spec** | Same start path as Run | One code path for app, Phoenix and run configurations | The console and Debug panel are the ones Run uses | — |
| B. A separate debug runner | A second VM manager | Two lifecycles | Two consoles | Drift |
| C. Attach to an already running app | No restart | Needs `+D` on every run | — | `+D` cost when not debugging (DBG-09 decides) |

## Decision
- **A.**
  - Debug (toolbar bug button, palette "Debug", F5 when nothing is paused) runs the
    project's app through `RuntimeService::start_with` with `Launch { debug: true }`.
  - `debug_ui::launch::with_debugger` prepends `+D` to the spec's `ERL_AFLAGS`, once.
  - The run's slot remembers `debug`. When the helper attaches, `take_debug_link` hands
    the client and the DEBUG lane to `DebugService::bind`.
- **Run configurations:** the dialog has a Debug button per row. It builds the
  configuration's `CommandSpec` (`ide_mix::run_config::command_spec`, with secrets) and
  passes it as `Launch.custom`, so it runs under the helper with `+D`. If secrets are
  missing, it asks the user to Run the configuration once.
- **Order of checks:**
  1. Trust (G9). The panel shows "Trust Folder…".
  2. OTP ≥ 29 (`launch::otp_check`). The panel says "The debugger needs OTP 29 or later"
     and names the version found. Its Open Toolchain… button opens the C-14 page.
  3. An app already running without the debugger. The panel offers Restart with Debugger,
     which stops the run and starts Debug when it has stopped.
- **The warm VM** (C-08) is compile-only, so there is nothing to attach to. It is not a
  launch path.
- Attaching to a running app (C) waits for DBG-09, which decides whether `+D` becomes the
  default for every launch.

## Consequences
- One VM manager. The console, Stop and the run's lifecycle are Run's own.
- The Detach button leaves the app running. "Attach Again" rebinds while the run lasts.

## How to overrule
Pick B. `debug_ui::launch` and the `Launch` struct are the only seams.
