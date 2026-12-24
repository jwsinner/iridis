# 1147 — Kept text when recovery is off or `held/` cannot be written

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** lead, after an independent review of hardening batch Q, under spec §13.0 · **Tickets:** hardening Q (review findings 1–3) · **Related:** ADRs 1075, 1180, 1183

(The number is one of the unused gaps in batch M's range; batch Q's range was full.)

## Context
A read-only review of batch Q found three ways ADR 1180's promise ("a kept tab's unsaved text
is never dropped") could fail:
1. **Recovery off.** When the data folder is missing or the instance folder cannot be claimed,
   the editor's store runs without a snapshot writer. `DocStore::close_keeping` then wrote
   nothing, yet `parked::close_keeping` reported the text kept: the end of the Undo window said
   "Kept the unsaved changes…", and quit with only kept tabs unsaved asked nothing.
2. **`held/` unwritable.** The keep job wrote to `held/kept-….snap`; if that failed, nothing
   was written and the document had already left the store. Text typed in the last tick or
   two had no snapshot of its own either.
3. **Windows claim.** Triage removes `owner.lock` while holding it open (ADR 1183). Without
   POSIX delete semantics the file is "delete pending" and opening it is refused with
   `PermissionDenied`, which aborted the claim, so recovery was off for the session (case 1).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Report kept only when a writer exists; with recovery off, keep dirty kept tabs in memory until quit and ask about them there; fall back to the instance folder when `held/` fails; treat `PermissionDenied` like `NotFound` in a Windows claim** | Nothing measurable | Small, local changes | A plain notice and an honest quit prompt | None found |
| B. Refuse Move to Trash for dirty files when recovery is off | Free | A new refusal path | Blocks a normal action | Still leaves case 2 |
| C. Save kept tabs' text to the trashed file's original path at quit | Free | — | — | Brings back a file the user deleted |

## Decision
**A.**
- `parked::close_keeping` keeps text only when the store has a snapshot writer and a recovery
  folder exists. `Editors::can_keep` says the same to the quit path.
- With recovery off, the end of an Undo window leaves a dirty kept document open, out of sight,
  and says "The unsaved changes to money.ex are kept until Iridis quits: recovery snapshots are
  off". Quit counts those tabs and says their text is lost when Iridis closes.
- The keep job writes `<instance>/kept-<key>-<n>.snap` when `held/` fails. The instance folder
  is left in place at quit while it holds a snapshot, and the next start's triage offers it.
  Only once the text is on disk does the document's older snapshot go.
- A Windows claim moves to the next name on `PermissionDenied` when opening `owner.lock`.

## Tests
- `ide-doc/tests/recovery.rs::a_kept_text_survives_an_unwritable_target` (`held` is a file).
  Without the fallback: "the kept text was lost".
- `editor/parked.rs::tests::without_recovery_unsaved_text_is_not_reported_kept`.
- The Windows claim change is a founder check by nature; xwin clippy is clean.
