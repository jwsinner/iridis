# 0103 — Secret masking in state snapshots: by field name, in the helper, best-effort

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for A-12, under spec §13.0 (lead agent reviews) · **Tickets:** A-12 (input to RT-03; G12)

## Context
Spec §8.8.2: common secret field names are masked; masking is best-effort and documented as
such; state snapshots are local, explicit, not logged and not persisted. Typical Elixir
state holds secrets as map keys (`%{password: …}`), struct fields
(`secret_key_base`), keyword/proplist entries (`[token: …]`) and URLs with credentials
(`ecto://user:pass@host/db`).

## Research
- Masking on the host would mean the secret crosses the socket and sits in IDE memory; in
  the helper it never leaves the VM.
- Name matching after normalisation (lowercase; `_`, `-`, `.`, space removed) catches
  `api_key`, `apiKey`, `API-KEY`, `x-api-key`, `secret_key_base`, `access_token`,
  `db_password` with one substring search (`binary:compile_pattern/1`, compiled once per
  request worker; 18 fragments).
- False positives are cheap (the user sees `masked` and can request an unmasked snapshot);
  false negatives are the risk, hence "best-effort".

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **In the helper, during bounding: values of map keys and `{Key, Value}` pairs whose atom/binary key matches a secret fragment become `{'$iridis', masked, Kind}`; URL userinfo passwords in any binary become `*****` (`masked_url`); `unmask: true` per request turns it off** | Same pass as bounding; one compiled pattern | One place, tested on a fixture (`OtpLab.Vault`) | Masked values show their type ("binary, masked"); snapshot header shows the count | Misses secrets under innocuous names, in charlist keys, positional records, or inside opaque binaries |
| On the host before display | — | — | — | Secret crosses the channel and lives in IDE memory |
| Value-based detection (entropy, key formats) | Costly per binary | Unpredictable | Surprising masks | Still incomplete |

## Decision
Masked fragments: `password passwd passphrase pwd secret token apikey privatekey privkey
accesskey authkey signingkey encryptionkey credential cookie authorization bearer salt`.
Keys considered: atoms and binaries up to 64 bytes, in maps (including structs) and as the
first element of 2-tuples (keyword lists, proplists). The first URL in a binary has its
password replaced. `StateSnapshot::masked` counts masked values; the response's `masked`
field and the UI say masking is best-effort. Unmasking is a per-request option the GUI must
gate behind an explicit user action. Neither side logs or persists snapshots; the helper
never echoes crash reasons (they may contain state).

## Reasoning
Performance: no extra pass. Developer experience: deterministic, name-based rules that a
user can predict. UI polish: masks keep the type visible.

## Consequences
Documented limits (also in `crates/ide-runtime/README.md`): secrets under other names,
charlist keys, record fields by position, secrets embedded in larger strings other than URL
passwords, and process dictionaries are not masked.

## How to overrule
Extend `secret_words/0` in `iridis_helper_term.erl` (rebuild beams with `cargo xtask
helper`); or move masking to the host (not recommended: see above).
