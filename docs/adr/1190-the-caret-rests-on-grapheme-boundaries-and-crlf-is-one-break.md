# 1190 — The caret rests only on grapheme boundaries, and a `\r\n` is one line break, in Vim and after any edit

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch R, under spec §13.0 · **Tickets:** hardening R (review findings 3 and 11, the fuzz defence) · **Related:** ADRs 0670 (pure engine), 1112 (CRLF), 1135 (grapheme steps), 1191, 1194

## Context
ADR 1135 made `Text::next` and `Text::prev` step over grapheme clusters, but:
- it segmented a 128-byte window around the position. A cluster longer than the window,
  such as a letter with 80 combining marks, was cut at the window's edge;
- `\r` and `\n` were separate units. In a CRLF file, `l`, `h`, `x`, `$`, the block cursor
  and the line-break tests could stop between them. An empty CRLF line looked like a line
  holding one character (`\r`), so `vy$p`, `ylvp`, `<Space>` and `v$yP` did something
  different from the same keys on LF text;
- nothing kept the caret off a cluster's inside once it got there: after a click, after an
  edit that joined two regional indicators into one flag, or after an engine slip. The next
  `char_at` panicked on a byte inside a character (`is_char_boundary` assertion), which a
  random-key run hit 312 times on main.

UAX #29 (extended clusters) already treats `\r\n` as one cluster, and so does gpui-base's own
Backspace (`previous_grapheme_boundary`). Vim treats a composing sequence as one character
(`:help mbyte-combining`) and a file's line break as one line end (`:help 'fileformat'`).

## Decision
1. **Exact boundaries over the rope.** `Text::next`, `prev` and the new `is_boundary` and
   `snap` run `unicode_segmentation::GraphemeCursor` over the rope's chunks, with
   `PreContext` and `NextChunk`/`PrevChunk`, so a cluster of any length is whole. ASCII is
   a fast path (two byte reads). A `\r` followed by `\n` is one unit, and its `\r` is the
   end-of-line class.
2. **The caret is normalised where it enters the engine.** `Vim::adopt` (every step) moves
   a caret that is not on a boundary to its cluster's start, and a visual selection's ends
   too. Outside the command line only.
3. **The editor settles the caret after a run.** When Vim's keys have run, `vim_settle`
   checks the caret (two byte reads for ASCII) and, if an edit joined clusters around it,
   lets the engine adopt it. Text typed next is then never typed inside a cluster.
4. **`char_at` on a byte inside a character** fails the tests (`debug_assert`) and reads the
   character it is in in release builds, instead of panicking in the app.
5. **Columns count clusters** (`Text::col`, `at_col`, `clusters`, `str_clusters`,
   `str_at_cluster`), so block visual mode, `.`'s insert records and the block insert are
   in whole characters.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Exact cursor over chunks; snap in `adopt` and after a run** | ASCII: two byte reads per step; other text reads one cluster's chunks | One rule for every motion and operator; `\r\n` behaves as `\n` | The caret never draws inside a glyph | — |
| B. Keep the 128-byte window, widen it | Larger windows on every step | Still wrong past the window | — | Long clusters (Zalgo text, generated data) still split |
| C. Snap only in the editor, not the engine | Same | The engine's own slips go unseen in tests | — | Engine and editor disagree about the caret |
| D. Normalise CRLF to LF in the engine's text | A copy per step | — | — | Offsets differ from the editor's; every effect needs mapping |

## Consequences
- **Perf:** `edit.input` paired against main with Vim off and on, in `docs/progress.md`
  (hardening R). The checks are a byte read on ASCII text.
- **Tests:** `vim::text::tests::exact_boundaries_across_chunks_and_long_clusters` (a
  300-mark cluster across chunks, 40 flags, `\r\n`, lone CRs), `graphemes_and_screen_columns`,
  `vim::tests::hr::crlf_empty_lines_are_one_line_break` and the standing defences of
  ADR 1194. The `Sim` records a caret inside a character after every step and a caret
  inside a cluster when the keys have run.
