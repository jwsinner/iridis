# 0432 — Undo, redo and project replace reach the highlighter as regions: a ring of recent bulk edits and their inverses

**Status:** accepted
**Date:** 2026-12-18 · **Decided by:** implementing agent for P-08, under spec §13.0 · **Tickets:** P-08 (also B-05, C-07)

## Context
The highlighter learns about an edit from gpui-kit as one range: start, old end, new end
and the new text. gpui-kit has no public batched edit (ADR 0433), so a reformat and a
project replace are both one `replace` of the span from the first change to the last.
Only the `Split` hint the editor sets just before that call (ADR 0361) tells the
highlighter which regions in the span really changed.

Undo and redo get no hint. gpui-base replays the history entry of that one `replace` as
one edit: `(start, start + new_len, start + old_len)` for undo and the reverse for redo
(`replay_history`). Each arrives as a whole-span edit. On `main` an undo of the 10k-line
reformat cost **58–61 ms** on the UI thread and its redo **46–53 ms**, both single-span
reparses. Project replace in one file (B-05's `apply_file_plan`) set no hint at all
(46–51 ms for 387 hunks).

## Alternatives

| Option | 1. Performance (undo of a 10k-line reformat) | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Keep recent bulk edits with their inverses; match an incoming edit by its span and by the text it produced** | Same path as the edit (ADR 0431): 5.8–8.6 ms | Contained in `syntax.rs`; nothing new in gpui-kit | — | Memory: bounded ring |
| B. Treat an undo as a span edit, detached with no focus (ADR 0431's large-span rule) | ~10 ms (one coarse tree edit over the span) | No ring | The view's colours are approximate until the install | — |
| C. Hook gpui-kit's undo manager to emit our regions | Best | Needs `pub` history APIs (fork) | — | No fork (ticket) |
| D. A full reparse on undo, off-thread with frozen colours | ~1 ms | Simple | Visible colours wrong for ~50 ms | — |

## Decision
Option A (`editor/syntax.rs`):

1. **Remember.**
   - When the highlighter applies a hinted edit, it keeps the `Split` (span key and pieces)
     and its `inverse(old)`.
   - The inverse is built from the old text: each piece maps to the range its replacement
     occupies in the new text, paired with the old bytes it replaced.
   - The ring keeps at most 8 edits and 8 MiB of replacement text (`RECENT`,
     `RECENT_BYTES`), oldest dropped first, with duplicates removed. That covers the undo
     steps a user walks back through after a format or a replace.
2. **Match.** For an edit with no hint, the highlighter looks for the newest remembered
   edit with the same `(start, old_end, new_end)` key. That edit must also have
   `produced` the editor's new text: its replacement strings sit where it would put them.
   An undo and a redo of a same-length edit share a key, so the key alone is not enough.
   The cost is a slice comparison per piece, which is µs.
3. **Apply** the match like a hinted edit: as regions, detached when large (ADR 0431),
   else `edit_disjoint_deferred`. The result is still checked against the editor's text
   and resynced if it differs. A wrong match can therefore cost time, but it cannot
   produce a wrong highlight.
4. **Project replace** (`Editors::apply_file_plan`): when two or more edits are enabled,
   it now sets the same `Split` hint from the plan's ranges and replacement strings, and
   clears it after the replace. The reformat sets the hint from two hunks up (it was
   2–256 before; the 256 cap, `MAX_PIECES`, is gone because detached regions stay cheap at
   any count).

## Consequences
- Measured in the app on llvmpipe at load ~20–34, from the UI thread's handler: undo
  5.8–8.6 ms, redo 7–8 ms, replace 6–6.6 ms, replace undo 5.8 ms. On `main` these took
  46–149 ms.
- Up to 8 MiB of replacement text is held per open large file that saw bulk edits. The
  undo history already holds the same text, so this at most doubles it, and only for the
  last 8 bulk edits.
- A gpui-kit with a public batched edit (ADR 0433) would make the hint and the ring
  unnecessary: its own `replay_history` would deliver the regions.

## How to overrule
Set `RECENT` to 0 in `editor/syntax.rs`. Undo and redo then fall back to ADR 0431's
large-span rule (detached, no focus).
