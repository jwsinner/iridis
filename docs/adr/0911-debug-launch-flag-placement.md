# 0911 — How `+D` is added: in front of the effective `ERL_AFLAGS`, once, by one pure function

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for DBG-09, under spec §13.0 · **Tickets:** DBG-09 · **Related:** ADRs 0551, 0910

## Context
The IDE already uses `ERL_AFLAGS` to load its runtime helper (`-pa … -s iridis_helper
start`, appended to the user's value; the helper restores the user's value for child
VMs). The user may have their own flags in `ERL_AFLAGS`, `ERL_ZFLAGS` or
`ELIXIR_ERL_OPTIONS`, possibly `+D` already, and possibly an `-extra` that makes `erl`
treat everything after it as plain arguments. DBG-10 had a private `with_debugger` in
`ide-ui`; run configurations, the runtime service and the gated tests now all need the
same rule.

## Decision
`ide_runtime::helper::debug_launch` holds the rule as pure functions:

- `plan(wanted, otp_major, otp_full) -> Result<(), NoDebug>`: wanted and OTP ≥ 29, or why
  not (`Setting`, `Plain`, `Otp(version)`).
- `apply(spec, plan) -> (spec, DebugFlag)`: `Present` if `+D` is already a token of
  `ERL_AFLAGS`, `ERL_ZFLAGS` or `ELIXIR_ERL_OPTIONS` (nothing added); otherwise `+D` goes
  **in front of** the effective `ERL_AFLAGS` (the spec's own value, else the inherited
  one), so a trailing `-extra` in the user's value cannot swallow it. `Added` / `Off(why)`
  is recorded on the run (`Slot::debug_flag`) for the Debug view.
- The user's variables are never replaced, only extended. `ELIXIR_ERL_OPTIONS` is left
  alone: it reaches `erl` after `ERL_AFLAGS`, so adding there could land after an
  `-extra` too.

`RuntimeService::start_with`, the terminal's run configurations and
`crates/ide-debug/tests/running_app_elixir.rs` call the same two functions.

## Alternatives
- **Append `+D` to the end of `ERL_AFLAGS`.** Rejected: an `-extra` in the user's value
  turns it into a plain argument; the emulator then starts without the debugger.
- **`ERL_ZFLAGS`.** Rejected: it is the variable users set for "my extra flags last"; the
  IDE would compete with it.
- **Pass `--erl "+D"` to `elixir`/`iex`.** Rejected: `mix phx.server` is started through
  `mix`, and custom commands may not be Elixir scripts; the environment reaches all.
- **Keep the function in `ide-ui`.** Rejected: tests in `ide-debug` must build launches the
  way the IDE does without a GPUI build.

## Consequences
- One place decides the flag; its unit tests cover ordering, `Present` and the OTP check.
- A user flag `+D` is respected and reported as `Present`.

## How to overrule
Change `debug_launch::with_flag` (placement) or `FLAG_VARS` (detection).
