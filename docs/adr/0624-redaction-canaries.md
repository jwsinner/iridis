# 0624 — Redaction is checked with seeded canaries: unique values in the inherited environment, `.env` and `config/dev.secret.exs`, then every file the IDE wrote is scanned for them

**Status:** accepted
**Date:** 2026-12-19 · **Decided by:** implementing agent for F-03a, under spec §13.0 · **Tickets:** F-03a · **Related:** ADRs 0620, 0621; F-05a (Export Diagnostics)

## Context
Spec §9.2 says no secrets may appear in crash reports, saved run configurations, logs or
telemetry. F-03a asks for proof with seeded canaries.

The IDE inherits secrets in practice in three places:

- the environment (`SECRET_KEY_BASE`, `DATABASE_URL` with a password, cloud and CI
  tokens);
- `.env` files;
- `config/*.secret.exs`.

The IDE passes the environment on to Mix, IEx, the terminal and Expert, which is correct:
the user's app needs it. It must not copy any of it into its own files.

## Research
- **Canary tokens** (Thinkst) are unique strings whose appearance anywhere proves a leak,
  with no false positives from a pattern.
- **GitHub secret scanning** and **truffleHog** match known formats. Those miss secrets
  with custom formats, and they flag test data.
- **Where the IDE writes:**
  - its data directory (`IRIDIS_DATA_DIR`): the settings, trust store, session, run
    configurations, caches, recovery snapshots, Expert and runtime logs, and traces;
  - its stderr log.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. One tag per harness run (`F03ACANARY<pid><time>`) in six environment variables, `.env` and `config/dev.secret.exs`; after every journey, crash and soak run, scan each run's data directory and `app-*.log` byte-wise for the tag** | A byte scan of a few MiB | One `redaction` row in every report; a hit names the file and line | — | Only what the journeys exercised is covered |
| B. Regex scans for secret formats | — | False positives | — | Misses custom formats |
| C. Review log call sites by hand | — | Not repeatable | — | — |

## Decision
- **A.** `xtask/src/journeys/redact.rs` seeds the canaries:
  - environment variables: `SECRET_KEY_BASE`, `DATABASE_URL`
    (`ecto://postgres:<canary>@localhost/app_dev`), `AWS_SECRET_ACCESS_KEY`,
    `GITHUB_TOKEN`, `HEX_API_KEY` and `STRIPE_SECRET_KEY`;
  - files: `.env` and `config/dev.secret.exs`.
- Every command ends with a `redaction` case, which fails on any hit.
- The projects themselves are not scanned, because the canaries were seeded there.
  Recovery snapshots are scanned: journeys never type a canary.

## Findings
- **No canary was found in logs, settings, the trust store, session, run state, traces or
  recovery data** across all journeys and crash cases.
- **The generators' scratch mirror (ADR 0510) copies the project's `.env` and
  `config/*.secret.exs`** into `<cache>/generators/<folder>-<hash>/w`. It is kept for up
  to 14 days.
  - This is a working copy of the project, which generators need: `dev.exs` commonly
    imports `dev.secret.exs`. It is not a log or report, so the scan skips it.
  - Export Diagnostics (F-05a) must never bundle `<cache>/generators`. Checked after
    F-05a merged: `ide-diag` bundles named files only (about, system, toolchain, trace,
    the logs, settings and keymap), never a cache directory.

## Consequences
- A future log line that prints the environment, a run configuration that stores it, or a
  recovery snapshot of a `.env` buffer would fail the case.
- Export Diagnostics writes where the user saves. Its redaction has its own tests in
  `ide-diag` (ADR 0632). The journeys do not drive its save dialog, so the canary scan
  does not cover the exported zip. That is a follow-up for a later journey.

## How to overrule
Drop the `redaction` cases in `flows.rs`, `crash.rs` and `soak.rs`.
