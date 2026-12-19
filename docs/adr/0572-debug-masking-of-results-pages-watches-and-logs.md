# 0572 — Masking of results, value pages, watches and log messages

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-05, under spec §13.0 · **Tickets:** DBG-05 · **Related:** ADRs 0103, 0294, 0524

## Context
G12: masked fields stay masked. Evaluation adds new ways to see a secret: an expression
that reads it (`account.password`), a page of a large value, a watch, a log message, an
error message (`raise inspect(account)`).

## Decision
- **Whole results.** A result whose expression ends in a secret name (`password`,
  `a.password`, `opts[:secret]`, `Map.get(m, :token)`, `Keyword.fetch!/2`, a pipe into
  those) is masked whole (`{'$iridis', masked, Kind}`, preview `*****`).
- **By key.** Every other result, variable page and watch value is bounded with the
  helper's `iridis_helper_term:bound/2` with `mask => true` (ADR 0294): secret keys,
  struct fields and keyword keys are masked, in every page. A page that would start inside
  a secret `{key, value}` pair is refused.
- **Secret values as text.** The strings a binding holds under secret names (secret-named
  variables, secret keys inside values; 4 to 4,096 bytes, at most 64) are replaced by
  `*****` in results' strings, previews, error messages and log messages
  (`iridis_dbg_eval:secrets/1`, `redact/2`). A false condition does not pay for it.
- **Logs.** Template interpolations that are secret expressions are written `*****`
  without being evaluated; the others are `inspect`ed from masked copies.
- Error messages are formatted from a masked copy of the exception.

## Consequences
- Masking stays best-effort by name (ADR 0103): a secret under an innocent name, or text
  derived from a secret (a hash, a substring), is not recognised.
