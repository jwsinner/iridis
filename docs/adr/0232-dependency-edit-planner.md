# 0232 — Dependency edit planner: its own tree-sitter walk in ide-hex, style-matching insertion rules, copy-only for anything not a single literal list

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-11/C-12, under spec §13.0 (lead agent reviews) · **Tickets:** C-12 (used by C-13)

## Context
PK-02 and W12 steps 4–6: insert the dependency tuple into the `deps` list literal matching
the surrounding indentation and trailing-comma style without reformatting the file; route an
already-declared package to its declaration; for `deps` built by conditionals,
concatenation, helper calls or module attributes, show the tuple to copy and highlight
candidate locations without editing. C-12 acceptance: the §11.1 package fixtures
(`fixtures/packages`, ADR 0183) and "preview text is byte-identical to the applied edit".
Everything must work untrusted (text only).

## Research
- `ide-index` already extracts `DepsDecl` (`deps/0` returning one list literal) on its
  extraction path, which runs on every keystroke (ADRs 0200/0201). It does not cover
  `deps: [...]` inline in `project/0` (`one_line` fixture), does not follow
  `deps: base_deps() ++ dev_deps()`, keeps no comma/comment nodes and no option values.
  Extending it would add work to the reparse path, which the brief forbids touching.
- `ide-mix::project::files` (ADR 0132) reads `deps` values for the model, but not spans.
- Node kinds needed (tree-sitter-elixir 0.3.5 with ADR 0200's patch, via
  `ide_index::elixir_language()`): `call`/`target`/`arguments`/`do_block`/`else_block`/
  `stab_clause`, `list`, `keywords`/`pair`/`keyword`, `tuple`, `atom`, `string`,
  `binary_operator` (`++`), `unary_operator` (`@`), `comment`, anonymous `,`.
- The formatter keeps a newline after `[` (since Elixir 1.6), so a multi-line list stays
  multi-line; its default line length is 98.
- Sourceror (Apache-2.0) does AST-based edits but needs Elixir running (trusted only), and
  rewrites through the formatter (reformats).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A read-only walk in ide-hex over a fresh tree-sitter parse of `mix.exs` with `ide_index::elixir_language()`** | 0.06 ms p95 per plan (one parse of a < 1 KB file, release build), only on "Add dependency" | All layout logic in one crate with its tests; ide-index untouched | Exact insertion, candidates with labels | Two readers of `mix.exs` (ide-mix's model, this) |
| B. Extend ide-index's `DepsDecl` extraction | Cost on every keystroke in `mix.exs` | Couples a rare action to the hot path | Same | Forbidden by the brief |
| C. Elixir-side (Sourceror / `Code.string_to_quoted_with_comments`) | +VM boot ~0.3 s | Needs trust (not available untrusted) | Reformats the list | — |
| D. Regexes | Fast | Brittle with comments, strings, nesting | Wrong edits | Could corrupt `mix.exs` |

## Decision
Option A, rules:

- **Source of `deps`.** The module that `use`s `Mix.Project` (or defines `project/0`);
  `project/0`'s literal keyword list; its `deps:` value. A list there → literal (inline). A
  call to a local zero-arity function with exactly one clause whose body is one list →
  literal (`ListHome::Function`). Anything else → `NotLiteral` with a reason
  (`Concatenation`, `Conditional`, `Attribute`, `Call`, `ProjectNotLiteral`, `Other`,
  `SyntaxError`) and **candidates**: the functions, attributes, branches and lists the
  expression reaches (followed through `++`, local zero-arity calls, `@attr`, `if`/
  `unless`/`case`/`cond`/`with` branches, the arguments of remote calls), depth ≤ 8, each
  with a span and a label (`list in \`base_deps/0\``, `` `else` branch ``,
  ``built by `Enum.map` ``). No `deps:` key → `NoDepsKey` (copy only, `project/0`
  highlighted). A list containing a syntax error → copy only.
- **Declared.** Any element `{:name, …}` whose name or `hex:` option is the package or its
  app, in the literal list or in any candidate list; `dep(:name)` helper calls count with
  `certain = false`. Comments never count. → `PlanOutcome::Declared { entries }`.
- **Insertion** (the tuple from `dep_tuple`: `{:app, "req"[, hex: :pkg][, only: :env |
  [:a, :b]][, runtime: false]}`, padded `{ … }` when existing tuples are):
  - *Sorted position* when the list has ≥ 2 elements with names in non-decreasing order;
    otherwise appended.
  - *Multi-line* (every element starts its own line): a new line with the element's
    indentation. Before element *i*: above it and the whole-line comments directly attached
    to it, with a comma. Appended: `,` after the last element and the new line after the end
    of that line (a same-line comment stays with its element); with a trailing comma, the
    new line goes after it and gets one too; `]` on the last element's line stays after the
    new element.
  - *One line*: the separator between the last two elements (default `, `), keeping a
    trailing comma. If the list is alone on its line and the line would exceed 98 columns,
    it is laid out one element per line, as `mix format` would (only whitespace inside the
    brackets changes).
  - *Empty*: `[]` alone on its line becomes `[` / indented tuple / `]`; inline `[]` gets the
    tuple; a comments-only list (`mix new`'s template) gets the tuple after the last comment.
  - Line endings follow the file (CRLF if present); tabs if the indentation uses tabs.
- **Safety.** `AddRequest::validate` runs before anything: package and app
  `^[a-z][a-z0-9_]*$`, requirement must parse as a Mix requirement (ADR 0233), `only:`
  entries atoms without duplicates. Nothing from hex.pm metadata reaches `mix.exs` except
  these validated parts.
- **Applying.** `EditPlan { tuple, edits (ascending byte ranges + text), placement,
  base_len, base_hash (ide-doc's xxh3), new_text, preview }`. The GUI applies `edits` in
  reverse through the editor as one undo group after `check(buffer)`; a closed file goes
  through `apply_to_disk` (re-read, BOM-aware check, temp file + rename, in place if the
  rename is refused), as ADR 0162 does for replace. `Preview.after` is a slice of
  `new_text`, so preview = result by construction.
- **Targets.** `targets(model)` from the application model: the project; or the umbrella
  root (tooling) then children. `default_target`: the app containing the current file, the
  only child, the root for `runtime: false`, else none (the user picks). The command shown
  is `mix deps.get` in the Mix root.

## Reasoning
1. Performance: nothing is added to the keystroke path; a plan is one small parse. 2.
   Developer experience: the rules are explicit, each fixture shape has a test, a property
   test covers random lists, a gated test proves insertions into `mix format`ted fixtures
   stay formatted, and edits are plain byte ranges in ide-doc coordinates. 3. UI polish: the
   diff is the one line a careful human would write; non-literal projects get an
   explanation, the exact tuple and highlighted places instead of a silent rewrite.

## Consequences
- The long-line layout changes whitespace of the existing elements of that one list
  (documented in the preview, which shows all changed lines).
- Mixed layouts (some elements sharing lines) are appended, never sorted.
- `ProjectDeps` (lock + every target's analysis) gives installed status across an umbrella.

## How to overrule
Rules are in `crates/ide-hex/src/planner/plan.rs::insertion` and
`planner/analyze.rs`; each has a test in `crates/ide-hex/tests/planner.rs`.
