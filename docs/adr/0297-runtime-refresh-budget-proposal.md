# 0297 — Proposed runtime budgets: incremental and full refresh on 10,000 processes, state snapshot

**Status:** accepted; applied by the lead with manifest entries `otp-lab` and `otp-lab-10k` (harness fixtures)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for Phase E core, under spec §13.0 · **Tickets:** E-02, E-03

## Context
The spec's only runtime number is §9.1 "runtime refresh (500-process fixture) within ~1 s"
end to end; A-12 measured that at 3.3–3.6 ms (release) and suggested a 2,000-row refresh
budget of p95 ≤ 25 ms (docs/perf/a-12-runtime.md). Phase E adds the incremental refresh
(ADR 0292), whose point is that an idle refresh costs much less than a full one; without a
budget nothing stops a later change from quietly turning it back into a full read.
`perf/budgets.toml` is protected (tickets §3.6): the implementing agent proposes, the lead
applies.

## Research
Release host build, OTP 29.2 / Elixir 1.20.5, lab VM with 10,000 workers (~10,100
processes), shared machine (load average 6–17 during the runs); 15 refreshes per kind,
three runs (docs/perf/e-runtime.md):

| Refresh | p50 | p95 |
|---|---|---|
| Tree, full (new model: APPLICATIONS + 11 CHILDREN, 500 of 10,000 listed) | 2.4–2.8 ms | 4.4–4.5 ms |
| Tree, incremental (all 11 unchanged) | 0.22–0.25 ms | 2.0–2.4 ms |
| Processes, full (2,000 rows of 10,100) | 6.1–8.7 ms | 7.8–11.7 ms |
| Processes, incremental (~1 row changed) | 1.52–1.60 ms | 1.88–2.12 ms |
| State snapshot → view, `OtpLab.Big` (bounded) | 1.35 ms | 1.8–2.0 ms |

Debug host builds are 3–4× slower on the full paths (host decode dominates there), so the
budgets are for release builds like every other budget.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Three budgets: incremental p95 ≤ 10 ms, full p95 ≤ 25 ms (10k VM), state p95 ≤ 10 ms** | Guards both paths with ~4× (incremental), ~2× (full) and ~5× (state) headroom over the noisy-machine p95 | Simple; matches the gated test's output | Each is far below a frame-perceptible delay for a manual click | Shared-machine noise; headroom chosen for it |
| B. One end-to-end 500-process budget (spec §9.1 ~1 s) | Too loose to catch a 10× regression | — | — | Nothing protects the incremental path |
| C. Ratio budget (incremental ÷ full) | Robust to machine speed | Schema has no ratio unit except `x-floor` | — | Needs schema work |

## Decision
Option A. The exact text to append to `perf/budgets.toml`:

```toml
# Runtime workspace refresh on the 10,000-worker lab VM (fixtures/otp with
# OTP_LAB_WORKERS=10000), incremental path (E-02, ADR 0292/0297): APPLICATIONS + every
# supervisor's CHILDREN with `if_unchanged`, or a 2,000-row PROCESSES delta, request to
# applied model, host release build. Each refresh kind is measured separately; the budget
# applies to each. Measured by the ide-runtime gated test
# `phase_e::e02_ten_thousand_processes_limits_and_refresh_cost` until a perf-e2e scenario
# records the GUI's refresh span.
[[budget]]
metric = "runtime.refresh.incremental"
fixture = "otp-lab-10k"
percentile = 95
unit = "ms"
threshold = 10.0

# Same VM, full refresh (new model; 2,000 process rows read and sent; the largest of the
# tree or process refresh). A-12 suggested ≤ 25 ms for 2,000 rows.
[[budget]]
metric = "runtime.refresh.full"
fixture = "otp-lab-10k"
percentile = 95
unit = "ms"
threshold = 25.0

# State snapshot to ready view (E-03) for OtpLab.Big under the default bounds.
[[budget]]
metric = "runtime.state"
fixture = "otp-lab"
percentile = 95
unit = "ms"
threshold = 10.0
```

Validated with the repository's schema: `cargo xtask perf ratchet --budgets <copy of
budgets.toml with this text appended> --results <empty dir>` parses it ("no budget beaten");
the same copy with a negative threshold is rejected.

## Reasoning
1. **Performance.** The incremental budget is the one that encodes the founder's "don't
   re-check everything" request as a gate; the full budget keeps the first refresh (and
   refreshes after much has changed) honest; the state budget bounds the inspector.
2. **Developer experience.** The numbers come straight from one gated test, readable in its
   output; the fixture names (`otp-lab-10k`, `otp-lab`) say what they run.
3. **UI polish.** All three are well under the ~100 ms where a manual action feels
   immediate, leaving the GUI its render time.

## Consequences
- The lead appends the TOML (and, if the manifest needs entries for `otp-lab`/`otp-lab-10k`,
  adds them; both are `fixtures/otp` with `OTP_LAB_WORKERS` unset or 10000).
- When the GUI exists, a perf-e2e scenario replaces the gated test as the source
  (`crates/ide-runtime/README.md` checklist step 8).
