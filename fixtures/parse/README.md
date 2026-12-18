# Parse fixtures (spec §11.1 item 2)

Small files exercising the structural index's error tolerance and lexical edge cases. Each
file's expected extraction is in `crates/ide-index/tests/golden/`.

| File | Exercises |
|---|---|
| `incomplete_mid_edit.ex` | Code mid-edit: unclosed `do`, half-typed heads, unclosed brackets |
| `heredocs.ex` | `"""` and `'''` heredocs, `~S` heredocs, escaped delimiters, docs before defs |
| `sigils.ex` | Every sigil delimiter, modifiers, multi-letter sigils, date/time sigils |
| `interpolation.ex` | Nested interpolation, braces inside interpolated strings, charlists |
| `heex_component.ex` | `~H` inside `.ex` (function components), partial HEEx tags |
| `keyword_forms.ex` | `do:` keyword forms, operators defined as functions, unquote heads, unicode |
| `compile_error.ex` | Parses cleanly but would not compile (undefined function, bad arity) |
| `mix_not_literal.exs` | A `deps` function that is not a single list literal |

Large-file fixtures (`parse-3k`, `large-file-10k`, `large-file` with 50k lines and
`large-file-200k`) are generated, not committed: `fixtures/support/elixir_gen.rs`, pinned by
SHA-256 in `fixtures/manifest.toml` (ADR 0182). `cargo xtask fixtures path large-file`
writes one to the cache. The older `crates/ide-index/src/testgen.rs` still feeds the
existing instruction-count benches.
