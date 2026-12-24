# 1192 — The line-ending check covers every break an edit makes; linewise put and insert deletes take a whole `\r\n`

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch R, under spec §13.0 · **Tickets:** hardening R (review findings 2, 4, 5) · **Related:** ADRs 1112 (CRLF), 1190

## Context
ADR 1112 converts the breaks an edit inserted to the file's ending, over the diff of the
text before and after. On main:
- **`=G` in a CRLF file left the last break LF**: `  end\r\nend` re-indented to
  `    end\nend`. The diff's common suffix took the old `\n` of `\r\n`, so the span stopped
  before the new bare `\n`.
- **A linewise put after a last line with no break** (`ddp`, `yjGp`, `Vyjp`, `:y` then `p`,
  `"2p`) put `\n` + the register's text, whose `\r\n` lost its `\n` at the end: `ddp` on
  `a\r\nb` gave `b\r\na\r`, a lone CR (`:help linewise-register`).
- **Insert's `<C-w>`, `<C-u>` and `<C-h>` at a line start** deleted only the `\n` of a
  `\r\n` and left `ab\rcd` (`:help i_CTRL-W`, `:help i_CTRL-U`, `:help 'backspace'`
  `eol`).
- **`3o` and `o.` on CRLF text** made blank lines: the insert's start went stale when the
  check added a `\r` before it.

## Decision
1. **`line_endings::conversion`** widens the span: when the edited text ends at a `\n` that
   the diff's suffix took from a `\r\n` (or the reverse for LF files), the span takes that
   break too; when the span starts on the `\n` of a `\r\n`, it starts at the `\r`. The
   editor and the Vim test simulator call the same function.
2. **Linewise put after a last line with no break** moves the register's own break, all of
   `\r\n` or `\n`, before the text.
3. **Insert-mode deletes over a line break** take the whole `\r\n` (`Text::prev`, ADR 1190).
4. **The insert's start follows edits that are not Vim's own** (`observed_edit`), such as
   the line-ending check's.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Widen the diff span by one break at each end** | Two byte reads more | Every break an edit makes is converted | — | — |
| B. Convert the whole file after each edit | O(file) per keystroke | — | — | Rewrites a mixed file's own bare lines |
| C. Make each Vim operator write `\r\n` itself | — | Every operator must know the file's ending | — | Pastes and LSP edits still slip |

## Tests
`editor::line_endings::tests::the_converted_span_covers_every_break_the_edit_made`
(CRLF, LF, lone CR and mixed files), `vim::tests::hr::reindenting_a_crlf_file_keeps_crlf`
(main: `…  end\nend`), `a_linewise_put_after_the_last_line_leaves_no_cr` (main: 12 failed),
`insert_deletes_at_a_line_start_take_the_whole_break` (main: 10 failed, `ab¦\rcd`), and the
CRLF table rerun of ADR 1194 (main: 12 of 478 runs failed, `3ob<Esc>` and `o.` among them).
