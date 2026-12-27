# 1430 — Iridis is licensed under Apache-2.0, with DCO sign-off for contributions

**Status:** accepted
**Date:** 2026-12-27 · **Decided by:** founder (licence); lead (contribution policy, under spec §13.0) · **Tickets:** F-02 · **Related:** ADR 0021, spec D2, tickets §9 items 6 and 7

## Context
The repository has been public since 2026-12-24 with no LICENSE file, so the code was "all
rights reserved". People could read it but not use, change or share it. Every crate's
`Cargo.toml` said `LicenseRef-Proprietary`. Before the IDE is announced more widely, it
needs a licence and a way to take outside contributions.

## Options considered
- **Apache-2.0:** permissive, with an explicit patent grant. It is the Elixir ecosystem's
  norm (Elixir, Phoenix, Expert), Linux distributions and Homebrew package it, and
  contributing under it is simple. Anyone may fork it, including into a closed product.
- **MIT:** the same, but with no patent grant.
- **MPL-2.0:** changes to the project's own files must be shared, but a fork can add
  closed files around them.
- **GPL-3.0 (Zed's choice):** forks must stay GPL. Selling other licences keeps working
  only while one party holds all the copyright, so it needs a CLA.
- **FSL-1.1-ALv2:** source-available. No use that competes with the project is allowed,
  and each release becomes Apache-2.0 two years later. It isn't OSI open source.
- **BSL-1.1:** source-available, with a use grant the project writes and a change to an
  open licence after at most four years.
- **Stay closed** with the source visible.

The founder's comparison also weighed two points:
- A licence can be loosened later but never taken back from a release.
- Copyright in AI-generated code is unsettled (US Copyright Office, 2025; *Thaler v.
  Perlmutter*). That weakens what any restrictive licence would protect. A trademark on the
  final name doesn't depend on it.

The dependencies allow every option: they are permissive or MPL-2.0, and each GPL or
LGPL entry is an alternative in a dual-licensed crate.

## Decision
- **Licence (founder, 2026-12-27):** Iridis, including the Erlang helper and debug
  engine (`helper/`) and the ExUnit formatter (`formatter/`), is licensed under the
  Apache License 2.0.
  - `LICENSE` holds the unmodified text from apache.org (md5 `3b83ef96387f14655fc854ddc3c6bd57`).
  - `NOTICE` names "The Iridis Authors".
  - The workspace `license` field is `Apache-2.0`.
  - Iridis' own fixtures in `fixtures/manifest.toml` are marked `Apache-2.0 (Iridis)`.
- **Contributions (lead):** contributions use the DCO (`Signed-off-by`, `git commit -s`).
  There is no CLA: with Apache-2.0 the project doesn't need to relicense, and section 5
  already licenses contributions inbound = outbound.
- **Contributor rules:** `CONTRIBUTING.md` repeats the code-provenance rules the
  project already follows: no GPL-family code, Zed's GPL source, or Vim and Neovim
  source; dependencies limited by `deny.toml`; git run only as a program.

## Consequences
- `cargo deny` is unchanged. `[licenses.private] ignore = true` still skips the
  unpublished workspace crates, and only the comment changed. The third-party notices
  generator already skips workspace crates.
- **Not yet in the downloads:** the demo packages ship `THIRD-PARTY-NOTICES.txt` but not
  `LICENSE`. As licensor, the project isn't obliged to include it, but adding it to the
  Linux, Windows and macOS packages is a small follow-up for the next rebuild.
- **The name:** Apache-2.0 §6 grants no trademark rights. "Iridis" is still a working
  name (F-02's trademark check is open).
- Spec D2 ("licensing later") is superseded for the licence. Distribution stays an alpha.
