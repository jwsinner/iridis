# 0295 — Runtime to source: a SOURCE request and host-side links with stated differences

**Status:** accepted (implementing agent; lead reviews)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for Phase E core, under spec §13.0 · **Tickets:** E-04

## Context
§8.8.3: navigation uses the module's compiled source path; when the compiled module is
older than the editor's buffer or disk state, the link is labelled "compiled source" and
the difference is stated. RT-02 rows show current functions and initial calls as MFAs; the
inspector shows module names. The host knows the project's files and the editor's buffers;
only the VM knows what it has loaded.

## Research
- In the VM: `M:module_info(compile)` → `source` (absolute path at compile time);
  `code:which/1` → object path, `preloaded`, `cover_compiled` or `non_existing`;
  `code:module_status/1` → `loaded`, `modified` (the beam on disk differs from the loaded
  code: the VM runs older code than the last compile), `removed`, `not_loaded`;
  `code:get_doc/1` (EEP 48) → per-function annotations with lines (Elixir writes an entry
  for every public function, including `@impl` callbacks; private functions have none);
  the module's own anno is its `@moduledoc` line when it has one (checked: `OtpLab.Big`
  reports line 2, its `defmodule` is line 1). Debug info chunks have more, but reading them
  costs far more and is not needed.
- `code:module_status/1` compares MD5s, so recompiling identical code is not "modified"
  (correct: the code is the same).
- Precompiled toolchains: Elixir's and OTP's compile-time source paths point at the build
  machine; the installed tree has the same relative layout under the toolchain root
  (`lib/elixir/lib/enum.ex`, `lib/stdlib-<vsn>/src/lists.erl` exist locally), so the host
  can remap by walking up from the object file.
- Names must be matched as text (`erlang:loaded()` walk), never converted to atoms.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. One SOURCE request (≤ 64 modules/functions) per navigation; host `source::link` compares disk, buffers and VM status** | One request, one `stat` per file; docs chunk read once per module per request | Plain `SourceLink` with typed differences | "compiled source" label with exact reasons | Function lines only for documented (public) functions |
| B. Resolve on the host from `_build` and the index only | No VM call | No VM truth: cannot know the VM runs older code | Misses the main staleness case | Wrong for code loaded at runtime |
| C. Read debug info for exact lines of every function | Large chunk read and decode per module | — | Private function lines | Cost and memory in the user's VM |

## Decision
Option A, under capability bit 4: `SOURCE` (0x0107) returns per module `{Module, Status,
Object, Source, ObjectMtime, Line}` and per function `{Module, Function, Arity, Line}`
(docs chunk). Host (`crates/ide-runtime/src/helper/source.rs`):

- `link(&ModuleSource, line, project_root, &dyn BufferState) -> Option<SourceLink>`:
  `Origin` (`Project`, `Dependency(name)` for `deps/<name>/`, `Toolchain`, `Unknown`),
  remapping toolchain sources to the installed copy (`remapped`), and `Difference`s:
  `VmRunsOlderCode` (module_status `modified`), `ObjectRemoved`, `SourceChangedAfterCompile
  { by }` (source mtime after the beam's), `UnsavedEdits` (the editor's buffer is dirty),
  `SourceMissing`; `describe()` gives the label text. `None` for modules not loaded or
  without compile info.
- `refine_module_line(text, line)` moves an Elixir `@moduledoc` line up to its `defmodule`
  (≤ 8 lines), for the editor, which has the text anyway.

## Reasoning
1. **Performance.** One request per navigation (not per row rendered); the helper reads one
   docs chunk per module (~0.1–2 ms) only for functions asked about; the host stats one or
   two files.
2. **Developer experience.** The GUI passes its dirty-buffer state through one trait and
   renders `describe()`; toolchain files open at real paths.
3. **UI polish.** The label states the actual difference, as §8.8.3 asks, instead of a
   generic "may be out of date".

## Consequences
- Private functions and macros-generated functions without docs entries have no line; the
  link falls back to the module line.
- Acceptance: `phase_e::e04_source_links_and_staleness` (project link, `def` line,
  toolchain remap of `Enum`, not loaded, source touched, unsaved edits, recompiled while
  running → VM runs older code).
