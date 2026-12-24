# 1135 — The cursor steps over grapheme clusters; `j` and `k` keep the screen column; `~` maps a character to one character

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch K2, under spec §13.0 · **Tickets:** hardening K2; VIM-11 (im2) · **Related:** ADRs 0670, 0684

## Context
The engine stepped by `char`:
- `x` on a decomposed `é` (`e` + U+0301) left the accent behind;
- `x` on `👍🏽`, a ZWJ family or a flag deleted one code point of it;
- `l` stopped inside them.

`j` and `k` kept the *character* column, so on a line with CJK characters (two cells wide)
or tabs, the cursor landed left or right of where it was drawn. `~` used Rust's full case
mapping: `İ` became `i̇` (two characters) and `ß` became `SS`.

Vim's rules:
- `:help mbyte-combining`: a character with its composing characters is one character for
  the cursor and for `x`.
- `:help 'curswant'`: `j` and `k` keep the screen column.
- `~` maps one character to one character.

## Decision
1. **`Text::next` and `Text::prev` step over extended grapheme clusters**
   (`unicode-segmentation`, already in Cargo.lock through gpui-kit):
   - ASCII is a fast path; `\r` and `\n` stay their own units;
   - other text is segmented in a window of 128 bytes around the position;
   - motions, `x`, `r`, `dl` and the block cursor use them.
2. **Screen columns** (`Text::vcol`, `Text::at_vcol`) count cells with `unicode-width`, also
   in Cargo.lock already. A tab counts to the next multiple of 2, the editor's drawn tab
   width (gpui-base `TabSize` default). `j`, `k` and the other line motions that keep a
   column use them.
3. **`~`, `gu` and `gU` map a character to one character**: the first character of a
   multi-character lower case (`İ` → `i`), the character itself when the upper case is
   several (`ß` stays `ß`).

Both crates are dependencies of ide-ui now, at the versions the lock already has. No new
code enters the build.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Grapheme steps with an ASCII fast path; screen columns by cell width** | ASCII unchanged; other text segments 128 bytes per step | Matches Vim and what is drawn | The block cursor covers the whole cluster | Cell widths are Unicode's, not the font's (as in Vim) |
| B. Ask the editor's layout for positions | Layout queries per motion | Exact for the font | — | The engine is pure and testable without GPUI (ADR 0670); this would end that |
| C. Leave it (main) | — | Broken accents and emoji | Cursor in the middle of a glyph | Edits that split clusters |

## Tests
`crates/ide-ui/src/vim/tests/k2.rs::graphemes_wide_characters_and_tabs`: 14 of 14 cases failed
on main. For example, `x` on `e\u{301}x` gave `\u{301}x`; `j` onto `漢字ef` from column 2 gave
`漢字¦ef`; `~` on `ß` gave `SS`. `crates/ide-ui/src/vim/text.rs::graphemes_and_screen_columns`
covers the helpers.
