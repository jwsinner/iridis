# 0383 — Which pair to install: the project's versions when it declares them (as a suggestion), else the newest pair of the support window; compatibility from Elixir's table; Expert support shown

**Status:** accepted
**Date:** 2026-12-18 · **Decided by:** C-14 lane (Claude) under spec §13.0 · **Tickets:** C-14

## Context
The doctor offers one Install action. It has to pick an OTP and an Elixir that work
together, that Expert supports, and that match what the project asks for in
`.tool-versions`, `mise.toml` or `.elixir-version`. G9: an untrusted project's files may
only suggest; installing is the user's action.

## Research
- **Elixir ↔ OTP** (Elixir's compatibility table, hexdocs "Compatibility and
  deprecations", 2026-12): 1.20: 27–29; 1.19: 26–28; 1.18 and 1.17: 25–27; 1.16 and 1.15:
  24–26; 1.14: 23–25 (26 from 1.14.5); 1.13: 22–24 (25 from 1.13.4); 1.12: 22–24; 1.11:
  21–23 (24 from 1.11.4); 1.10: 21–22 (23 from 1.10.3).
- **Which Elixir zip**: releases publish `elixir-otp-<M>.zip` for each supported OTP
  major; the official installer picks the zip of the installed OTP major, capped at the
  newest the minor is built for.
- **Expert v0.2.6** (ADR 0050): Elixir ≥ 1.15.3 on OTP ≥ 25; OTP 27 has a known memory
  caveat with its engine.
- **Version-file forms**: asdf `.tool-versions` (`elixir 1.19.7-otp-28`, `erlang
  28.5.0.10`, `ref:`, `path:`, `system`), mise (`[tools] elixir = "1.19"`, `latest`),
  `.elixir-version` (one version). ide-mix already parses the first two (ADR 0051);
  `request.rs` adds `.elixir-version` and the `-otp-N` suffix.

## Alternatives
- **A. Project request first (prefix match against the catalog), else the window's newest
  tested pair** (chosen).
- **B. Always install the newest pair.** Ignores the project; its `mix.exs`/lock may need
  older versions.
- **C. Install exactly what is written, without resolving prefixes.** `elixir 1.19` would
  be unresolvable.

## Decision
`select::select(&Requested, &Catalog)`:
- Nothing requested (or `system`): `WINDOW[0]`, today Elixir 1.20.5 on OTP 29.2 (the pair
  Iridis and Expert are tested with).
- Both requested: each a component-prefix match (`28` matches 28.5.0.10, exact entries win
  over prefixes), newest match; refused if Elixir's table says the pair is incompatible.
- Elixir only: its `-otp-N` suffix if given; else the window's OTP for that minor; else
  the newest OTP in its compatible range.
- OTP only: the newest window Elixir that supports it.
- `ref:`, `path:` and similar: not installable; shown as such.
- The Elixir zip is `-otp-min(otp major, newest major for the minor)`; using an older
  build than the OTP is a warning, not an error.
- Warnings, shown on the confirmation: outside the support window, Expert unsupported
  (older than 1.15.3 or OTP < 25), the OTP 27 caveat.
- The offline catalog is the pinned set (ADR 0381). A request it cannot satisfy shows
  "Find <request> and install…", which fetches the publishers' version lists after the
  click, then selects and shows the plan.
- **G9**: the request only changes which pair the button offers and its label
  ("Suggested by .tool-versions"). Reading version files spawns nothing; nothing installs
  without the click and the confirmation.

## Reasoning
Matching the project avoids "works in Iridis, fails in CI". Prefix matching follows how
asdf and mise interpret short versions. Defaulting to the tested pair maximises the
chance that Expert, the probe and the formatter work on first open.

## Consequences
- Unit tests cover the default, both/one-sided requests, prefixes, `-otp-N`, the
  compatibility refusals, the zip choice and Expert warnings.
- Elixir's table is copied into `compat.rs`; a newer unknown minor uses the newest known
  range until the table is updated.

## How to overrule
To always install the window pair, call `select` with `Requested::default()`. To change
the default pair, edit `ide_mix::WINDOW` (ADR 0050).
