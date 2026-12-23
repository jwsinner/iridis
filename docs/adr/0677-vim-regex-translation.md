# 0677 — Vim patterns are translated to the `regex` crate's syntax

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for V-01, under spec §13.0 · **Tickets:** V-01 · **Related:** ADR 0673

## Context
`/`, `?`, `*`, `#` and `:s` take Vim patterns. The workspace already depends on `regex`
(no backtracking, linear time), which has no backreferences or lookaround.

## Decision
`vim/search.rs` translates magic patterns: `\<` `\>` → `\b`, `\( \) \| \+ \= \?
\{n,m}`, the classes `\s \S \d \D \w \W \a \l \u \x`, `\c`/`\C`, `\v` (the rest is
`regex` syntax), and literal `( ) | + { }` escaped. `:s` replacements support `&`, `\0`–`\9`,
`\n`, `\r`, `\t` and `\u \U \l \L \e \E`. A pattern that does not compile is an
`E486`-style error in the status bar.

## Alternatives considered
- **`fancy-regex`** for backreferences: a new dependency for rare patterns, and backtracking
  on a 50k-line file can stall the UI thread.
- **Hand-written Vim regex engine.** Large; not worth it for the alpha.

## Consequences
- `\%V`, `\zs`/`\ze`, backreferences in the pattern and search offsets (`/foo/e`) are not
  supported (listed in docs/alpha/vim-mode.md).
