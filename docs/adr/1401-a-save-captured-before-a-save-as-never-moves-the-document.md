# 1401 — A save captured before a Save As never moves the document or touches its old file

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AM, under spec §13.0 · **Tickets:** hardening AM (independent review of batch AK, finding 3) · **Amends:** ADRs 1380, 1382 · **Related:** ADRs 1073, 1400

## Context
ADR 1380 told a save that ends at another path than the document's apart from a Save As
by the save itself (`save_as`), and took any other such save for "its file moved". A Save
As is not a move, though: the document leaves its file, which stays where it is. Ctrl+S on
`a.ex`, then Save As `b.ex` with the same text, the Ctrl+S result landing last (saves end in
any order; the gate serialises their writes, not their results): `finish_save` saw a save of
`a.ex` for a document at `b.ex`, returned `Finished::Moved` with `a.ex` as the stray, and the
follow-up found `b.ex` holding the same bytes and **removed `a.ex`**, the original the Save
As had left alone. The same mix-up let the gate (ADR 1382) recognise a newer Save As's write
at another path as "the document's own write, moved here". No ide-ui caller of
`save_as_job` exists yet, so this was API-only.

Verified on main (3e7996d) with this batch's `ide-doc`
`tests/strays.rs::an_older_save_ending_after_a_save_as_leaves_the_original`: "the original
a.ex was removed". **Verdict: confirmed** (API only).

## Decision
1. **Every save is numbered when it is captured** (`SaveJob::seq`, from a counter in the
   document's save gate, shared by its jobs: one relaxed atomic add per Ctrl+S). Its result
   and its follow-ups (ADR 1380's `Finished::Moved`, `save_job_after_move`) keep the number.
2. **The document remembers the number of the newest Save As it recorded.** A result of a
   save that is not a Save As and was captured before it records nothing and moves nothing
   (`Finished::Saved`): the file it wrote is no longer the document's, and is left as it is.
   `save_job_after_move` returns `None` for such a job.
3. **The gate does not take a newer Save As's write for this file's** (ADR 1382's match by
   bytes at another path is skipped when the last write is a Save As captured after the job).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A capture number per save; a Save As fences older saves (chosen)** | One atomic add per save | Order is explicit; works however results arrive | — | — |
| B. Compare versions | None | A Save As of unchanged text has the same version as the Ctrl+S before it: cannot tell them apart | — | Wrong in exactly the reported case |
| C. Cancel saves in flight at a Save As | — | Saves are already on another thread; cancelling one inside its write is not possible | — | A Ctrl+S that is not finished is lost |
| D. Wall-clock capture times | A clock read per save | Clocks go back (NTP) | — | Misorders two saves in one tick |

## Tests
- `ide-doc` `tests/strays.rs::an_older_save_ending_after_a_save_as_leaves_the_original`
  (main: "the original a.ex was removed"; now `a.ex` keeps the saved text, nothing is in
  the trash, the document stays clean at `b.ex`).
- `tests/save_safety.rs::a_save_as_still_moves_the_document` (ADR 1380) still passes.
