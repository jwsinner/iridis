# 1142 — Console lines are bounded, and multi-line progress redraws replace their lines

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch M, under spec §13.0 · **Tickets:** hardening M (JB-31, JB-30, stdin in pipe-mode runs) · **Related:** ADRs 0800, 0801, 0808, 1127

## Context
JB-31: run output from programs that never end a line (progress dots, a binary dump) or
that redraw several lines with cursor movement (multi-line progress) floods the console.
On main:
- **An endless line.** The pipe-mode console (`LogBuf`) trims by whole lines, so one
  unbounded line could not be trimmed. 12 MiB of dots kept 12,582,912 bytes, three times
  `LOG_CAP` (4 MiB). The readable output's `Splitter` (`ide-output`) let its open line
  grow just as far.
- **Cursor-up redraws.** `ESC [ n A` and erase-line were dropped as unknown escapes, so
  each redraw appended a new copy. 1,000 frames of a two-line progress display left
  2,002 lines instead of 4.

## Decision
1. **A line cap of 64 KiB** (`LINE_CAP`) in `LogBuf` and in `Splitter`. A longer line
   continues on the next one. Nothing is dropped beyond `LOG_CAP`'s existing trim. The
   cap is checked once per chunk, not per character (the open line is cut at a character
   boundary after the chunk). A per-character check cost 14.7 % more instructions in
   `LogBuf` and 2.8 % in `Splitter` on the flood sample; once per chunk costs nothing
   measurable.
2. **Redraws in `LogBuf`.** Cursor up (`ESC [ n A`, `ESC [ n F`) rewrites the lines it
   moves over: the text below the cursor, about to be redrawn, goes. Column 1
   (`ESC [ G`) and erase line (`ESC [ 2 K`) act as a carriage return. As in a terminal,
   the cursor stops at the top of a 100-line screen, so a line further up is never
   rewritten however often a program moves up. One sequence moves at most 1,024 lines.
   A raw SUB byte (0x1a) in the output is dropped.
3. **Stdin stays end of file.** It was already Immune: pipe-mode runs spawn with stdin
   from the null device (`CommandSpec::new`), so `IO.gets` reads `:eof` at once instead
   of waiting. A gated test now holds this.
4. **JB-30 (another test's output in a test's console span)** is Covered by design. A
   span is exact only when no other test ran beside it (`ConsoleSpan::alone`), and the UI
   says "(may include other tests' output)" otherwise. A unit test now holds it.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Line cap + cursor-up within a screen** | One length check per chunk; truncation only on a redraw | Progress shows its last frame; a huge line stays readable in pieces | No flood of copies | A program that moves up and then down (`ESC [ B`) to keep lines below loses those lines: rare in Mix, Hex and esbuild output |
| B. A full terminal emulator for pipe mode | A grid per run; cost on every byte | Exact | Exact | A second terminal model to keep; pipe mode is meant to be plain text |
| C. Drop the line past the cap | — | Loses output | — | Never lose output |
| D. Leave it (main) | Memory grows without bound | 2,002 lines for 4 | Flood | — |

## Tests
- `crates/ide-ui/src/runtime_ui/log.rs` (`hardening_m`):
  - `an_endless_line_stays_bounded` failed on main ("12582912 bytes kept");
  - `cursor_up_redraws_replace_their_lines` failed on main (`left: 2002, right: 4`).
    It also checks the 100-line screen top.
- `crates/ide-output/src/clean.rs::hardening_m::an_endless_line_is_cut_into_bounded_lines`
  failed on main, because the open line grew to megabytes.
- `crates/ide-proc/tests/elixir.rs::a_pipe_mode_program_reading_stdin_sees_end_of_file_and_finishes`
  (gated).
- `crates/ide-exunit/src/rerun.rs::overlapping_tests_are_never_given_each_others_output_as_their_own`.

## Not done
The readable output (`ide-output`) does not apply cursor-up redraws. It shows each frame
of a multi-line progress display. Its lines are bounded, so this is noise, not growth.
