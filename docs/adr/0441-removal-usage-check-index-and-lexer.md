# 0441 — Removal usage check: the dependency's modules from the index, project files from the index, one lexer pass over them

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-15, under spec §13.0 · **Tickets:** C-15

## Context
Before removing a dependency, C-15 warns when project code still refers to it. The warning
shows the count and the first few locations, and the user can go on anyway. The ticket
names the workspace index (P-06, ADR 0351). That index stores definitions (`SymbolTable`
rows: module, function, file, line). It does not store references. The check runs when the
remove view opens, off the UI thread, and has to be fast on a large project.

## Research
- **Which modules belong to the dependency.** The index has a row for every module
  defined under `deps/<app>/` (dependency files are indexed, ADR 0351). Erlang modules are
  the `src/**/*.erl` file names, which the index does not cover. When the dependency is not
  fetched there is no source, and the best guess is the camelized app name (`:phoenix_html`
  → `PhoenixHtml`; `Phoenix.HTML` is not guessable).
- **Where references appear.** References show up as an alias chain at the start
  (`Jason.encode!`, `alias Jason.Encoder`, `alias Jason.{Encoder, Fragment}`, `@derive
  Jason.Encoder`), as an Erlang call (`:cowboy_req.reply`), and in config
  (`json_library: Jason`). Comments, strings, charlists, sigils, char literals (`?J`) and
  quoted atoms are not references. Interpolations inside strings are code.
- **Which files.** For a project, everything outside `deps/` and `_build/`. For an umbrella
  child, that app's directory plus the root `config/`. For the umbrella root, the root
  minus `apps/*`. The probe's `deps_path` is excluded when it is set.
- **Measured on phoenix-with-deps** (1,110 project files, `remove_cost` example, release,
  load average 21–23):
  - tree-sitter per file, matching `alias` nodes: 85–820 ms;
  - the lexer: ~17 ms p50, with the same counts (phoenix 327, plug 261, mox 102,
    bcrypt_elixir 10, oban 420).

## Alternatives
| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other |
|---|---|---|---|---|
| A. Ask Expert (`textDocument/references` per module) | One request per module (phoenix has 94), seconds; needs Expert built | Async protocol plumbing | Exact | Not available in restricted mode or before Expert is ready |
| B. Add a reference table to the index | Bigger index, cache format bump (hot crate), every cache rebuilt | Large change to `ide-index` for one view | Instant | Out of C-15's crates |
| C. tree-sitter parse every project file | 85–820 ms on phoenix-with-deps | Precise node kinds | Same counts as D | Too slow when the view opens |
| **D. A single-pass lexer over the project files the index lists, matching against the dependency's module set** | ~17 ms p50, 25 ms p95 on 1,110 files (0.5 ms on `fixtures/phoenix`) | ~300 lines in `ide-hex::usage`, unit-tested | Count, files, first 5 sites with line text | Misses `Module.concat`/`apply` with dynamic names, like every static check |

## Decision
Option D, `ide_hex::usage`:
- **`dep_modules(table, dep_dir, app)`.**
  - Elixir modules come from the index rows (`kind.is_module()`) of live files under
    `dep_dir`.
  - Without an index (still building), from `defmodule` lines of the dependency's sources
    (`ide_index::list_sources`).
  - Erlang modules come from `src/**/*.erl` names, up to depth 3.
  - A missing `deps/<app>` gives `ModulesFrom::Guess` (the camelized name) and the view
    says so.
- **`project_files(table, root, Scope::of(model, target))`.** The index's live non-dependency
  files in scope, or a `list_sources` walk without an index.
- **`find_usages(files, modules, keep)`.** One `Lexer` pass per file:
  - skips comments, strings (`"`, `"""`), charlists, sigils with every delimiter, char
    literals and quoted atoms, and scans `#{…}` interpolations as code;
  - reads alias chains (the capitalised segments of `Jason.Encoder.encode/2`) and counts a
    chain that is exactly one of the dependency's modules; `alias A.{B, C}` counts when a
    module starts with `A.`;
  - matches `:erl_mod.` calls against the Erlang names.
  - The result is `UsageReport { count, files, sites (first `keep`), scanned, elapsed }`.
- The workspace runs it in the same background task as the plan (`workspace_remove.rs`)
  and logs `hex.remove: <app>: plan …, lock …, usage … ms`.
- The view shows the count, the files, up to 5 sites (clickable, opening the file at the
  line) and "and N more".
  - The primary button becomes **Remove Anyway** when the count is above zero.
  - When another dependency still needs this one (ADR 0442), the text says the code
    "would rely on X arriving through Y" rather than "stops compiling".

## Consequences
- References built at runtime (`Module.concat`, `apply/3` with a computed module) are not
  found. Neither would A or B find them. The warning is advice, and the user can always
  continue.
- A project module that happens to share a dependency's module name would be counted.
  That is unlikely (Mix warns about redefining modules), and it errs towards warning.
- If B ever lands (references in the index), `find_usages` is the one function to replace.
