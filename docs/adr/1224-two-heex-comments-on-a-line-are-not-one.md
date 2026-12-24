# 1224 — Two HEEx comments on a line are not one; toggling a mixed selection twice uncomments it all

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch U, under spec §13.0 · **Tickets:** hardening U (review finding 4) · **Related:** ADR 1198

## Context
Toggle Comment in HEEx took a line that starts with `<%!--` and ends with `--%>` as one
comment. `<%!-- a --%> <p>x</p> <%!-- b --%>` is two comments around markup: unwrapping it
gave `a --%> <p>x</p> <%!-- b`, broken markup. On main the test got
`("a --%> <p>x</p> <%!-- b", 0)` for `(line, 1)` (one line left alone).

The review also asked what a second toggle should do to a selection that mixes the user's
own comments with plain lines. The first toggle comments the plain lines (ADR 1198 leaves
lines holding `--%>` alone); the second then sees every line commented and uncomments them
all, the user's own comment included.

## Alternatives (the mixed toggle)

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Keep: all commented means uncomment all** | none | the rule VS Code and IntelliJ use for line comments: predictable from the text alone | — | the user's own comment is unwrapped; Undo brings it back |
| B. Remember which lines the toggle commented | state per buffer, lost on reload or undo | toggling twice is a no-op until the state is lost, then it isn't | — | invisible state |
| C. Never uncomment a line that was a comment before the first toggle | needs B's state | — | — | — |

## Decision
- A line counts as one comment only when its first `--%>` is its last
  (`ide-index/src/editing.rs` `heex_commented`); otherwise it holds a `--%>` that isn't
  its end and is left alone, as ADR 1198 does for a comment inside a line.
- **A** for the mixed toggle.

## Consequences
- **Test:** `ide-index` `editing::tests::two_comments_around_markup_are_not_one_comment`.
- Known limitation: a second toggle of a mixed selection unwraps the user's own comments.
