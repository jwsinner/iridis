# 0031 — Demo editor buffer: gpui-kit's EditorState owns the text until ide-doc exists

**Status:** accepted (interim; the open question is resolved by [ADR 0121](0121-ide-doc-and-the-editor-buffer.md), applied in B-02)  
**Date:** 2026-12-18 · **Decided by:** lead agent (Claude) under spec §13.0 · **Tickets:** A-04, B-01, B-02

## Context
The spec puts the authoritative document model in `ide-doc` (B-01/B-02). That model holds
the rope, edit history, versions, and LSP/index sync. It doesn't exist yet, and the demo
needs open, edit and save tonight, without ever silently overwriting a file.

## Research
- gpui-kit's `EditorState` (gpui-base `input` module) owns a `ropey::Rope`. It has
  incremental tree-sitter highlighting and undo/redo, and it emits `InputEvent::Change`.
- Its API is enough for the demo: `value()`, `set_value`, `cursor_position`,
  `set_cursor_position` and `set_readonly`.
- It has no external buffer API: the rope can't be shared with another owner.
- For saving, `ide_fs::write_text_checked` compares a `FileStamp` (mtime + length) taken at
  read time with the file on disk. It refuses with `WriteError::Conflict` when they differ,
  and it writes through temp file + rename (falling back to in-place when rename is denied).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. EditorState owns the text; `Tab` keeps path, stamp, dirty flag and version; save goes through ide-fs conflict checks | One copy of the text; incremental highlighting | No new crate tonight | Built-in editor features (undo, find, selection) | Must be re-plumbed when ide-doc lands |
| B. Build a minimal ide-doc now and mirror it into EditorState | Two copies, synced on every keystroke | Premature API decisions without B-01's research | Same | Risk of baking in a wrong document model |
| C. Write our own editor element over ide-doc | Best long-term control | Weeks of work | Unpolished for the demo | Misses the demo |

## Decision
Option A, as an interim.

- `editor::Tab` holds the path, the `FileStamp`, a dirty flag and a version counter. The
  counter is bumped on every `Change`.
- Save writes `state.value()` through `write_text_checked`. On a conflict it asks
  **Overwrite / Reload from Disk / Cancel**.
- Close and quit with unsaved changes ask **Save / Don't Save / Cancel**.
- Files that aren't valid UTF-8 open read-only, so a lossy decode can never be written back.

## Reasoning
1. Performance: a single rope with gpui-kit's incremental parse. Nothing is copied per
   keystroke.
2. Developer experience: no speculative ide-doc API. B-01 can design it from the spec rather
   than from demo constraints.
3. UI polish: the full editor (selection, find, undo, IME) for free.

## Consequences
- When ide-doc lands, `Tab.state` stays as the view. The text either moves into ide-doc with
  EditorState fed from it, or gpui-base grows an external-buffer hook. This is decided in
  B-01.
- Dirty state isn't undo-aware: undoing back to the saved text still shows the file as
  modified.

## How to overrule
Only `editor.rs` (about 600 lines) depends on this. Replacing the text owner doesn't touch
the workspace, pickers or outline.
