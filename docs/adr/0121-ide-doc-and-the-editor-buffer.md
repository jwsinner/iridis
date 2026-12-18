# 0121 — ide-doc is canonical; gpui-kit's editor is a synchronized view whose rope the store adopts; the editor owns undo

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for B-01, under spec §13.0 (lead agent reviews) · **Tickets:** B-01, B-02 (resolves the open question of ADR 0031)

## Context
Spec ED-01 and §8.2: the host holds the canonical text for everything outside the UI
(saving, recovery, Expert sync, the structural index, external-change detection); UI and
host versions must never diverge silently. ADR 0003 moved to GPUI, where editor and core
share a process, so the delta protocol is dropped but the host-canonical idea stays
(tickets §8). ADR 0031 left the demo's text in gpui-kit's `EditorState` and deferred to
B-01 how `ide-doc` relates to it.

## Research
gpui-base 1.0.0 (`src/input/base/state.rs`, `undo_manager.rs`, `editor/lsp/mod.rs`):
- **Text**: `text: ropey::Rope` (ropey 2.0.0-beta.1). Multi-line inputs do not normalize
  input (`normalize_input` only strips newlines in single-line inputs), so CRLF and BOM-less
  text pass through unchanged.
- **Change events**: every change emits `InputEditsEvent { edits: Vec<(InputEdit, Rope)> }`
  before `InputEvent::Change`: per edit `start_byte`, `old_end_byte`, `new_end_byte` (plus
  points) and the full rope *after* that edit, in application order — also for undo/redo,
  multi-cursor batches and programmatic edits (`replace_all`, `insert`, `apply_lsp_edits`).
  An IME composition commit is reported as one whole-text replacement
  (`full_input_edit`, 0..len). The editor clones its rope per edit anyway
  (`let old_text = self.text.clone()` before every replace), so a shared rope costs the
  editor nothing extra.
- **External edits**: `set_value` (replaces text, clears the editor's undo, emits no
  event), `replace_all` (undoable, emits), `insert`/`replace` at the selection,
  `set_selected_range`, `apply_lsp_edits` (positions in lines + **chars**). The rope
  cannot be injected (`replace_text_in_ranges` is `pub(crate)`), so the store cannot own
  the editor's buffer.
- **Undo**: its own `UndoManager` with typing coalescing, intents, selection restore,
  auto-closed-pair and inline-token replay.
- **Enter** always inserts `"\n"` (+ indentation); there is no line-ending option.

## Alternatives

### D1. How the canonical store relates to the editor buffer

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Store canonical; editor is a view; on each `InputEditsEvent` the store records the edits and adopts the event's rope (same ropey type, ADR 0120)** | No second rope edit; one copy of the text; 1,417 instructions and 0 allocations per keystroke on the store's side; open adopts the editor's rope (no second build) | One subscription in B-02; the store's text is the editor's by construction, so no hash exchange | No divergence possible | Depends on gpui-kit keeping ropey (fallback: D1-B) |
| B. Store canonical with its own rope; replay the editor's edits into it | Second rope edit per keystroke (~1,100–1,500 instr) and 2× text memory | Same subscription; needs periodic hash checks (spec §8.2) | Divergence possible on bugs, needs resync | — |
| C. Replace the editor's buffer with the store's | Best in theory | Requires forking gpui-base (Apache-2.0, ~53k lines in `input/`) and maintaining the fork | — | Fork drift on every gpui-kit release |
| D. Editor canonical (status quo of ADR 0031) | — | Domain logic (save, recovery, LSP versions) in `ide-ui` | — | Violates tickets §4 (no domain logic in ide-ui) and spec §8.2 |

### D2. Which undo is authoritative

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. The editor's undo while a view is attached; the store's history is switched off then and used for documents without a view** | No duplicate history memory or per-keystroke recording in the store | Undo/redo keybindings stay gpui-kit's; undo reaches the store as ordinary edits (new versions) | Selection restore, auto-pair and token replay come for free | Two undo implementations in the codebase (ide-doc's serves headless edits and a future own editor) |
| B. The store's undo, editor's disabled | Same | Must intercept Undo/Redo actions and push edits back into the editor, which records them again | Loses selection restore | Fights the component |
| C. Both active | Double memory | Confusing: two stacks that disagree | — | — |

## Decision
D1-A and D2-A. The single-writer rule: a document with a view attached changes **only**
through `Document::sync_from_view`/`resync_from_view`; its transactions, `undo` and `redo`
return `EditError::ViewAttached`. Edits from elsewhere (formatting, code actions, project
replace in an open file) are applied **to the editor**, which reports them back.

## Reasoning
1. **Performance.** Adopting the editor's rope removes the second edit, the second copy and
   the open-time rebuild; the store's per-keystroke work is bounded to checking the edit's
   ranges, copying the inserted bytes into the change log and swapping a pointer.
2. **Developer experience.** B-02 is one subscription plus a handful of calls (below). The
   store refuses misrouted edits loudly instead of letting two writers race.
3. **UI polish.** The editor's undo is richer than anything the store could replay into it.

## What B-02 must do (precisely)
Types: `ide_doc::{DocStore, Document, LoadedFile, ViewEdit, Rope, Cursor, Changes}`;
`ide_doc::Rope` *is* `gpui_kit`'s `ropey::Rope` (same crate, same version).

1. **Own one `DocStore`** in the GUI's workspace state (UI thread), created with
   `DocStore::with_recovery(paths::data_dir()/"recovery")`. Before opening the workspace,
   `ide_doc::recovery::scan(dir)` and offer restoration (step 9).
2. **Open**: `let file = LoadedFile::read(&canonical_path)?;` → if `file.is_lossy()`,
   `state.set_readonly(true)`. `state.set_value(file.text(), …)` →
   `let opened = store.open_viewed(file, state.text())?;` (`SyncError::ViewDiffers` means
   the editor changed the text: open read-only and log a bug). `opened.text` is the decoded
   `String`; move it into `ide_index::ParsedFile::new` and send a copy with
   `lsp.open(path, doc.version().lsp(), …)`. Create one `ide_doc::Cursor::new(doc)` per
   consumer (index, LSP) and keep it next to that consumer.
3. **Subscribe** to `InputEditsEvent` on the `EditorState` entity (not only
   `InputEvent::Change`):
   ```rust
   cx.subscribe(&state, move |this, _, ev: &InputEditsEvent, cx| {
       let doc = this.store.get_mut(id).unwrap();
       let r = doc.sync_from_view(ev.edits().iter().map(|(e, after)| ide_doc::ViewEdit {
           start: e.start_byte, old_end: e.old_end_byte, new_end: e.new_end_byte, after,
       }));
       if r.is_err() { doc.resync_from_view(state.read(cx).text()).ok(); } // log the bug
       this.after_change(id, cx); // index + LSP below
   })
   ```
   Whole-text replacements (IME commit) are narrowed by the store; nothing to do in B-02.
4. **Index**: on every change, `match index_cursor.poll(doc)`: `Edits(it)` →
   `for e in it { parsed.edit_deferred(e.start, e.old_end, e.text) }` (ADR 0008–0010);
   `Resync` → `parsed.set_text(&doc.text_string())`.
5. **LSP**: debounce (e.g. 50 ms or on idle), then `lsp_cursor.poll(doc)`: `Edits(it)` →
   `lsp.change(path, doc.version().lsp(), it.map(|e| TextChange::replace(e.start..e.old_end, e.text)).collect())`
   (one `didChange` with all edits since the last one; ADR 0080 versions); `Resync` → one
   full-text change (`TextChange { range: None, text }`).
6. **Undo/redo**: leave gpui-kit's bindings alone. **Dirty**: `doc.is_dirty()`; on idle
   call `doc.refresh_dirty()` so undoing back to the saved text clears the tab's dot (fixes
   the ADR 0031 limitation).
7. **Save**: `let job = doc.save_job()?;` run `job.run()` on a background executor, then
   `doc.finish_save(done)` on the UI thread. `SaveError::Conflict` → the Overwrite / Reload
   / Cancel prompt (B-06): Overwrite = `job.force().run()`; Reload = step 8.
8. **Reload / external edits**: reload = `LoadedFile::read` → `state.set_value(file.text())`
   → `doc.reload_from_view(file, state.text())`. Formatting, code actions and project
   replace on an open document go through the editor (`apply_lsp_edits` takes
   line + **char** columns: convert with `doc.pos_chars(byte)`; or
   `set_selected_range` + `replace`), never through `doc.replace`.
9. **Recovery**: call `store.tick()` from a 1 s timer; `store.snapshot_all(timeout)` on
   quit with unsaved documents the user chose to keep; `store.close(id)` when a tab closes.
   To restore: open the file as in step 2, then `state.replace_all(recovered.text, …)` (an
   undoable edit that flows back through step 3), then `recovered.discard()`.
10. **Line endings**: gpui-kit's Enter inserts `"\n"`. For documents whose
    `doc.newline()` is `CrLf`, bind Enter in the editor's key context to an action that
    inserts `"\r\n"` + the indentation (or upstream a line-ending option to gpui-kit);
    until then new lines in CRLF files are LF (existing bytes are preserved exactly).
11. **Tab close / quit**: unchanged prompts (ADR 0031), reading `doc.is_dirty()`.
12. Remove `editor::Tab`'s own version counter and `FileStamp`; versions come from
    `doc.version()`, stamps from `doc.disk_stamp()`.

## Consequences
- ADR 0031's interim state ends when B-02 lands; `ide-fs::stamp` (`read_text`,
  `write_text_checked`) is then unused by the GUI (ADR 0124).
- If gpui-kit switches away from ropey: B-02 opens documents with `open_file` (no view),
  applies each event's edits through a `Transaction` (D1-B, the store keeps its own rope),
  and ide-doc gains a public switch to keep its history off so the editor's undo stays
  authoritative (today `attach_view` does that; a one-line addition).

## How to overrule
D1-B: B-02 replays edits with transactions (the store's API already supports it); D2-B:
B-02 intercepts Undo/Redo and calls `doc.undo()`, then pushes the edits into the editor.
Neither changes ide-doc's public API.
