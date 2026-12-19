# 0540 — Refactoring engine: our own, on tree-sitter-elixir and the workspace index (`ide-refactor`), not Expert's

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for C-19, under spec §13.0 · **Tickets:** C-19

## Context
C-19 asks for IntelliJ-level refactoring. Each one shows a multi-file preview, applies as
one undo (file moves included) and never silently edits what it cannot prove. The
refactorings are: rename a module, a function or a variable; pipe ↔ nested call; extract
function; inline variable; extract module attribute; introduce alias. Three engines were
possible: the language server C-04 runs (Expert), our own, or a hybrid.

What Expert 0.2.6 offers (the pinned version, ADR 0050), as checked:
- Its `initialize` result (recorded in `crates/ide-lsp/src/caps.rs`, test
  `expert_capabilities`) has **no `renameProvider`**. The capability row reads "Expert 0.2.6
  does not offer rename."
- It advertises `codeActionProvider` with kinds `quickfix` and `refactor` and no resolve
  step. Its handlers in the release (`XPExpert.Provider.Handlers.CodeAction`,
  `CodeAction.Handlers.*`) are AddAlias, OrganizeAliases, RemoveUnusedAlias,
  ReplaceRemoteFunction and ReplaceWithUnderscore. Each handler edits one file and none is
  a rename or a restructuring from the list above.
- Expert runs only in trusted folders (ADR 0190). It needs the project compiled into its
  own build (minutes on phoenix-with-deps the first time), and while it compiles it
  answers nothing.

## Alternatives
| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| A. Expert's rename and code actions | No rename to call. Code actions answer after Expert has compiled the project, and each LSP round trip is ~ms plus a full sync of unsaved buffers | Covers none of C-19's list. Restricted mode and a cold Expert get nothing | `WorkspaceEdit` has no "may also be affected" and no file move with undo |
| B. Hybrid: our planner, Expert for resolution (references) | `textDocument/references` per symbol after compile, so the request-to-preview time is Expert's | Still trust and compile gated. References miss what a `use` injects as badly as text does | Two sources to reconcile in one preview |
| **C. Our own engine (`ide-refactor`): tree-sitter-elixir parses, lexical resolution like the compiler's (ADR 0541), the workspace index for names in deps, plans into C-17's change set** | Hexpm (1,488 source files): module rename 99.5 ms request-to-preview, function rename 79.7 ms, variable 5.0 ms, pipe 3.9 ms (median of 7, load ~8 on 16 cores; docs/perf/c-19-refactor.md). No compile, no VM | Works in restricted mode, at once after opening, offline, on unsaved text. Every rule is a unit test, and gated tests rename on real Mix projects and compile with `--warnings-as-errors` | We control the preview: notes for what is not proven, conflicts, file moves as rows, one undo |

Scores (1 = best of the three): performance C 1, B 3, A n/a (no rename). Developer
experience C 1, B 2, A 3. Polish C 1, B 2, A 3.

## Decision
C. The new crate `crates/ide-refactor` is UI-independent and **not hot**: it does not run
per keystroke and no UI thread path calls it (ADR 0547). It depends on `ide-index` (the
symbol table only), `tree-sitter` with tree-sitter-elixir (already in the tree), `ide-mix`
(C-17's `ChangeSet`) and `memchr`. Dev-only dependencies are `proptest` (already used in
the workspace) and `ide-git` (diffs in the timing test). It adds no new third-party
dependency.

What the compiler knows but a parse cannot (macro-generated functions, `apply/3`,
dynamically built module names, a local call inside a `quote`) is reported under "may also
be affected" and never edited. What is refused is shown as a conflict.

## Consequences
- Iridis does not depend on Expert's roadmap for refactoring. When Expert gains rename, it
  can be offered as a cross-check, not as the engine.
- The engine resolves names lexically, as the compiler does (ADR 0541), so it must model
  `alias`, `import`, `use` and nesting itself. The gated real-Mix tests (compile
  `--warnings-as-errors` and `mix test` after each rename) are the evidence that it does.
