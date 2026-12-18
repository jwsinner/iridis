# 0132 — Provisional application model: static `mix.exs` reading with the ide-index grammar

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-01/C-02, under spec §13.0 (lead agent reviews) · **Tickets:** C-02 (feeds C-03)

## Context
MX-01: untrusted projects get the Mix root and the conventional umbrella `apps/` layout
from files alone, labeled provisional; the Application view (NV-01, C-03) and the
structural index need apps and their source paths before (or without) the probe, within
`ttw.s2`. Nothing may execute (G9), so `mix.exs` can only be read, never evaluated.

## Research
- `mix.exs` in the wild: `app:`/`version:` literals or module attributes (`@version`);
  `elixirc_paths: elixirc_paths(Mix.env())` with one clause per env; `deps: deps()` with a
  literal list, sometimes built by code; umbrellas declare `apps_path: "apps"` and rarely
  `apps: [...]`. The fixtures cover each (fixtures/library, fixtures/umbrella).
- `ide-index` already ships the tree-sitter Elixir grammar and `ParsedFile` (and its
  extractor identifies `deps/0` literal lists for C-12). Node kinds used: `call`
  (`target`), `arguments`, `do_block`, `list`, `keywords`, `pair` (`key`/`value`), `atom`,
  `string`/`quoted_content`, `boolean`, `tuple`, `unary_operator` (`@`).
- Measured: `files::detect` on the umbrella fixture (3 `mix.exs`) ≈ 0.3 ms in a debug
  build, dominated by the tree-sitter parses.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **tree-sitter (ide-index grammar), literal values only, follow `@attr` and local helper calls whose every clause returns a literal list; flag anything approximated** | ≈ 0.1 ms per file | Same grammar as the editor; no regexes; each rule is a small function with a test | Apps and source paths show at once; guesses are labeled | Exotic `mix.exs` shapes fall back to defaults (flagged) |
| Regexes | Similar | Brittle with comments, strings, nesting | Wrong answers unflagged | — |
| The cold scanner (A-10b) | Faster | It extracts symbols, not keyword values; would need a new pass | — | Two parsers to keep in sync for this |
| Directory layout only (`apps/*`, `lib/`) | Fastest | Trivial | App names and custom paths wrong | — |

## Decision
`ide_mix::project::files::detect(root)`, rules:

- **Mix root:** the opened folder if it contains `mix.exs`. Otherwise fallback file mode
  (`FileModeReason::NoMixProject`) listing direct subfolders with a `mix.exs` as
  candidates (the GUI can offer "Open `backend/` as the project"). No upward search: the
  opened folder is the user's choice and the trust root.
- **Umbrella:** `apps_path:` string literal; or `apps_path:` computed (then `"apps"` if
  it exists); or no `app:` key and `apps/` contains a `<child>/mix.exs`. Children are the
  subfolders of the apps path with a `mix.exs`, filtered by a literal `apps:` list,
  sorted by name.
- **Per app:** `app:` atom (directly or via `@attr`; else the folder name with
  `name_declared = false`); `version:`; `elixirc_paths:`/`erlc_paths:`/`test_paths:` as a
  literal list, `@attr`, or the union of a local helper's clauses (`paths_exact = false`),
  else Mix's default (`lib`, `src`, `test`; inexact if the key was computed); `deps:`
  inline or through a helper, tuples whose first element is an atom literal, with
  requirement and options (`only`, `runtime`, `optional`, `in_umbrella`, `override`,
  `path`, `git`, `github` typed; the rest as source text); any unreadable element makes
  `deps_exact = false`.
- Files over 1 MiB are not parsed (defaults, flagged). `detect` never fails and never
  spawns.

## Reasoning
Performance: one parse per `mix.exs`, no process. Developer experience: reuses the
editor's grammar, rules are explicit and unit-tested on fixtures and synthetic files.
UI polish: the provisional view is right for the fixtures and conventional projects and
labels its guesses, so the probed view rarely changes what the user sees.

## Consequences
The model type (`ProjectModel`) is shared with the probe, so the GUI swaps one for the
other. C-12's dependency edit planner keeps using `ide-index`'s `DepsDecl` spans; this
module only reads values.

## How to overrule
Rules live in `crates/ide-mix/src/project/files.rs` with one test per rule
(`project::files::tests`); change the rule and its test.
