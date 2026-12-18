# 0352 — Syntactic workspace symbols and go to definition from the workspace index: Ctrl+T over project and `deps/`; F12 and Ctrl+click fall back to the syntactic match when Expert does not answer, and say so

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for P-06, under spec §13.0 · **Tickets:** P-06 (C-04 stage 2: "syntactic go-to-module from ST-01 works before Expert is ready, labeled as syntactic")

## Context
C-04 wired F12 and Ctrl+click to Expert through gpui-base's `DefinitionProvider`. That
provider is installed on every Elixir tab inside the project, trusted or not
(`lsp/providers.rs`). Without a ready Expert it returned nothing.

ADR 0245 kept symbols on ide-index and made no Expert symbol requests. Go to Symbol
(Ctrl+T) listed the outline's project modules and functions only: no `deps/`, and nothing
until the tree-sitter outline of every project file was built. That takes 2.2 s on
phoenix-with-deps (ADR 0351).

P-06 builds the workspace index (project and `deps/`) and asks for syntactic symbol search
and go-to-module from it, "merged with Expert where C-04 already does so". The only place
C-04 talks to Expert about locations is go to definition. Workspace symbols never went to
Expert (ADR 0245), so there is nothing to merge there.

## Decision
**Ctrl+T.** Once the index is published, the symbol picker lists its rows:
- modules, protocols, impls, functions, private functions, macros, delegates, types and
  callbacks, the project's rows first, then `deps/`;
- tests and `describe`s are left out (the TESTS view has them);
- each row's label is `SymbolTable::label_into`, e.g. `Phoenix.Controller.json/2`;
- its badge is M, f, p, m, t or c, and its detail the file's root-relative path.

The rows and their `ide_search::Candidates` are built on the index worker, as `Arc`s. The
picker now takes `Arc<[PickerItem]>` instead of `Rc`, so neither files nor symbols are
copied on the UI thread. Before the first build, the picker falls back to the outline's
rows, as before. Its header already reads "symbols · syntactic".

**Go to definition.** The provider asks Expert as before. It answers syntactically when:
- Expert is not running, not trusted or not ready (`lsp_definition` returns no request);
- or Expert answers with no location or an error.

When Expert answers with locations, they win. The syntactic answer is computed from the
open text and the current index. It is a few binary searches on an immutable snapshot (the
`Arc` in the editors' handle), and runs inside the provider's task, after the event.

The syntactic link's URI carries the fragment `#syntactic`. `path_to_uri` percent-encodes
`#`, so a path cannot produce it. The host's `show_document` hook strips the fragment, jumps,
and puts "Go to definition: syntactic match from the workspace index (Expert did not
answer)" in the status bar. The link's origin range covers the whole dotted name, so
Ctrl+hover underlines `Foo.Bar`, not only `Bar`.

**What resolves** (`windex::resolve`). The name under the cursor is cut after the cursor's
segment: on `Bar` of `Foo.Bar.baz` it is `Foo.Bar`.
- Module part: `__MODULE__` (the innermost module of this file above the line); then an
  `alias` of its first segment in this file:
  - `alias A.B.C`;
  - `alias A.B.C, as: D`;
  - `alias A.{B, C.D}`, also over several lines;
  - `alias __MODULE__.X`.

  Then a module nested in one of this file's modules (`defmodule Inner` inside `Outer`
  aliases `Inner`). Then the name as written. The first that exists in the table wins.
- `Module.fun`: the first row of `members(Module, fun)`; else the module itself.
- `fun(` with no module: the function in this file's modules, innermost first. It needs the
  `(`, so variables are not linked.
- Erlang modules (`:ets`), imports and `use`-injected functions are not resolved. Expert
  answers them when it is ready.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| **A. Expert first, syntactic when Expert gives nothing; label on the jump** | One request as before; the fallback is microseconds and only waits for Expert when Expert is asked | One provider; semantic answers win whenever there are any | F12 works from the first second, untrusted too; the user is told when it is the syntactic guess |
| B. Syntactic first when it finds an exact module, Expert otherwise | No round trip for modules | Two sources of truth for the same gesture; generated or macro-defined modules disagree | Answers change once Expert is ready |
| C. Race both, show the first | Fastest answer | The answer depends on timing; hard to test | Jumps differ between runs |
| D. Expert's `workspace/symbol` merged into Ctrl+T | A round trip per query (per keystroke) | Needs a trusted, ready server (ADR 0245 declined it) | Rows appear late and reorder |

A for go to definition, ide-index only for Ctrl+T.

## Consequences
- In an untrusted folder, or while Expert downloads and builds, F12 on `Phoenix.Controller`
  opens `deps/phoenix/lib/phoenix/controller.ex` at its `defmodule` line.
- Aliases are read from the buffer text on each request. On a 10k-line file this copies
  about 300 KB on the UI thread (tens of µs), per request, not per frame.
- The syntactic answer is only as fresh as the last build, which follows saves and disk
  changes (ADR 0351). Unsaved edits are not in it. Expert, once ready, sees them.

## How to overrule
Return `Ok(Vec::new())` instead of `syntactic` in `TabLsp::definitions`, and drop the
`index_symbol_items` branch in `open_picker`.
