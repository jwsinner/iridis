# 0958 — The local Hex repository's environment overrides an inherited `HEX_OFFLINE` and `HEX_MIRROR`

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch B, under spec §13.0 · **Tickets:** F-03a, C-13 · **Related:** ADRs 0620, 0624, 0951

## Context
The journey suite's `new-project` journey and the `mid-fetch` crash case fetch `jason`
from a local Hex repository on 127.0.0.1 (`xtask/src/journeys/hexrepo.rs`): a private
`HEX_HOME` whose `hexpm` repository points at the local server.

The project's rules ask that everything run with `HEX_OFFLINE=1` so hex.pm is never
contacted. When the suite itself ran under `HEX_OFFLINE=1`, both cases failed:

- `new-project`: "no visible element matched id:fetch-compile within 180 s";
- `mid-fetch`: "Mix never requested the jason tarball".

The fetch view showed the cause: `** (Mix) Hex is running in offline mode and the
registry entry for package jason is not cached locally`. The IDE's Mix inherited the
shell's `HEX_OFFLINE=1`, so Hex never asked the local repository. With a fresh private
`HEX_HOME`, there is no cache to fall back on.

`HEX_MIRROR`, when set, overrides the `hexpm` URL. An inherited mirror would send the
same fetches to that mirror instead of the local server.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `HexRepo::env()` sets `HEX_OFFLINE=0` and `HEX_MIRROR=<local URL>`** | — | the suite passes the same with or without the shell's Hex settings | — | none: every Hex URL then names 127.0.0.1 |
| B. Document "run the journeys without `HEX_OFFLINE`" | — | a false failure for anyone who follows the offline rule | — | a forgotten variable looks like a product bug |
| C. Remove `HEX_OFFLINE` and `HEX_MIRROR` from the IDE's environment | — | the same as A | — | harder: the harness spec only adds variables |

## Decision
A. `HEX_OFFLINE=0` is safe here: the private `HEX_HOME` points `hexpm` at the local
server, and `HEX_API_URL`, `HEX_BUILDS_URL` and now `HEX_MIRROR` name the same server.
Hex reads `0` as false (checked with `mix hex.config offline`). The other fixtures still
fetch with `HEX_OFFLINE=1` and the `~/.hex` cache.

## Consequences
- `new-project` and `mid-fetch` pass under `HEX_OFFLINE=1`. Hardening batch B ran every
  repeat that way.
- This was a harness bug, not a product bug: the IDE showed Hex's error correctly.

## How to overrule
Remove the two variables from `HexRepo::env()`. Then run the suite without `HEX_OFFLINE`
and `HEX_MIRROR` in the environment.
