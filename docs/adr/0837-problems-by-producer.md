# 0837 — Problems keeps one set per file and producer; entries carry the tool's issue for fixes

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-22, under spec §13.0 · **Tickets:** C-22 · **Related:** ADRs 0242, 0694, 0830

## Context
`problems::Store` held Expert's sets, one per file. A new set replaced the file's set.
Credo and Dialyzer report on their own schedules, and a Credo run on one saved file must not
erase Expert's diagnostics of that file, nor Dialyzer's. O-02 will attach quick fixes to
Problems entries.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. One merged set per file, rebuilt from all sources on every change | merges on every Expert update | — | — | each producer has to know about the others |
| B. Sets keyed by (file, producer), sorted by path then producer; the panel groups a file's sets under one header | binary search, as before | each producer replaces only its own; `clear_producer` when Expert's session ends | one file header, entries sorted by position across producers | — |

## Decision
B.

- **`Producer`** is `Expert`, `Credo` or `Dialyzer`. The editor's `Diag` carries its
  producer too, and a new set replaces only that producer's diagnostics in the tab.
- **`Problem.lint`:** an `Option<Arc<ide_mix::lint::Issue>>` with the check, category,
  priority (Credo) or the warning name (Dialyzer), the exact span and `fixes: Vec<Fix>` in
  N-01's record (ADR 0694).
  - **For O-02:** O-02 can append its fixes to `Issue::fixes`, or give Expert entries an
    issue of their own. Apply Suggested Fix already tries the issue's fixes first, and the
    details pane lists the first one with its key.
- **Severity:** Credo issues in the `warning` category, or with priority ≥ 10 ("high" and
  "higher"), show as warnings; the rest as information. Dialyzer warnings are warnings.
  Neither is shown as an error: neither stops the code from compiling.
- **N-01's open item:** Problems now has a details pane with explanations (ADR 0839).
  Expert entries show their message there. O-02 can fill that pane for Expert entries
  with `ide_mix::explain::explain` (the popover's text, ADR 0696): call it when the row
  is selected, never on the diagnostics path.
