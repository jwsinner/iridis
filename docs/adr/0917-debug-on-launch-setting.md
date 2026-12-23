# 0917 — The setting `debug.enable_on_launch`: on by default, a palette toggle, next launch

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for DBG-09, under spec §13.0 · **Tickets:** DBG-09 · **Related:** ADRs 0910, 0913

## Context
ADR 0910 puts `+D` on app launches. Some users will want plain VMs (comparing timings,
an emulator build that misbehaves with the flag, a habit of Run Plain).

## Decision
- `debug.enable_on_launch` in `settings.txt` (`on`/`off`), default **on**, written only
  when off (as the other boolean settings).
- Palette: **Toggle Debugger on Launch** (aliases include `+d`, `erl_debugger`,
  `attach`). It persists off the UI thread (`Settings::update`) and says in the status bar
  whether it applies now or from the next launch.
- It takes effect at the next launch: the emulator's flags cannot change in a running VM.
  The app that runs keeps its flags; the Debug view's reason (`Setting`) and Restart with
  Debugging cover it.
- Read at startup off the UI thread (like `credo.on_save`), set on the runtime service and
  the terminal panel (run configurations).

## Alternatives
- **Default off.** Rejected: the ticket's point is that the app is debuggable as it runs;
  the measured cost is nil (ADR 0916).
- **A per-project setting.** Deferred: no project-level settings file exists for runtime
  flags yet; the global one is enough for alpha.
- **A settings page row.** The settings UI is palette toggles today; it moves with the
  others when a settings page lands.

## Consequences
- `crates/ide-ui/src/settings.rs` (`Debug { enable_on_launch }`), action
  `ToggleDebugOnLaunch`.

## How to overrule
Change the default in `settings::Debug::default`.
