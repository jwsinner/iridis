# 1113 — Encodings stay UTF-8 only; files that are not UTF-8 text open read-only and say what they are

**Status:** accepted (extends ADR 0124)
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch K1, under spec §13.0 · **Tickets:** hardening K1; VSC-25 (im1), JB-35 (im3), ZED-42 (im2) · **Related:** ADRs 0124, 1070, 1100

## Context
Other editors lose or garble text in three ways:
- at buffer and chunk boundaries, as VS Code did with GB2312 files truncated at 64 KiB;
- when undo crosses an encoding change;
- by guessing an encoding wrong.

Iridis decodes only UTF-8 (ADR 0124):
- A file that isn't valid UTF-8 opens as a lossy decode, read-only, and is never written.
- A UTF-8 BOM is kept.
- The safe writer (ADR 1070) writes the rope's chunks through a 256 KiB buffer.

What the batch had to establish:
- Does anything break at that boundary?
- Does undo of multi-byte text restore exact bytes?
- What happens to UTF-16 and UTF-32? Their BOMs (`FF FE`, `FE FF`) are invalid UTF-8, so
  such files were already lossy and read-only. A UTF-16 file without a BOM, mostly ASCII,
  is *valid* UTF-8 full of NUL bytes, and opens editable.
- Does the user know why a file opened read-only, or that it may be binary?

## Research
- **VS Code.** `files.encoding` and `files.autoGuessEncoding` (off by default; jschardet).
  The status bar offers Reopen with Encoding and Save with Encoding. A file of NULs is
  treated as binary and not shown in the editor.
- **IntelliJ.** It detects encoding per file (BOM, then project or IDE setting, then a
  guess), and has a status-bar widget to reload or convert. Binary files open in a viewer.
- **Zed** (issue text only, ZED-42). UTF-8 only until recently; non-UTF-8 files failed to
  open, or opened lossy.
- **Elixir sources are UTF-8 by the language's definition.** The compiler rejects others.
  So other encodings matter only for files beside the code: legacy CSV, Windows-authored
  text, UTF-16 from PowerShell's `Out-File` (UTF-16 LE with a BOM by default in Windows
  PowerShell 5.1).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. UTF-8 only; name what the file is (UTF-16/32 by BOM, invalid UTF-8, NUL bytes) in the notice** | One BOM check and one NUL scan of the first 8,000 bytes per open | Small, in `ide-doc::io` | The notice says why the file is read-only | UTF-16 files can't be edited |
| B. Decode and encode UTF-16 and Latin-1 (`encoding_rs`) | A transcode per open and save | A new crate; offsets in the rope stop matching file bytes | Edits more files | A new feature in the hardening window; a wrong guess garbles a save |
| C. Leave as is | — | — | "Opened read-only" without saying why; a NUL-laced file looks like text | — |

## Decision
**A.**
- `ide_doc::NotText::of(bytes, valid)` checks, in order:
  - a UTF-32 BOM, checked before UTF-16 because `FF FE 00 00` starts with UTF-16 LE's
    BOM;
  - a UTF-16 BOM;
  - invalid UTF-8;
  - NUL in the first 8,000 bytes (git's binary heuristic).
- `LoadedFile::not_text()` carries the result.
- **What opens read-only doesn't change:** invalid UTF-8, which includes every file with
  a UTF-16 or UTF-32 BOM. Such a file is lossy, read-only and never written, as before.
- **A file with NUL bytes stays editable.** That includes UTF-16 without a BOM. It is
  valid UTF-8, and saving it round-trips byte for byte. It gets the notice "File contains
  NUL bytes: it may be binary".
- **The notices** (status bar, on open and when a reload makes the file lossy):
  - "File is UTF-16, not UTF-8: opened read-only so it is never saved garbled", and the
    same wording for UTF-32;
  - "File is not valid UTF-8: opened read-only".

## Consequences
New tests in `crates/ide-doc/tests/encodings.rs`:
- **`a_bom_survives_edits_saves_reloads_and_recovery`.** Passed on main.
- **`multi_byte_characters_across_the_write_buffer_round_trip`.** é at 256 KiB and 😀 at
  512 KiB, with and without a BOM. Passed on main: Immune, because the writer splits
  chunks at byte level and writes bytes, never chars.
- **`undo_and_redo_of_multi_byte_text_restore_exact_bytes`.** Passed on main: Covered.
- **`utf16_and_8_bit_files_open_read_only_and_are_never_written`.** UTF-16 LE and BE with
  BOMs, Latin-1 and CP1252: read-only, edits and saves refused, bytes untouched. Its
  read-only half passed on main (Covered). Its `NotText` half is new API, so it can't be
  built on main.
- **`a_snapshot_from_the_first_release_format_is_read`.** For ZED-14: a hand-written
  `iridis-recovery 1` snapshot still restores.

Verdicts:
- VSC-25: Immune for truncation and undo, and Covered for BOMs and UTF-16. The notice
  now says why a file is read-only.
- JB-35: Covered.
- ZED-42: Immune, now with a named notice.

Not done: Reopen with Encoding, and transcoding. Both are new features.
