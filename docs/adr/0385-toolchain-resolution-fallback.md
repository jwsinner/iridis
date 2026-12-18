# 0385 — Resolution falls back to a pair in `~/.elixir-install` when nothing usable is found otherwise; every spawned process gets its PATH from that toolchain

**Status:** accepted
**Date:** 2026-12-18 · **Decided by:** C-14 lane (Claude) under spec §13.0 · **Tickets:** C-14 (extends ADRs 0051 and 0370)

## Context
After an install, Iridis has to use the new toolchain for everything it starts (Mix jobs,
tests, Run, IEx, Expert, the probe, the formatter) without the user editing a shell file.
It must also find a pair the official installer made, and an existing asdf, mise,
Homebrew or `PATH` toolchain must keep winning ("found and used as is").

ADR 0051's `ide_mix::resolve` produces a `Toolchain` whose `env` puts the resolved bin
directories first on `PATH`; every spawn in the IDE goes through `Toolchain::command` /
`apply_env`. ADR 0370's `launch_env` fixes the process `PATH` at startup on macOS from
files. Its "layers" list anticipated this one.

## Research
- The `~/.elixir-install` layout is versioned (`installs/otp/<v>`, `installs/elixir/<v>-
  otp-<M>`); there is no "current" link, so picking a directory means picking a version.
  Adding all of them to the process `PATH` (as `launch_env` does for Homebrew) would be
  ambiguous.
- `ide_mix::resolve` with `MethodConfig::Explicit { elixir, erl }` resolves given paths,
  with the same checks, probes (trusted) and `env` as the other methods.
- Cost: listing two directories and reading one small file per install (`VERSION`,
  `releases/<M>/OTP_VERSION`); measured 0.37 ms p50 for the whole untrusted resolution
  with fallback (ADR 0384).

## Alternatives
- **A. A fallback layer after ADR 0051's own resolution, used only when that found nothing
  usable and the method is Auto or Inherited** (chosen).
- **B. Prepend the newest install to the process `PATH` in `launch_env`.** Would shadow a
  project's asdf/mise versions and Homebrew, and picks a version without the project.
- **C. Make the install directory a first-class `Method` choice in ide-mix's resolver.**
  Same effect, but moves C-14's layout knowledge into ide-mix; can be done later.

## Decision
- `ide_toolchain::resolve::resolve(sup, req, layout)`: run `ide_mix::resolve`. If the
  result is usable, or the user chose a method explicitly (Explicit, mise, asdf), return
  it unchanged. Otherwise list the installs and pick the best complete pair for the
  project's request (score: Elixir matches the request, OTP matches, in the support
  window, the Elixir build's OTP equals the OTP, then newest), and resolve it with
  `MethodConfig::Explicit` and no login shell.
- When it is usable: each tool's method is `Method::Installed` (shown as
  `~/.elixir-install`), and a `UsingInstalled` problem explains why — Info normally,
  Warning (with the fix) when the project declared versions that its manager did not
  provide.
- `ide-ui`'s `services.rs` calls this for the trusted pipeline, the re-probe and the
  untrusted static resolution (`services::resolve_toolchain`), so the status bar, About,
  Mix, tests, Run, IEx and Expert all use the same `Toolchain`, its `env` included. After
  an install, the workspace reopens the project's services (ADR 0387).
- Untrusted projects: the fallback reads files only, like the rest of untrusted
  resolution (asserted: 0 spawns).
- `launch_env` (ADR 0370) is unchanged; its doc lists this as layer 4.

## Reasoning
"Found and used as is": the fallback cannot change any setup that already worked, since
it only runs when the first resolution found nothing usable. One resolution path keeps
every spawned process consistent.

## Consequences
- Tests: `doctor/tests.rs` `installed_toolchain_is_used_as_fallback` (PATH starts with the
  install's Elixir bin, then OTP bin), `existing_path_toolchain_is_used_as_is`; the gated
  clean-account test runs `mix test` through the trusted fallback (22 passed).
- A user whose shell `PATH` has a broken Elixir (found but unusable) also gets the
  fallback, with the first resolution's errors in the detail.

## How to overrule
Call `ide_mix::resolve` directly in `services::resolve_toolchain` to drop the fallback.
