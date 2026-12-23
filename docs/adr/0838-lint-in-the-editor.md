# 0838 — Lint issues in the editor: offsets in the file on disk, moved from the tab's disk version

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-22, under spec §13.0 · **Tickets:** C-22 · **Related:** ADRs 0242, 0696, 0837

## Context
Credo and Dialyzer read the files on disk. A result can land after the user typed more.
Expert's sets are versioned, and the editor maps them through the edits made since that
version (ADR 0242). The tools' sets have no version.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Place issues by line and column in the current text | no bookkeeping | wrong lines after the user inserted lines above | squiggles off by the inserted lines | — |
| B. Each tab remembers the document version its file on disk has (`disk_version`: on open, save, reload); issues carry byte offsets in the file as saved (computed off the UI thread); the editor moves them through `changes_since(disk_version)` and drops what an edit touched | one pass over the edits since the save, when a result lands | same behaviour as Expert's diagnostics | squiggles stay on the code they are about | a save during a run: the next coalesced run corrects it |

## Decision
B.

- **Offsets:** `ide_mix::lint::resolve` reads each reported file once, in the background
  task that parsed the result. It turns Credo's 1-based character columns into byte
  offsets, falling back to the word or the trimmed line when a column is missing or
  beyond the line.
- **Closed files:** their issues are kept in `closed_lint`. They are shown when the file
  opens (the tab's text is then the file on disk) and placed again after a reload.
- **Popover:** built lazily, as N-01's is (ADR 0696): check · Credo · category · priority,
  the message (Dialyzer's in a code block), the explanation from the docs, the fix and
  its key, Dialyzer's note, and the HexDocs link. It is rebuilt when the docs arrive.
- **Squiggles:** the editor's diagnostic gets `source` "Credo"/"Dialyzer" and the check's
  short name as its code. The Toggle Inline Diagnostics setting (B-08) applies to them as
  it does to Expert's.
