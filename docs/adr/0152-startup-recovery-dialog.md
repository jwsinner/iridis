# 0152 — Startup recovery: triage off-thread, held snapshots, one dialog

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** lead agent (Claude) under spec §13.0 · **Tickets:** B-02 (G7), ADR 0121 step 9, ADR 0123

## Context
ide-doc writes a snapshot of each dirty document to `<data>/recovery/<xxh3(path)>.snap`
about once a second and deletes it when the document becomes clean or closes (ADR 0123).
B-02 must offer to restore snapshots whose text differs from the disk, and never discard
unsaved text silently (G7). Snapshot names derive from the path, so a new session editing
the same file would overwrite a crashed session's snapshot before the user decides.

## Research
- `ide_doc::recovery::{scan, Recovered::{disk_changed, discard}}`; `DocStore::tick` only
  deletes snapshots it wrote itself (`on_disk`).
- Kill test (Linux, Xvfb): type in `account.ex`, wait 5 s, `kill -9`; next start offers it;
  Restore puts the text back as an undoable edit (tab dirty); Undo returns to the disk text
  and the dirty dot clears. Screenshots: `docs/demo/img/recovery-dialog.png`,
  `recovery-restored.png`.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Scan on the UI thread before the window | Blocks `ttw.s1` by the disk reads | Simple | Dialog before the window | — |
| **B. Triage on a thread from `main()`, move undecided snapshots to `held/`, dialog when ready** | Off the UI thread, overlaps UI init | Small module with a test | Dialog over the restored workspace | Two Iridis instances share the directory (see below) |
| C. Restore silently into tabs | Same as B | Simplest | Surprising | Wrong when the disk changed since |

## Decision
B. `recovery::start` (thread `iridis-recovery`): snapshots whose text equals their file are
deleted (nothing to lose); the rest move to `<data>/recovery/held/` (a newer one replaces an
older one of the same file); everything held is offered. The dialog lists files, line
counts and "changed on disk since"/"deleted since"; **Restore** applies all (opens each file,
`replace_all` the recovered text, then deletes the held snapshot), **Discard** deletes them,
**Decide Later** (or Escape) keeps them for the next start or the palette's "Restore Unsaved
Changes…". Corrupt or unreadable snapshots are logged and left in place. Untitled buffers are
kept but not offered (no untitled tabs yet).

Shutdown: when the window closes with nothing dirty, after Save All succeeds, or after
Don't Save, `Editors::shutdown` closes every document (deleting its snapshot) and joins the
writer. A crash, kill or power loss leaves the snapshots.

## Reasoning
1. **Performance.** No disk I/O on the UI thread; the triage runs during UI init.
2. **Developer experience.** One module (`ide-ui/src/recovery.rs`) with a unit test of the
   hold/discard rules on top of ide-doc's API; no ide-doc change.
3. **UI polish.** One dialog, safe default (keep), explicit destructive choice.

## Consequences
- Per-file choices are not offered (all or nothing; Decide Later keeps the rest).
- A second Iridis instance started while the first has unsaved edits would offer the first
  one's live snapshots (no data loss: the first keeps writing its own). A per-instance lock
  is follow-up work.
- Not derived from any GPL source.

## How to overrule
Drop `recovery::start` from `main.rs` and the `await_recovery` call: snapshots then stay in
`<data>/recovery/` untouched (ide-doc never deletes another session's snapshots).
