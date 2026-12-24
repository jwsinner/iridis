# 1139 — `\<` and `\>` know Elixir's `?` and `!`; `*` searches from the keyword's start; very magic has `\a \l \u \x`

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch K2, under spec §13.0 · **Tickets:** hardening K2; VIM-20, VIM-17 (im2) · **Related:** ADR 0677

## Context
- **`*` on `valid?` or `save!` found nothing.** In an Elixir buffer `?` and `!` are word
  characters (as for `w` and `iw`), so `*` built `\<valid?\>`. The pattern translates to `regex`'s
  `\b`, which only knows `\w`. After `?` there is no `\b` before a space, so E486 followed.
  `*` on `valid` also matched inside `valid?`.
- **`*` with the cursor before the keyword** (on `@` of `@doc`, `:` of `:ok`, `%` of `%{a: 1}`)
  found the keyword itself. It searched from the cursor, not from the keyword. `:help star`
  takes the keyword under or after the cursor and goes to its next match.
- **`:s/\v(\a)(\d)/…/` did nothing.** In very magic mode `\a` reached `regex` as its bell
  escape.

## Decision
1. **Word edges as checks.** With extra word characters (Elixir's `?!`), `\<` and `\>`
   become empty named groups. A match counts only when each group is on a real edge: a word
   character after a `\<` and none before it, and the reverse for `\>`. Otherwise the search
   goes on from the next character. The engine's searches (`/`, `?`, `n`, `*`, `#`,
   incremental search) and the match highlight use this. `:s` keeps `\b`, because extra
   groups would shift `\1`.
2. **`*` and `#` search from the keyword's start**, in both directions.
3. **Very magic translates `\a \l \u \x`** as magic mode does.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Named groups checked after each match** | Captures instead of a plain find, only for patterns with `\<` or `\>` in Elixir buffers | `*` works on every Elixir name | Highlights match the search | A rejected match retries one character on |
| B. A regex engine with look-around (`fancy-regex`) | Backtracking, slower on large files | Exact | — | A new dependency |
| C. Treat `?` and `!` as non-word in searches | — | `*` on `valid?` matches `valid` | — | Contradicts `w` and `iw` |
| D. Leave it (main) | — | E486 on every `?`/`!` name | — | — |

## Tests
- `crates/ide-ui/src/vim/tests/k2.rs::searches_and_star_on_elixir_names`: 5 of 8 cases failed on
  main. `*` on `valid?` and `save!` did not move; on `@doc`, `:ok` and `%{` it stopped on
  the first keyword.
- `crates/ide-ui/src/vim/tests/k2.rs::substitute_escapes` (VIM-17): 1 of 14 failed on main
  (the very magic case); the other 13 escapes were Covered.
- `crates/ide-ui/src/vim/search.rs::word_edges_with_elixir_names`.
