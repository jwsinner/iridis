# 1112 — CRLF stays in the text; every edit's new line breaks take the file's line ending

**Status:** accepted (closes ADR 0124's "new lines typed into CRLF files are LF")
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch K1, under spec §13.0 · **Tickets:** hardening K1; VSC-13 (im1), JB-14 (im3), ZED-10 and VIM-05 (im2) · **Related:** ADRs 0121, 0124, 0433, 1100, 1110

## Context
Documents keep a file's bytes exactly (ADR 0124): a CRLF file holds `\r\n` in the rope.
gpui-base treats the pair as one line break, and its lines end at the `\n`. Everything that
inserts text inserted `\n`, which gave CRLF files mixed endings. git, `mix format
--check-formatted` and CI linters then complain. The affected edits:
- **The editor:** Enter, a paste from an LF clipboard, snippets, completions, Expert's code
  actions.
- **Vim:** `o`, `O`, `p`, `J` and `cc`.
- **Edits made outside the editor:** refactorings, Replace in Files, and generators.

Vim's motions also saw the `\r` as the line's last character, so `$x` deleted it, `A`
typed before the `\n` but after the `\r`, and `J` left a `\r` in the middle of the joined
line.

The four catalogue classes are the same bug in VS Code (VSC-13), IntelliJ (JB-14), Zed
(ZED-10) and VSCodeVim (VIM-05).

## Research
- **VS Code.** The text model holds one EOL per model. Text inserted is normalized to it
  (`model.getEOL()`, `pushEOL`). Mixed files are normalized on open to the majority EOL,
  which changes the file on the next save (VSC-13's sources).
- **IntelliJ.** The document is always `\n` inside. The file's separator is remembered and
  written back on save, and a mixed file is normalized on save to that separator.
- **Zed** (issue text only). The buffer is normalized to `\n` and the file's ending is
  restored on save; ZED-10's issues are paths that skipped that.
- **gpui-base** (our editor). There is no input transform hook. Enter always inserts `\n`.
  The undo manager is private, with no public transaction API. `replace` records one undo
  step.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Keep `\r\n` in the rope; after each edit, an edit whose inserted bytes hold the other kind of break is undone and redone converted, as one undo step; edits made outside the editor convert their own text** | One `contains('\n')` over the inserted bytes per edit; typing never pays more | One check point for the editor; one helper per crate outside it | One undo per edit, cursors kept | An extra undo and redo per multi-line insert |
| B. Normalize to `\n` on open, restore on save (VS Code, IntelliJ, Zed) | A pass per open and save | Every byte offset (LSP, git, search, recovery) maps through the conversion | Mixed files are silently normalized on save | Breaks ADR 0124's byte-exact save; a large change to the document model during hardening |
| C. Bind Enter to insert the file's ending | Cheapest | Small | Covers Enter only | Paste, snippets, completions, Vim and refactorings stay broken |
| D. Patch gpui-base for an input transform | Cheapest | A fork of gpui-base to keep | Ideal | ADR 0433 chose a shim over a fork for the same reason |

## Decision
**A.**
- **The model.** The document's ending is `Document::newline()`: the dominant one when the
  file was read, CRLF only if CRLF outnumbers bare LF. A mixed file keeps its existing
  lines byte for byte, and only new breaks take the dominant ending.
- **In the editor** (`editor/line_endings.rs`):
  - After every edit, `needs_converting` looks only at the inserted bytes, and bails out
    unless they hold a `\n`.
  - If they hold a break of the other kind, `match_line_endings` checks that one Undo
    returns exactly to the text before the edit. If it doesn't, Redo puts it back and
    nothing changes, so undo and redo themselves, which restore old text as it was, are
    never rewritten.
  - Otherwise it replaces the edit's span with its converted text and maps the cursors.
- **Vim's motions** treat the `\r` of a pair as part of the line break (`vim::text`:
  `line_end` and `at_line_break`). `:s` strips `\r\n` before `\n`.
- **Edits made outside the editor convert their own text:**
  - `ide-refactor` `Edits::apply` (and `map_converted` for the cursor target);
  - `ide-search` Replace in Files;
  - `ide-mix` generator capture, for files whose breaks are all CRLF;
  - `ide-hex`, which already did, and the formatter (`reformat::with_line_ending`, already).
  - Text adopted from the file itself is marked and skipped.
- **LF files** get the mirror rule: a pasted `\r\n` becomes `\n`.

## Consequences
- **Tests that failed on main and pass now:**
  - `vim::tests::crlf_files_keep_their_line_endings`: 42 cases, LF against CRLF, native
    and engine paths. At least 47 of its 84 runs failed on main, for example `J` giving
    `abc\r¦ def`, `$x` deleting the `\r`, and `o` giving `X\n`.
  - `ide-search` `a_multi_line_replacement_takes_each_files_line_ending`. On main it left
    `"…do\r\n  a()\n  b()\r\nend\r\n"`.
  - `ide-refactor` `extract_function_in_a_crlf_file_keeps_crlf`. On main it gave
    `"…  end\n\n  defp sum_and_double…"`.
  - `ide-mix` `a_generator_edit_of_a_crlf_file_adds_crlf_lines`. On main it gave
    `"…  get :b\n  get :c\nend\r\n"`.
  - The GUI journey `crlf-line-endings` (Enter, a paste from an LF file, Vim
    `o O A J yyp`, save: 0 bare LF). On main it failed at the paste.
- Unit test `plan::tests::edits_in_a_crlf_file_add_crlf_lines` covers the offset mapping.
- **Cost.** A multi-line insert into a CRLF file does an extra Undo and Redo, plus one
  `replace`, on the UI thread. Typing does a substring test of its one or two bytes.
- **Windows.** The founder checks it with `core.autocrlf=true`: Enter, paste and the Vim
  journey's keys in a checked-out file (`docs/demo/README-windows.md`).
- **Not done:** an explicit "Change Line Endings" command, and a status-bar indicator.
  These are new features, after the hardening window.
