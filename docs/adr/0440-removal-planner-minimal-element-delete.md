# 0440 — Removal planner: delete one list element with its separator, re-parse to prove the result, never edit a non-literal `deps`

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-15, under spec §13.0 · **Tickets:** C-15

## Context
C-15 removes a declared dependency from `mix.exs`. The edit has to be minimal and keep the
file's style, the same as C-12's insertion. It has to handle the first, middle and last
entries, a commented-out entry, multi-line tuples, options, umbrella children and lists on
one line. A `deps` built by code (`if`, `++`, a helper) gets no edit. The preview has to be
byte-identical to the applied text, and one undo has to revert it. C-12's planner
(`ide-hex/src/planner`) already finds the list with tree-sitter (`DepsAnalysis`, element
spans, `DepsShape::{Literal, NotLiteral, …}`) and returns an `EditPlan`: edits against a
base text stamped by length and xxh3, the new text, and a preview. `apply`, the undo
transaction and `apply_to_disk` check that stamp.

## Research
- **What `mix format` produces.** The formatter puts one element per line when the list does
  not fit on one line. A trailing comma never appears after the last element. Comments sit
  on their own line or after the element's comma. Hand-written files also contain
  `[{:a, …}, {:b, …}]` on one line, a trailing comma (fixture `trailing_comma/`), elements
  that share lines with `[` or `]`, CRLF line endings and tabs.
- **What a person deleting the entry by hand does.** On its own line, they delete that line.
  When the entry is the last one, they also delete the comma before it, so the previous
  element becomes the last. On a shared line, they delete the element and one comma: the one
  after it, or the one before it when it is the last element. They leave comment lines
  alone, because a comment above an entry often describes a group ("# Test-only helpers").
- **Other tools.** Structural editors (IntelliJ's PSI `delete()`, toml_edit behind
  `cargo remove`) delete the syntax node together with one separator rather than
  regenerating the container, so the rest of the file keeps its bytes. That is the model
  here, with a re-parse as the safety net, because tree-sitter gives spans, not an
  editable tree.

## Alternatives
| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other |
|---|---|---|---|---|
| A. Regenerate the list (print every remaining element) | One pass | Simple | Loses comments, alignment and the user's layout; the diff touches every line | Breaks "minimal" |
| B. Delete the element's text span only | Trivial | Simple | Leaves `,,`, dangling commas and empty lines | Wrong output |
| **C. Delete the element plus exactly one separator, chosen by layout; re-analyse the new text and refuse if it does not prove out** | 1.5 ms p50 on phoenix-with-deps (`mix.exs` 2.6 KB; two tree-sitter parses) | Rules in one function (`removal()`), checked by property tests | The diff is the one line (or the element) the user expects | Unknown layouts fail closed ("Unsafe"), they are never edited wrongly |
| D. Run `mix format` after deleting | A BEAM start (~0.5–1 s), trusted folders only | Depends on the formatter's version and plugins | Reformats code the user did not touch | Not offline-safe in restricted mode |

## Decision
Option C, in `ide_hex::plan_remove(text, name) -> RemoveOutcome`:
- The name is checked as an app name (`^[a-z][a-z0-9_]*$`), as for adding.
- **Non-literal `deps`** (`if`/`case`, `++`, a helper): `ManualOnly { reason: NotLiteral(..),
  entries, candidates }`. The view offers "Go to the declaration" for the entries found and
  the candidate helper functions. Nothing is edited.
- **Literal list.** With no declaration the outcome is `NotDeclared`. With one declaration
  that is not certain (built by a helper) it is `ManualOnly(Uncertain)`, and with more than
  one, `ManualOnly(Duplicate)`. Commented-out tuples are not declarations, as in C-12.
- **The edit** (element `i` of `n`; `s..e` is the element, `prev`/`next` its neighbours):
  - The only element, with no comments in the list: the list becomes `[]`.
  - On its own line(s) (first on its line, and nothing after its comma but whitespace or a
    comment, and `]` not on that line): delete the whole lines, including a same-line
    comment after it. When it is the last element and has no trailing comma, also delete
    the comma after `prev`, which keeps the trailing-comma style.
  - Sharing its line with `next`: delete `s..next.start`.
  - Sharing its line with `prev`, or the last element, with no comment between: delete
    `prev.end..e`.
  - First after `[` with no comment gap: delete `s..next.start`.
  - Otherwise: the element plus its own comma (and the previous comma when it is the last).
  - A whole-line comment is never deleted. A comment after the element's comma, on its line,
    goes with it.
- **The proof.** The new text is re-analysed. It must be `Literal` with `n − 1` entries,
  have no new syntax errors, and no longer declare the name. If any check fails, the
  outcome is `ManualOnly(Unsafe)` and nothing is edited.
- The plan is C-12's `EditPlan`, with `Placement::Removed { name }`, `tuple` = the removed
  element's text, and the same base stamp. Preview, apply, undo and `apply_to_disk` are
  shared. An `apply` against changed text is refused, as before.
- **Umbrella.** The plan targets the `mix.exs` the user picked. C-15's view lists every
  `mix.exs` that declares the dependency and preselects the row's.

## Consequences
- Tests (`crates/ide-hex/tests/remove.rs`, 10 tests) cover:
  - every `fixtures/packages` shape, plus the new `multiline_tuple/`;
  - synthetic layouts: one line, CRLF, tabs, same-line comments, `[`/`]` on an element's
    line, a list left with only comments, inline `deps:`, `hex:` aliases;
  - a proptest: removing any element keeps every other element byte for byte and in
    order, and add-then-remove gives back the original.
- Every test checks that preview equals applied text, that ide-doc's undo reverts in one
  step, that `apply_to_disk` works, and that nothing outside the list changed.
- A gated test (`removals_keep_formatted_files_formatted`) checks that removing any entry
  from a `mix format`ted fixture leaves it formatted (16 removals).
- Layouts outside the rules fail closed: the user sees "Remove it by hand" with the
  location, which is the non-literal path.
