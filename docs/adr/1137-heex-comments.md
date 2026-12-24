# 1137 — Toggle Comment and `gc` use `<%!-- --%>` in `.heex` files and inside `~H` sigils

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch K2, under spec §13.0 · **Tickets:** hardening K2; ZED-06 (im2) · **Related:** ADRs 0670, 0672

## Context
Iridis knew one comment syntax, `#`:
- Toggle Comment refused `.heex` files ("works in Elixir files");
- inside a `~H` sigil it put `# ` in front of markup, which then shows on the page;
- Vim's `gc` did the same in any buffer.

HEEx's comment is `<%!-- … --%>`, which `mix format` and Phoenix keep and which may hold
EEx (`<%= … %>`) and markup.

## Decision
1. **`ide_index::comment_style_at(src, at, template)`** gives the style for lines starting
   at byte `at`: HEEx for a `.heex` template, or when `at` lies inside a `~H` sigil's content
   (`heex::regions`, the byte scan the HEEx checks already use); `#` otherwise. The style
   is decided once per toggle, from the first non-blank of the first selected line. A
   selection that starts in Elixir code gets `#`.
2. **`ide_index::toggle_comments(lines, style, out)`.** HEEx style wraps each non-blank line
   after its indentation as `<%!-- line --%>`. It unwraps when every non-blank line already
   is one (with or without the inner spaces). Blank lines and `\r\n` are kept, as for `#`.
3. Toggle Comment accepts Elixir and HEEx tabs; Vim's `gc` uses the same style through a
   new `Ctx::heex` (a `.heex` tab) and the sigil check in Elixir buffers. Other buffers keep `#`.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Per-line `<%!-- --%>`, style from the first line** | One byte scan for `~H` per toggle | Reversible line by line, like `#` | Matches what Phoenix developers write | A mixed selection (Elixir and markup) gets one style |
| B. One block comment around the whole selection | — | Not a line toggle; uncommenting part of it is awkward | — | A nested `--%>` inside the block ends it early |
| C. Per-line style (each line by its own context) | Same scan | Mixed selections round-trip less predictably | — | — |
| D. Leave it (main) | — | `# ` in rendered pages | — | — |

## Tests
- `crates/ide-index/src/editing.rs::heex_comment_toggle_wraps_and_unwraps` and
  `comment_style_follows_the_sigil`.
- `crates/ide-ui/src/vim/tests/k2.rs::heex_lines_comment_with_heex_comments`: `gcc` in `.heex`,
  twice, `gcj` with indentation, `gcc` inside `~H` and on the Elixir around it.
- On main, `toggle_line_comments("<div>x</div>")` gave `# <div>x</div>` (the only style there
  was), and the Toggle Comment action refused `.heex`.
