# 1198 — HEEx Toggle Comment leaves a line holding `--%>` alone, and says so

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch R, under spec §13.0 · **Tickets:** hardening R (review finding 10) · **Related:** ADR 1137 (HEEx comments)

## Context
ADR 1137 comments HEEx lines with `<%!-- … --%>`. HEEx comments don't nest: the first
`--%>` ends the comment. On main, toggling `<%!-- a --%>` and `b` together wrapped the
commented line again, `<%!-- <%!-- a --%> --%>`, which ends after `a` and leaves ` --%>` as
text in the page. A line such as `<p><%!-- x --%></p>` had the same problem. The unit test
asserted that `<%!--%>` was wrapped, the wrong output.

## Decision
- A line that is a whole HEEx comment counts as commented, as before.
- A line that is not, but holds `--%>`, is left alone, and does not count when deciding
  whether to comment or uncomment.
- When commenting, lines already commented stay as they are.
- `toggle_comments` returns how many lines it left alone. Vim's `gc` and the editor's
  Toggle Comment show "1 line holds --%> and stays as it is: HEEx comments don't nest"
  (or "N lines hold --%> and stay as they are: …").

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Leave such lines alone and say how many** | One substring search per line | No broken templates | A notice says why | — |
| B. Refuse the whole toggle | — | Nothing happens to the other lines | — | — |
| C. Escape the inner `--%>` | — | Changes the user's markup | — | No HEEx escape exists |

## Tests
`ide-index` `editing::tests` HEEx cases: `<%!-- a --%>` and `b` become two comments and
back; `<p><%!-- x --%></p>` and `  <b/>` wrap only `<b/>` (1 left alone) and round-trip;
`<p>a --%> b</p>` stays (1 left alone); `<%!--%>` stays. Main gave
`<%!-- <%!-- a --%> --%>\n<%!-- b --%>`.
