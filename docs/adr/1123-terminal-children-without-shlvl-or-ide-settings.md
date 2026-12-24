# 1123 — Terminal tabs start without the IDE's `SHLVL` or `IRIDIS_*` variables

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch L, under spec §13.0 · **Tickets:** hardening L (ZED-36) · **Related:** ADRs 0370, 1081

## Context
Zed users found `$SHLVL` starting at 2 in the integrated terminal and rising with every
reload (zed-industries/zed#33958, #16352; ZED-36). On main Iridis passed its own environment to
terminal tabs, with `TERM`, `COLORTERM` and `TERM_PROGRAM` adjusted. `SHLVL` from the
shell that launched Iridis therefore reached the tab, and the tab's shell added one more.
`IRIDIS_*` test and perf switches (`IRIDIS_TRUST_FOR_PERF`) leaked into the user's
programs too.

## Decision
`terminal_env` removes the inherited `SHLVL` and every inherited `IRIDIS_*` variable,
unless the spawn spec sets them itself. The user's own variables are untouched. A shell in a
tab starts at level 1, as in a new terminal window.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Remove `SHLVL` and `IRIDIS_*`** | Free | A terminal that looks like a new window | Prompt level right | None found |
| B. `SHLVL=0` | Free | Same in bash/zsh | — | Some prompts show `0` |
| C. A clean login environment | A login shell per tab | Loses variables the user exported before launching | — | Surprises terminal users |

## Tests
`crates/ide-term/tests/env.rs::terminal_children_start_without_shlvl_or_ide_settings`
(re-runs itself with `SHLVL=3`, `IRIDIS_TRUST_FOR_PERF=1` and a user variable). It failed on
main ("SHLVL reached the terminal").
