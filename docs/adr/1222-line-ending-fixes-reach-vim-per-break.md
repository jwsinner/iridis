# 1222 — The line-ending check tells Vim each break it fixed, and puts a new line after the existing break

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch U, under spec §13.0 · **Tickets:** hardening U (review finding 2) · **Related:** ADRs 1112, 1192, 1221

## Context
In a CRLF file the editor converts a typed `\n` (ADR 1112) by undoing the edit and
replacing it with the converted text. Vim heard the undo and the replace as two edits it did
not make. The undo's range starts before the break `o` had just opened, so the insert's start
moved before it: `o` then `.` gave a blank line and joined the next line to the text, and
`3o` likewise (16 failed cases, e.g. `"a\r\nx\r\n\r\n¦xx\r\nb"`; the CRLF rerun's `3ob`,
`ob.` and a visual-block `c`).

A second cause: the conversion's diff of `o` on `a\r\n` puts the new text at the `\r`
of the existing break (`a` + `\r\nx` + `\r\n`), so an undo of the conversion leaves the
caret at the end of the line above instead of the line after, unlike LF text.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Skip the check's two events; report each fixed break to Vim (`observed_line_ending`), classed by the session's span (ADR 1221); slide a pure insertion that begins with a break onto the matching existing break** | one pass over the converted span | `.` and counts give whole lines | undo leaves the caret as on LF text | the check and Vim share a count of events to skip |
| B. Convert in the engine before the edit | — | the editor's own typing (handed back to it) still meets the check | — | two converters |
| C. Let Vim diff each event against the session text | O(n) per event | the `\r` before the break `O` opens still can't be told from a key typed there | — | — |

## Decision
**A.** `line_endings::conversion_fixes` lists the offsets of the breaks a conversion fixes,
each as it is once the ones before it are fixed; `Editors::vim_line_endings_fixed` passes
them to the engine and skips the undo and replace events. `Conversion::replacement` makes
the text after the existing break when the insertion starts with one (byte reads: a rope
slice panics inside a character).

## Consequences
- **Tests:** `vim::tests::hu::o_then_dot_and_a_counted_o_in_a_crlf_file`,
  `editor::line_endings::tests::conversion_fixes_applied_in_turn_give_the_conversion`, the
  CRLF rerun (475 cases) and the fuzz test. The CRLF journey runs `o` then `k.` and checks
  both lines.
