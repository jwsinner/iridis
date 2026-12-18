# 0162 — Replace: plan from the searched text, full preview, per-file edits applied by the caller, refusal on any change since the search

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** lead agent (Claude) under spec §13.0 · **Tickets:** B-05

## Context
B-05 acceptance: "replace shows a full preview and applies as one undoable operation per
file; dirty buffers are searched from ide-doc". Spec ED-04: "a dirty buffer is never
silently overwritten". The editor owns undo for open documents (ADR 0121); ide-doc owns
conflict-checked saves (ADR 0124). The search reports, per file, the `Source` it read
(`Disk { len, hash }` or `Buffer { version }`, ADR 0161).

## Research
- ripgrep's `-r` only rewrites its output; it never edits files, so there is no engine to
  reuse for applying replacements.
- Captures: regex-automata's `Captures::interpolate_bytes_into` expands `$1`, `${name}`,
  `$$` — the same template syntax as the regex crate and ripgrep's `-r`.
- Conflict detection cost: xxh3 of a file is ~30 GB/s (B-01); re-reading the few files
  being replaced is negligible next to the user's review time.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Plan from the searched text (re-read + verify), edits + preview arenas, caller applies** | One read and hash per replaced file | Edits are plain byte ranges: the GUI applies them through the editor (one undo group), headless code through an ide-doc transaction | Full before/after preview; per-match untick | — |
| B. Replace directly from search results (no re-read) | No second read | Must keep every file's text from the search | Same | Stale results could write over changes made since |
| C. ide-search writes all files itself | Same | Bypasses the editor's undo and ide-doc's conflict-checked save for open files | No undo for open files | Violates ADR 0121 |

## Decision
Option A.

- `ReplacePlan::new(&query, replacement, &files, &targets, &overlays)`: for each target
  (file index + the `Source` the search saw) re-read the text (overlay rope for buffers,
  disk for files); if it is not exactly what was searched (version differs; length or xxh3
  differs; deleted; unreadable) the file goes to `plan.conflicts` with a reason and is not
  touched. Otherwise the same line-oriented matching as the search computes `PlannedEdit`s
  (byte range, line, replacement bytes in an arena, `enabled`). Literal queries use the
  replacement verbatim; regex queries expand captures.
- `FilePlan::preview_into(&mut Preview)`: every changed line before and after, with the
  removed and inserted ranges, from the same edits.
- Applying, one operation per file, always by the caller:
  - **open documents**: `check_buffer(version, text)` then the enabled edits in reverse
    order through the editor (gpui-kit) as one transaction → one undo group; or headless,
    one `ide_doc::Transaction`;
  - **closed files**: `apply_to_disk(path)` re-checks length + xxh3 against the search, then
    writes atomically (temp file + rename, in place if the rename is refused), preserving
    the BOM; it refuses `Buffer` sources (`WrongSource`).
- `new_text()`/`new_file_bytes()` give the full result; tests prove preview lines = lines of
  `new_text()` = text after the ide-doc transaction, and one undo restores the original.

## Reasoning
1. Performance: one extra read + hash per replaced file; plans are flat arenas; nothing is
   re-searched across the project.
2. Developer experience: the GUI gets byte ranges in ide-doc coordinates (BOM excluded), the
   same coordinates as search hits; conflicts are values with reasons, not errors to parse.
3. UI polish: full preview with per-match toggles; files changed since the search are listed
   ("changed on disk — search again") instead of silently replaced or skipped.

## Consequences
- B-05's GUI half: preview panel, per-match toggles, "Replace all" applying open files
  through the editor and closed ones with `apply_to_disk`, then B-06's watcher sees the new
  stamps (`apply_to_disk` returns `(len, hash)`).
- Not done: case-preserving replace (C1 polish), replace across a multi-file undo stack
  (each file is its own undo group, as the ticket asks).

## How to overrule
Option B: keep each searched file's text in the batch and skip the re-read; the conflict
check then happens only at `apply_to_disk`/`check_buffer` time.
