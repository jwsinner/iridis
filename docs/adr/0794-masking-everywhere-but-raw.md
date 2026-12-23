# 0794 — Secrets are masked in every entry, row, tree and copy; Raw is the program's text

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for O-01, under spec §13.0 · **Tickets:** O-01 · **Related:** DBG-07 (`iridis_helper_term:secret_words/0`), ADR 0793

## Context
Output carries secrets: params Phoenix does not filter, GenServer state, database URLs.
The acceptance says no redaction canary appears in a card, a tree or an entry copy.

## Decision
- The secret words are DBG-07's (`mask::SECRET_WORDS`, same normalisation: lowercase,
  `_ - . space` removed). `mask_text` masks `key: value`, `"key" => value`, `key=value`
  and URL passwords in any text drawn or copied; `term::parse` masks secret keys while it
  parses (and URL values), so trees never hold them. The helper masks its own terms.
- Copy on an entry copies its lines masked. **Raw** shows and copies the program's own
  text unmasked: it is what the program printed to the user's own console, and the ticket
  requires it identical to the input.
- Corpus tests open every entry, fold and tree on both Elixir versions and assert that no
  `O01CANARY-*` string reaches any drawn or copied text.

## Alternatives considered
- **Mask Raw too.** Rejected: Raw must be identical to the input; masking would make it a
  second, different text.
- **Mask only values under known keys in terms.** Rejected: URLs with passwords appear
  under non-secret keys (`storage.database_url` is caught by the key, but logs also print
  bare URLs).

## Why
One masking rule set shared with the debugger, applied at every exit point except the one
that must be exact.
