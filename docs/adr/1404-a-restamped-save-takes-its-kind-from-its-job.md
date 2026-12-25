# 1404 — A save recognised where its file moved takes its kind from its own job

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AM, under spec §13.0 · **Tickets:** hardening AM (independent review of batch AK, finding 4) · **Amends:** ADR 1382 · **Related:** ADRs 1380, 1401

## Context
When a save writes nothing because the document's last write is already where the file
moved (ADR 1382), the gate returns that write restamped at the new path
(`SaveDone::moved_to`, `..self.clone()`). The clone kept the earlier write's `save_as` and
`force`. Save As `b.ex`, the file renamed to `c.ex`, Ctrl+S with nothing new: its result was
the Save As's write restamped at `c.ex` and still marked a Save As. If the file moved again,
to `e.ex`, before that result was finished, `finish_save` took the Save As branch and put the
document back at `c.ex`, a file that no longer exists (the next save would make it again).
API-only today (no ide-ui caller of `save_as_job`).

Verified on main (3e7996d) with this batch's `ide-doc`
`tests/strays.rs::a_restamped_save_is_not_a_save_as`: "the document went back to c.ex".
**Verdict: confirmed** (API only).

## Decision
The restamped result (`SaveDone::restamped`) takes `save_as`, `force` and the capture number
(ADR 1401) from the job it answers, its path and stamp from where the file is now, and only
the text and version from the earlier write; its identity is unknown (ADR 1400: it puts
nothing away later). Its moved-to (ADR 1402) and stray-left are empty.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. The job's kind, the write's text (chosen)** | None | The result describes the save asked for | — | — |
| B. Clear only `save_as` | None | `force` and the number would still be the old save's | — | An old save's `force` on a new one |
| C. Never restamp; write again | One write per such save | — | — | A needless write after every move |

## Tests
- `ide-doc` `tests/strays.rs::a_restamped_save_is_not_a_save_as` (main: "the document went
  back to c.ex"; now it ends at `e.ex` with the saved text, and no `c.ex` is made).
