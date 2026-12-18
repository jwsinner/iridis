# Draft upstream report: tree-sitter-elixir

Not filed. Target: <https://github.com/elixir-lang/tree-sitter-elixir/issues>. Versions:
tree-sitter-elixir 0.3.5 (crates.io; same rules on `main` at 2dbaf8f), tree-sitter 0.27.3.
Iridis works around issue 1 at load time (ADR 0200); issues 2 and 3 are open.

---

## 1. `end` lexed as an identifier keeps a GLR version alive to EOF: no incremental reuse, superlinear parse

### Summary
After a newline in a stab clause body, the `[$.body]` conflict forks a "next clause" stack
version. In that version's parse state the `end` keyword isn't a valid lookahead but
`identifier` is, so context-aware lexing returns `end` as an identifier. The version
therefore never hits a syntax error. It reads `end end def f1(x) do …` as nested calls
without parentheses and survives until EOF. While it lives:

- every node reduced is marked fragile (`has_competitors` in `ts_parser__reduce`), so an
  incremental reparse after the first `case` reuses nothing and re-lexes the rest of the
  file;
- the cold parse does the work of several versions, and at EOF the phantom's deep stack is
  torn down in `ts_parser__accept` (90% of the time for 2,000 functions under `perf`).

### Repro
```elixir
defmodule M do
  def f0(x) do
    case x do
      y -> y
    end
  end
  # … the same function N times …
end
```

| N functions | Lines | Cold parse | Reparse after a one-character edit in the middle |
|---|---|---|---|
| 100 | 603 | 7.4 ms | 5.4 ms |
| 300 | 1,803 | 44 ms | 37 ms |
| 1,000 | 6,003 | 480–530 ms | 420–460 ms |
| 1,000, `x |> y()` instead of `case` | 5,003 | 8 ms | 0.66 ms |

`cond`, `receive`, `with … else`, `fn` with multi-line clauses and `try` behave the same.
Real files: postgrex `protocol.ex` reparse 11 ms, ecto `changeset.ex` 9 ms, elixir_sense
`binding.ex` 10 ms, decimal `decimal.ex` 7 ms.

The parse log (`ts_parser_set_logger`) for two functions shows `version:1` treating the
`case`'s `end` as `identifier_token1` and staying alive until `recover_eof`.

### Suggested fix
Elixir reserves `end` everywhere (`end = 1` and `@end` are syntax errors). After a dot it
may be used, and `_remote_dot` already accepts the keyword token there. Either:

- `word: $ => $.identifier` plus `reserved: { global: $ => ["end"] }` (tree-sitter ≥ 0.25),
  so `identifier` never matches `end`; or
- any change that keeps the "next clause" version from consuming `end`.

How we checked: we patched the lexer at load time (`identifier_token1` with text `end` is
returned as `end`). The N = 1000 cold parse drops from 528 ms to 13 ms and the reparse from
460 ms to 0.65 ms. Every node of every tree is unchanged on 4,525 real files (hexpm and its
156 deps, elixir-ls and its 16 deps) that parse without errors.

---

## 2. Reparse visits every sibling in a block: separator newlines can't be reused

### Summary
In a reparse, the terminator (`_terminator_token1`) after each top-level form, and after
each expression in a `do` block, fails `ts_parser__can_reuse_first_leaf`. It was lexed in
the state after `end`, and it's reused in the state after the reduced call, whose lex mode
differs and involves the external scanner. So the parser breaks the balanced `*_repeat`
nodes down to single items and re-lexes one newline per sibling, from the start of the
block to its end. That's O(siblings) per keystroke, about 1 µs each (log:
`cant_reuse_node symbol:source_repeat1, first_leaf_symbol:_terminator_token1` once per form).

### Repro
1,000 `defmodule Mi do def f(x), do: x end` forms separated by blank lines: a one-character
edit in the middle takes 1,511 parse steps and 500 lexed tokens. For 1,000 functions in one
module, it's the same per function. Generated 200k-line file with 3,600 modules: 5–15 ms per
keystroke.

---

## 3. Valid code that parses with errors

Each of these is accepted by `Code.string_to_quoted/1` (Elixir 1.20.5):

```elixir
x = ~S(\\)                 # MISSING ")": `\\` then `)` taken as an escaped delimiter
x = %{m | a: 1, }          # ERROR at ",": trailing comma in a map update
x = %S{m | a: 1, b: 2,}    # ERROR at ",": same in a struct update
```

Seen in `telemetry_metrics_prometheus_core/lib/core/exporter.ex` (`String.replace(~S(\\),
~S(\\\\))`) and `erl2ex/lib/erl2ex/convert/{context,headers}.ex` (trailing commas).
