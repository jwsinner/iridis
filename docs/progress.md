# Progress log

Running log of ticket work, decisions and deviations, newest first.

## 2026-12-18

- **A-10** structural index (`ide-index`): tree-sitter 0.27 + tree-sitter-elixir 0.3.5 +
  tree-sitter-heex 0.8.1 (ADR 0008). `ParsedFile` with incremental edits, syntactic extraction
  (modules, functions with clauses and arity ranges, typespec names, ExUnit blocks, `~H`
  regions, `deps` literal), visible-range highlighter with a HEEx layer (ADR 0009), interned
  `SymbolTable` and parallel cold index (ADR 0010), interim percentile harness (ADR 0011).
  `index.reparse` p95 0.74 ms (budget 2 ms); cold index ≈ 240× warm floor, so A-10b is
  unblocked. Fixtures `fixtures/library` (sample_bank OTP app, also the demo sample) and
  `fixtures/parse`. Details: `docs/perf/a-10-index.md`.

- **A-01** repository skeleton: Cargo workspace with the §4 crates, pinned toolchain,
  `justfile`, `deny.toml`, hot-crate clippy rules (ADR 0006), CODEOWNERS, capability matrix
  skeleton rendered by `cargo xtask matrix`, CI (ADR 0005). spec and tickets moved to `docs/spec/`.
