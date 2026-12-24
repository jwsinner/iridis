# 1189 — Two open documents of one path get their own snapshot keys

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** lead, at the merge of hardening batch Q, under spec §13.0 · **Tickets:** hardening Q (merge review) · **Related:** ADRs 1075, 1092, 1180

## Context
A recovery snapshot's file name is a hash of the document's path (ADR 1075). The editor
opens each tab through `DocStore::open_viewed`, which always installs a new document. A tab
kept after Move to Trash (ADR 1092) keeps its document, so when a file is made again at that
path and opened, two open documents share one key, and so one snapshot file:
- while both are unsaved, each write replaces the other's, so a crash keeps one text;
- when the kept tab closes for good (ADR 1180, `close_keeping`), deleting "its own" snapshot
  deletes the open tab's, and the open tab does not write it again until its next edit.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. At install, a document whose path key an open document already holds gets a unique key (as untitled buffers do)** | One pass over open documents per open | One place, in the store | — | None found: triage reads the path from the snapshot's header, never from its name |
| B. Refuse to open a path a kept tab holds; ask to restore or discard it first | Free | A new question in the open path | A prompt where none was | Every open path (Quick Open, links, the debugger) must handle the refusal |
| C. Reference-count snapshot files by key | Free | A shared count across documents | — | Both texts still overwrite one file |

## Decision
**A.** `DocStore::install` checks the open documents for the path's key; a clash takes
`key_for_untitled(id)` (process, slot, generation, time). The first document keeps the path
key.

## Tests
`crates/ide-doc/tests/recovery.rs::two_documents_of_one_path_keep_their_own_snapshots`: two
documents of one path, both edited, then the first closed with `close_keeping`. Both texts
are on disk, and the open one's snapshot survives the close. Without the fix: "one snapshot
overwrote the other".
