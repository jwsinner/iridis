# 0402 — Dependency fetch in the window: one transaction from Add Dependency, a fetch panel in the editor area, rollback on request

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for the C-13 GUI, under spec §13.0 · **Tickets:** C-13 (checklist items 1–7 in `crates/ide-hex/README.md`), C-11/C-12 (package view)

## Context
C-13's core (`ide_hex::fetch`, ADRs 0312/0313) takes a snapshot before the edit, runs
`mix deps.get` as a user job, reports the lock change, and offers a per-file rollback that
never overwrites someone else's change. The GUI must:
- put the snapshot before the write in `hex_apply` (ADR 0327);
- show progress and the outcome;
- re-probe and tell Expert;
- never compile by itself, and never write `mix.exs` or `mix.lock` except on an explicit
  Restore (G15).

## Decision
1. **Confirm is the preview's "Add Dependency" button.** The button is on the preview,
   which already shows the exact edit and now says "Then `mix deps.get` in <root> runs
   next, through the job queue; compiling stays a separate step". There is no second
   dialog.
   - **Untrusted folder:** the button offers trust, as before.
   - **Running:** while the edit and submit run, the preview shows "Adding …" with Cancel.
   - **Plan out of date:** if `apply` returns `Conflict::Changed`, or `plan.check` fails in
     the editor, the preview is re-planned and shown again. Nothing has run.
2. **Open `mix.exs`.**
   - **Dirty buffer:** it is saved first, so the snapshot is the text the user sees.
   - **Snapshot:** `begin` runs on a worker.
   - **Edit:** the plan is applied in the editor as one undo step and saved in the next
     effect cycle (`defer_in`; the C-07 lesson: the document adopts the edit there).
   - **Stamp:** on that save's `Saved` event, `tx.edited(stamp)` uses the document's
     `DiskStamp` (same xxh3 hash and length as `ide_hex::fetch::Stamp`). If the buffer is
     dirty again it is saved again first.
   - **Fetch:** `fetch` runs on a worker.

   **Closed file:** `begin`, `apply` and `fetch` run on one worker.
3. **Fetch panel in the editor area** (an `Aux` view, ADR 0321; `hex_ui::fetch::FetchPanel`):
   - **Header:** "Add {tuple}", with "Open mix.exs" and close (Escape).
   - **Command:** the command and its directory.
   - **Progress:** "Queued (next)", "Waiting for Mix (held by process N)" or "Running
     `mix deps.get` in …", with elapsed time and Cancel. These come from the queue's
     events through the forwarding thread shared with warm-up (ADR 0400).
   - **Output:** the job output (ANSI stripped, last 5 000 lines, virtualized list),
     read on a 200 ms ticker only while the job runs.
   - **RUN dock:** the job also has an ordinary row there.
4. **Outcome** (`FetchJob::finish` and both diffs are computed on a worker):
   - **Resolved:**
     - mix.lock rows "+ app v", "~ app a → b" and "− app v", with "Show mix.lock diff"
       using the same diff element as git's.
     - "Installed" rows with **Open source** (reveal `deps/<app>` in Files) and **Docs**
       (HexDocs for the locked version).
     - "Compile is a separate step." with a **Compile** button, which starts a user
       `mix compile`.
     - The workspace re-probes (`file_changed` for both files), sends Expert
       `workspace/didChangeWatchedFiles` for both, and reloads PACKAGES.
   - **Failed or Cancelled:** "Undo the change" has one row per file:
     - **Restore mix.exs (undo the added dependency)** / **Restore mix.lock**;
     - "x is unchanged";
     - a **Conflict** warning with the snapshot → current diff and no button;
     - "Restored x", or the restore error.
     "Downloaded files (kept)" lists new `deps/` and `_build/` entries with "Reveal in file
     tree". Restore runs on a worker, and an open, clean `mix.exs` then reloads from disk.
     While the offer is visible, a watcher change to either file refreshes it on a worker,
     so a file edited elsewhere turns into a Conflict.
5. **Closing the panel hides it.** The panel and the offer stay until the next fetch or the
   next folder, and the palette's **Show Dependency Fetch** brings them back. Closing
   writes nothing, so the files stay as they are (G15). Opening another folder cancels a
   running fetch, like the folder's other jobs.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| **A. Preview is the confirmation; panel in the editor area (chosen)** | All file and process work off-thread; output read only while running | One click from a reviewed diff; the outcome stays visible | Same place as the package view it replaces |
| B. A modal confirm dialog after the preview | — | A second confirmation of the same diff | Extra click |
| C. Show the fetch only in the RUN dock | — | No room for lock rows, rollback, Installed | Rollback buried |
| D. Snapshot after saving the user's dirty `mix.exs` but apply on disk | — | Editor and disk diverge; undo would not undo the add | Reload prompt |
| E. Closing the panel discards the rollback offer | — | One stray Escape loses the only safe undo | — |
| F. Offer the editor's undo instead of Restore when the edit was applied in the editor | — | Undo also reverts later typing; Restore checks the stamp | Two different undo paths |

## Consequences
- After the editor applies an edit, Restore works through the disk: the stamp check makes
  sure only this operation's bytes are replaced, and the clean buffer reloads. The editor's
  own undo also works.
- A fetch keeps its offer until the next one: there is one fetch per window at a time, and
  a second Add Dependency during a running fetch is refused in the preview ("A dependency
  fetch is still running: wait for it or cancel it").

## How to overrule
`fetch_confirm` / `fetch_saved` / `fetch_panel_event` in
`crates/ide-ui/src/workspace_fetch.rs`; rendering in `crates/ide-ui/src/hex_ui/fetch.rs`.
