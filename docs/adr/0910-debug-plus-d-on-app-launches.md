# 0910 — `+D` on every app VM the IDE starts (OTP 29+), behind `debug.enable_on_launch`

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for DBG-09, under spec §13.0 · **Tickets:** DBG-09 · **Related:** ADRs 0494, 0523, 0551, 0911, 0912, 0916, 0917

## Context
OTP 29's `erl_debugger` works only in an emulator started with `+D`; the flag cannot be
turned on later. Before DBG-09 only Debug (ADR 0551) started the VM with it, so a Run
(or `iex -S mix`, or a Phoenix server from a run configuration) had to be stopped and
started again to debug: the warm VM, its ETS state and the user's IEx history all lost.
OTP 27 and 28 refuse the flag outright ("bad flag"), so it must never reach them.

`+D` alone instruments nothing: the emulator only accepts breakpoint-capable code
(compiled with `beam_debug_info`), which the debug agent produces on demand for the
modules that have breakpoints (ADR 0523). Measured on the `phoenix` fixture with the
engine attached and nothing instrumented, a `+D` VM serves requests at the floor's
latency (ADR 0916: 0.99–1.00 x-floor).

## Decision
The IDE starts every VM that runs the user's app with `+D` when the project's OTP is 29
or later and the setting `debug.enable_on_launch` is on (the default):

- **Run** and **Run in IEx** (the RUN console, the toolbar, the palette): `+D` with the
  runtime helper, so Debug can attach later (ADR 0912).
- **Run configurations** that boot the app (`mix phx.server`, `mix run --no-halt`,
  `iex -S mix …` other than `test`; `terminal::panel::boots_app`): `+D` in their terminal.
  They have no runtime helper today, so the debugger cannot reach them yet (Not landed);
  the flag is there so that remote attach (DBG-11) needs no restart either.
- **Debug** always asks for `+D` (as before), whatever the setting.

Not given `+D`: **Run Plain** (no helper, by definition the plain VM), **test runs**
(DBG-08 starts its own debug test VM; plain `mix test` stays plain so its timings are the
user's), and **compile/scratch VMs** (the C-08 warm compile, Expert, Credo, Dialyzer, the
macro and eval scratch VMs). C-08's warm-on-open only compiles; `+D` changes the
emulator, not the code, so its build output serves Run and Debug alike.

The check is the toolchain's detected OTP major (`Toolchain::versions.otp`): below 29, or
unknown, no flag, and the run records `Off(Otp(version))` so Debug can say why.

## Alternatives
- **`+D` only for Debug (status quo).** Rejected: every "debug this" on a running app is a
  restart, the ticket's whole point.
- **`+D` on every VM, test and compile VMs included.** Rejected: no benefit (nothing
  attaches to a compile VM) and any future cost of the flag would land on the build path.
- **Ask on each Run.** Rejected: a dialog on the hottest action; the setting covers the
  user who wants plain VMs.
- **Turn the debugger on later via `erl_debugger:register/0` without `+D`.** Not possible:
  the emulator refuses breakpoint instructions without the flag.

## Consequences
- A Run on OTP 29 is debuggable as it runs. A Run on OTP 27/28 behaves as before.
- Run configurations get the flag but cannot be attached to until they run with the
  helper (Not landed).
- Users who need a VM without `+D` turn the setting off (ADR 0917) or use Run Plain.

## How to overrule
Default `debug.enable_on_launch` to off in `crates/ide-ui/src/settings.rs`; or narrow
`runtime_ui::wanted_flag` / `terminal::panel::boots_app`.
