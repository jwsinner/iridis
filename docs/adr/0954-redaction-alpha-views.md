# 0954 — Redaction for the alpha features: their runs' files scanned, the probe's views checked for environment canaries, a masked crash state

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch B, under spec §13.0 · **Tickets:** F-03a, O-01, C-22, C-23, C-09b, O-02 · **Related:** ADRs 0624, 0950, 0951

## Context
ADR 0624's redaction check seeds canaries where real projects keep secrets: the IDE's
environment, `.env` and `config/*.secret.exs`. It then scans every file the IDE wrote.
The alpha features add new outputs:
- Problems from Credo and Phoenix;
- the suspect card and its fix preview;
- the output of git commands (commit, amend, push, pull) in CHANGES;
- the readable console and RUN dock;
- the Phoenix view.

Most of these are shown, not written, so a file scan does not see them.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Three layers: (1) every new run's data directory and logs go through the scan as before; (2) at the points where a view fills (Problems after Credo and after the Phoenix check, the suspect card, CHANGES after commit and push, the console after a flood and a crash), the journey reads the view's text from the probe and fails on any environment canary; (3) a crash whose GenServer state holds a secret-named field must show `**masked**` in the card and nowhere the value** | string searches in the harness | `check_views_clean` and `shown_texts` in `alpha.rs` | — | a view not read through the probe (a hover) is not covered |
| B. Screenshot OCR for canaries | slow | brittle | — | — |
| C. Scan the probe file itself in the redaction pass | — | — | — | the probe holds the active buffer's text, which may be the user's own `.env`: false hits |

## Decision
A. Layer 2 checks environment canaries only. The project's own files (its `.env`, its
`config/dev.secret.exs`) are the user's text, and an editor may show them. A Credo
message, a suspect card, a git output or a log line must never carry what the
environment holds.

## Consequences
- Every journey and crash case's data directory was scanned. No hit in any run.
- The `readable-output` journey proves O-01's masking with an `api_key:` field. The
  field comes first (OTP orders small maps by atom, not by name), so it is inside the
  folded line.
- **Not masked (open, for O-02's owner):** the suspect card shows a FunctionClauseError's
  arguments as printed, and so does TEST RESULTS. A `password:` field in a test's
  arguments would show in both. O-01 masks the console's readable rows only. This is
  consistent between the two views, and the values come from the user's own test. The
  spec's masking rule (§8.8.2) names cards, so this is recorded as an open finding, not
  changed here.

## How to overrule
Remove the `check_views_clean` calls.
