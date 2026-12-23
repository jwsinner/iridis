# 1005 — The generators' scratch copy keeps the project's secret files only while a preview runs

**Status:** accepted · amends ADRs 0510 and 0624
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch D, under spec §13.0 · **Tickets:** C-17, F-03a · **Related:** ADR 0510 (the scratch mirror), ADR 0624 (redaction canaries)

## Context
The generators run in a scratch copy of the project under the IDE's cache (ADR 0510).
The copy is kept between previews so the next one copies only what changed, and is swept
after 14 days unused. It therefore held a second copy of the project's `.env` and
`config/*.secret.exs` for up to 14 days. ADR 0624 found this and excluded the mirror from
the redaction scan. Generators may need these files: `dev.exs` often imports
`dev.secret.exs`, and a `runtime.exs` may read `.env`.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Copy secret files afresh for every preview, never record them in the mirror, and delete them when the preview's scratch is released; list them first in `<entry>/secrets`, so copies a crash left are deleted by the next prepare of any project** | a few small files copied per preview | generators see the same project as before | — | after a crash, a copy stays until the next preview of any project, or the 14-day sweep |
| B. Leave the secret files out of the copy | — | a generator fails if config imports them (`import_config "dev.secret.exs"`) | — | breaks real projects |
| C. Symbolic links to the project's files | none | — | — | a generator writing one would write the project before Apply (G9) |
| D. Shorten the sweep to hours | the next preview copies the whole project again | slower previews | — | still keeps them for hours |

## Decision
A (`ide-mix/src/generators/scratch.rs`). Secret files are named by `holds_secrets`:
`.env`, `.env.*`, `.envrc` and `*.secret.exs`, at any depth. The preview's change set
holds the bytes a generator wrote, so deleting the copies after the run loses nothing
for Apply.

## Consequences
- Unit test `secrets_are_copied_for_the_run_only`: there during the run and part of the
  change comparison; absent from `mirror`; deleted on drop; copied again next time; crash
  leftovers deleted by the sweep.
- The redaction scan (`xtask/src/journeys/redact.rs`) no longer skips the mirror, so a
  canary left there fails the journeys and crash cases (`mid-generate` included, which
  kills a preview and previews again after the restart).
- ADR 0510's "kept between previews" no longer covers these files. ADR 0624's finding
  about the mirror is resolved.

## How to overrule
Make `holds_secrets` return false. The mirror then keeps them again, and the redaction
scan fails until it skips the mirror again.
