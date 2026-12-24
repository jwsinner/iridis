# 1110 — A file reloaded from disk is diffed and applied as one undoable edit; cursors and scroll stay with their code

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch K1, under spec §13.0 · **Tickets:** hardening K1; ZED-01 (im2 catalogue), JB-21 (im3), ZED-44, ZED-26 · **Related:** ADRs 0121, 0124, 0432, 1100, 1115

## Context
Another program often rewrites an open, clean file: `mix format` in the terminal, `git
checkout` or `git stash`, an AI agent, a generator. Iridis reloaded such a file with
`EditorState::set_value`. That call puts the cursor at the top, resets the scroll and
clears the undo history. After a reload the user lost their place, and Ctrl+Z could no
longer go back to the text from before. This is ZED-01, reported against Zed and VSCodeVim,
and JB-21, where IntelliJ's undo fails or is refused after a reload.

## Research
- **VS Code** (as its issue tracker describes it). A clean file changed on disk is
  reloaded into the same text model as an edit. Undo goes back past the reload, and the
  cursor stays near its line. The issues the catalogue cites are cases where that broke.
- **IntelliJ.** "Reload from Disk" is a command that can be undone. The automatic reload of
  an unmodified document goes through the document's own change machinery (a diff, so
  markers survive). JB-21's issues are cases where that undo record is dropped or
  mismatched.
- **Zed** (issue text only, ZED-01). The reload took the text wholesale; reporters ask for
  a diff so the cursor and undo survive.
- **What we already had.** `ide_doc::Reformat::plan(old, new)` is the formatter's plan:
  prefix and suffix trimming, then imara-diff's histogram line diff, giving one narrowed
  edit plus regions for the highlighter. `format::apply_reformat` applies it to the view
  as one edit, mapping selections and keeping the first visible line (ADR 0432). gpui-base's
  `replace` records one undo step and works on read-only views.
- **Cost.** `Reformat::plan` on a 10,000-line file, measured in a debug build in the
  unit test `planning_a_10k_line_reload_is_cheap`: 13.2 ms with one line changed and 3.9 ms
  with every line changed. Both runs are off the UI thread, beside the read.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Diff off the UI thread; apply the narrowed edit with the formatter's plan** | The diff runs beside the read; the UI thread does one `replace` | Reuses the formatter's tested code | Cursor, selections and scroll stay with their code in every view; Undo and Redo work | The undo entry holds both texts: capped |
| B. `set_value`, then restore the cursor line and scroll | Cheapest | Small | The cursor keeps its line *number*, not its code; no undo | ZED-01's undo half stays open |
| C. A whole-text `replace` (select all, replace) | One copy | Small | Undo works, but cursors collapse to the end | Highlighter reparses everything |
| D. Many small edits, one per hunk | More UI-thread work per hunk | gpui-base has no public transaction: N undo steps | Undo takes N steps | Breaks "one undo" |

## Decision
**A.**
- When the disk check finds a clean tab's file Modified, `reload::reread` reads it and
  plans it on the background executor. The plan is made against the rope and version the
  check captured.
  - `Plan::Same`: the bytes equal the buffer, so it is adopted with no edit.
  - `Plan::Edit`: one `Reformat`.
  - `Plan::Whole`: old plus new text over `DIFF_LIMIT` (32 MiB).
- **On the UI thread, if the document is still at that version:**
  - Each mirror view's selections and scroll are mapped through the plan.
  - `format::apply_plan` applies the edit to the owner view as one edit.
  - The edit's own event finishes the reload (`reload_edit_synced`). The document adopts
    the file as its saved state from the view's text (`reload_from_view`). Then the
    mirrors get their mapped selections, and diagnostics, lint, git marks and the language
    server are refreshed.
- **If the document moved on,** or the plan is `Whole`: the text is replaced whole as
  before, but each view's cursor and scroll are restored (`split::ViewState`).
- **After Undo** the buffer holds the pre-reload text. That differs from the file, so it is
  dirty. After Redo it is clean once typing pauses (`refresh_dirty` compares content,
  ZED-44).

## Consequences
- **ZED-44** (clean after undo to the saved text): Covered.
  `ide-doc/tests/edits.rs::undo_back_to_saved_text_is_clean_after_refresh` covers it, and
  the journey `reload-keeps-undo` (step 4) checks it in the app.
- **ZED-26** (spurious "changed on disk"): Covered.
  - Stamps are hashes of the bytes read, so a `touch` is `DiskState::Touched`, with no
    banner.
  - A rewrite with the same bytes, as `git checkout` does through a rename, compares equal.
  - Our formatter never writes the user's file: Expert returns edits, and the `mix format`
    fallback writes a scratch file.
  - The journey's steps 5 and 6 show all of this with unsaved text.
- **Tests.** Unit tests are in `editor/reload.rs`: one small edit, cursors keeping their
  line when lines are added above, same text and huge files, a line-ending rewrite applied
  exactly, and the 10k-line cost. The GUI journey `reload-keeps-undo` failed on main
  ("the reload moved the cursor: line Some(1), want 33") and passes on the branch.
- Large-file read-only views (lossy decode, ADR 0124) still take the whole text. Nothing
  can be typed in them, so there is no undo to keep.
