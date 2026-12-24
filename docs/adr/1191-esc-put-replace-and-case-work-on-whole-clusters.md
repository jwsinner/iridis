# 1191 — Esc, put, `r`, `~` and Replace-mode Backspace work on whole clusters

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch R, under spec §13.0 · **Tickets:** hardening R (review findings 1, 8, 9, 11) · **Related:** ADRs 1135, 1190

## Context
On main, with ADR 1135's grapheme steps in place, these still worked on code points:
- **Esc** after typing a combining mark or an emoji modifier stepped back one code point,
  into the cluster; the next key panicked (`is_char_boundary` assertion). `:help i_<Esc>`:
  the cursor moves one character left.
- **Replace mode's Backspace** put back only the first code point of what it replaced:
  `Rz<BS><Esc>` on `e\u{301}x` gave `ex`, on `👍🏽x` gave `👍x` (`:help R`, `:help
  replace-mode`: Backspace restores the original characters).
- **Visual `r`** replaced each code point: `vr-` on a ZWJ family gave five dashes
  (`:help v_r`: every selected character).
- **Charwise `p`, counted `r` and `~`** set the cursor at `start + len - 1`, a byte inside
  the last cluster put: `2r🇩` on `ab c` gave `🇩¦🇩c` (`:help p`, `:help r`: the cursor
  ends on the last character).

## Decision
1. **`Text::put_end(lo, hi, new)`**: the start of the cluster that ends a put once `lo..hi`
   is `new`, segmented over the put text and the cluster on each side only (a put can join
   with its neighbours, as two regional indicators do). `p`, visual `p`, counted `r`, `~` and
   insert's Esc (`back_from_insert`, which stays put at a line start) use it.
2. **Replace mode records the cluster it replaced** (a `String`), and Backspace puts it
   back whole.
3. **Visual `r` maps clusters**: one replacement character per cluster; clusters holding a
   line break stay.
4. **Blockwise put and block insert** count columns in clusters (ADR 1190).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Segment the put text with its two neighbours** | Reads two clusters beyond the put | Cursor where Vim puts it | Block cursor on a whole glyph | — |
| B. Step back with `Text::prev` from the end | Same | Wrong when the put joins its right neighbour (flags) | — | Caret inside the joined cluster |
| C. Leave it (main) | — | Panics after Esc | Broken accents | Lost marks after Replace |

## Tests
`vim::tests::hr::leaving_insert_mode_steps_back_over_a_whole_cluster` (main: panicked),
`replace_mode_backspace_puts_back_the_whole_cluster` (main: 3 of 3 failed),
`replace_put_and_case_work_on_clusters` (main: 7 of 7 failed; `vr-` on a ZWJ family gave
`-----x`, `2r🇩` left the cursor inside a flag, `~` on `xe\u{301}` put it on the mark).
