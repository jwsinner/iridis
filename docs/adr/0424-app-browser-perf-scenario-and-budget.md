# 0424 — perf-e2e: `app.browser.cold` / `.warm` in the library and phoenix time-to-work scenarios; budget `app.browser.cold` p95 ≤ 250 ms on phoenix-with-deps

**Status:** accepted (the lead applied the perf/e2e.toml changes, the budget and the manifest entry at merge)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-03, under spec §13.0 · **Tickets:** C-03 (acceptance: "populated within `ttw.s2` cold"), budget `ttw.s2`

## Context
C-03 adds the phase `app.browser_ready` (ADR 0420): the folder's first Application view
model applied. `ttw.s2` (`index.syntactic_ready`) now waits for it, so `ttw.s2` ≥
`app.browser_ready` always. A separate metric still matters: `ttw.s2` also waits for the
test tree, and a regression in the browser alone (a slower model build, a return to
parsing every file) would hide behind a slow test discovery. The existing time-to-work
scenarios already open the fixtures the ticket names; no new scenario is needed.
`ttw.*` budgets wait for A-03's comparators (tickets.md §3.2); a budget on the browser
itself guards the change this ticket makes on the largest fixture.

## Decision
1. **Metrics** in four existing scenarios, `app.browser_ready` added to their
   `exit_after`. In the library scenarios it comes long before Expert; in the phoenix
   ones it follows `index.workspace_ready` by 3–6 ms, so runs get that much longer.
2. **Budget** `app.browser.cold` on phoenix-with-deps, p95 ≤ 250 ms. Measured (release,
   Linux, Xvfb): perf-e2e software p95 151.7 ms (5 runs); paired runs software p95
   154.4 ms, Intel p95 134.4 ms (10 runs each, docs/perf/c-03-app-browser.md). 250 ms is
   ~1.6× the software p95, so a loaded CI runner passes, and it fails the ~900–1,000 ms of
   the outline path this ticket removed. Ratchet when A-03 sets `ttw.s2`.

Trial (`--scenarios-file` with the text below, `--runs 5`, llvmpipe, one invocation per
binary; load average 16–23):

| Scenario | Metric | main p50 / p95 | branch p50 / p95 |
|---|---|---:|---:|
| ttw-library-cold | `ttw.s1.cold` | 88.0 / 108.8 | 93.1 / 103.0 |
| ttw-library-cold | `ttw.s2.cold` | 80.6 / 100.7 | 120.3 / 136.1 |
| ttw-library-cold | `app.browser.cold` | – | 120.3 / 136.1 |
| ttw-phoenix-cold | `ttw.s1.cold` | 89.0 / 92.1 | 86.7 / 91.9 |
| ttw-phoenix-cold | `ttw.s2.cold` | 959.7 / 1003.3 | 146.4 / 151.7 |
| ttw-phoenix-cold | `app.browser.cold` | – | 146.4 / 151.7 |
| ttw-phoenix-cold | `index.workspace.cold` | 143.0 / 150.0 | 141.4 / 146.2 |
| ttw-phoenix-warm | `ttw.s1.warm` | 87.0 / 100.2 | 84.2 / 84.7 |
| ttw-phoenix-warm | `ttw.s2.warm` | 966.8 / 984.5 | 120.0 / 122.2 |
| ttw-phoenix-warm | `app.browser.warm` | – | 120.0 / 122.2 |
| ttw-phoenix-warm | `index.workspace.warm` | 117.0 / 131.7 | 115.3 / 117.3 |

`ttw.s3.cold` on the library, in alternating invocations (main, branch, …; p50): main
3070, 3334, 7806 ms; branch 14104, 3212, 9628 ms. The branch's first and third rounds ran
under load (their `ttw.s1` p50 was 241 and 246 ms, against 85–94 ms in the others); in
the quiet rounds the two agree (3070–3334 vs 3212 ms). The IDE share is 2.8–10 ms in
both. Before `ttw.s3` the branch differs only by the `workspace/didChangeConfiguration`
carrying `minQueryLength` (ADR 0423) and by taking the probe's module names from the
index instead of the outline.

### perf/e2e.toml
In `ttw-library-cold`, replace the `exit_after` line and add the metric after `ttw.s2.cold`:
```toml
exit_after = ["editor.file_visible", "index.syntactic_ready", "app.browser_ready", "lsp.expert_ready", "run.first_runnable"]
```
```toml
[[scenario.metric]]
name = "app.browser.cold"
from = "launch"
to = "app.browser_ready"
```
In `ttw-library-warm`, the same `exit_after` line, and after `ttw.s2.warm`:
```toml
[[scenario.metric]]
name = "app.browser.warm"
from = "launch"
to = "app.browser_ready"
```
In `ttw-phoenix-cold`, replace the `exit_after` line and add the metric after `ttw.s2.cold`:
```toml
exit_after = ["editor.file_visible", "index.syntactic_ready", "app.browser_ready", "index.workspace_ready"]
```
```toml
[[scenario.metric]]
name = "app.browser.cold"
from = "launch"
to = "app.browser_ready"
```
In `ttw-phoenix-warm`, the same `exit_after` line as `ttw-phoenix-cold`, and after
`ttw.s2.warm`:
```toml
[[scenario.metric]]
name = "app.browser.warm"
from = "launch"
to = "app.browser_ready"
```

### perf/budgets.toml
```toml
# Launch to the Application view populated from the workspace index (C-03, ADRs 0420/0424):
# perf-e2e scenario ttw-phoenix-cold (fresh data directory: tree walked, index built).
# Measured 2026-12-18, llvmpipe: p95 151.7 ms (perf-e2e), 154.4 ms (paired runs).
[[budget]]
metric = "app.browser.cold"
fixture = "phoenix-with-deps"
percentile = 95
unit = "ms"
threshold = 250.0
```

## Consequences
- `ttw-library-cold`/`-warm` report `app.browser.*` with the same value as `ttw.s2.*`
  while the test tree is the faster of the two; the numbers diverge only when discovery
  is slower.
- The scenarios stay skipped where phoenix-with-deps is not fetched, as before.
- History of `ttw.s2.*` breaks at this change (ADR 0420); the perf doc says so.
