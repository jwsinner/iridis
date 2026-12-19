# 0581 — The expansion reaches the output editor as a difference: one span replaced, reparsed incrementally, scroll and selection kept

**Status:** accepted
**Date:** 2026-12-19 · **Decided by:** the C-18b agent · **Tickets:** C-18b (amends ADR 0504's apply)

## Context
C-18 applied every answer with `EditorState::set_value` on the whole output and a new
highlighter over the worker's fresh parse (ADR 0504). Under Xvfb that cost 10–30 ms on the UI
thread (`applied − service`), mostly gpui-kit relaying out the whole text and the highlighter
being rebuilt, and it reset the scroll position to the top on every answer. With no typing
pause (ADR 0580) an answer arrives after most keys, so this would be paid per key.

An edit in a quote body changes a few bytes of the expansion: `-` before `unquote(value)` turns
`500` into `-500`.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| A. `set_value` as in C-18 | Whole relayout and highlighter per answer | Simple | Scroll jumps to the top every time |
| **B. Common prefix and suffix → one `replace` of the differing span; the output's own `ElixirHighlighter` reparses incrementally (ADR 0431's path for small edits)** | Work proportional to the change; only the changed region's highlights are recomputed | ~40 lines, a unit-tested `diff_span` | Scroll and selection stay; unchanged code does not flicker |
| C. A line diff (`similar`/`imara-diff`) applied as several regions with a `Split` hint (ADR 0361) | Fewer reparsed bytes when two far-apart regions change | More code; needs the hint plumbing for a read-only editor | Same as B |
| D. Keep `set_value`, but preserve scroll | Same cost as A | Simple | Scroll kept, still a full re-layout |

## Decision
Option B (`MacroPanel::show`, `crates/ide-ui/src/macro_ui/mod.rs`):
- `diff_span(old, new)` finds the common prefix and suffix on character boundaries. The
  output's selections are mapped through the edit, the span is selected and replaced
  (`replace` is allowed on the read-only output), the selections and the vertical scroll are
  put back. The highlighter sees one `InputEdit` and reparses incrementally on the UI thread,
  as for a keystroke in a tab (~µs to ~1 ms for these sizes).
- **Fallback to a whole replacement** with the worker's parse when the panel shows nothing
  yet, when the expansion is of another call (module, name, line: a new document starts at
  the top), or when the change is larger than `DIFF_APPLY_MAX` (16 KiB removed + added, the
  size at which ADR 0431 moves a reparse off the UI thread).
- **The worker skips the whole parse** when it expects the panel to take the difference: the
  service callback keeps the last expansion's call and text and builds `ParsedFile` only when
  the same test says "whole replacement". If the panel needs a parse it did not get (an answer
  it never showed came in between), it parses on the UI thread; that is the rare path.
- Decorations (unquote frames, hygiene underlines) are recomputed from the new marks as
  before: they are a few hundred ranges at most.

C (multi-region) is not needed: answers during typing differ in one place, and the
incremental reparse already reuses the tree outside the span.

## Consequences
- The UI's share of an answer is the replace, the incremental reparse of the span and the
  decorations; measured in the app by the driver's `applied` (ADR 0583).
- The output keeps the user's scroll position and selection while the expansion changes.
- `set_value` is still used for the first expansion and for another call, so the C-18
  behaviour (start at the top for a new expansion) is kept where it is wanted.

## How to overrule
Set `DIFF_APPLY_MAX` to 0 in `macro_ui/mod.rs`: every answer is a whole replacement (C-18),
with the scroll kept for the same call.
