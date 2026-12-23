# 0855 — Compiler hints as fixes, and a fixed table of Hex packages

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for O-02, under spec §13.0 · **Tickets:** O-02 · **Related:** ADRs 0694, 0850, 0854

## Context
The ticket lists: did you mean; unused variable → `_`; unused alias or import → remove;
deprecated → the stated replacement; an undefined module the index has → add an
`alias`; missing `end` / mismatched delimiters; a missing dependency → Add Dependency or
`mix deps.get`.

## Decision
- The compiler's location is the suspect, **certain**. Fixes taken from the compiler's own
  words are **certain**: one per "did you mean" candidate (same arity first), `_name`,
  removing the `alias`/`import` line (or its name from a multi-alias), the replacement a
  deprecation names.
- **No hint** (an undefined variable or field the compiler did not suggest a name for):
  the nearest name in scope by edit distance, **likely**, with the distance as the reason.
- **Undefined module:** the workspace index's project modules whose last segment matches
  give "Add `alias X`" (certain with one match, likely with several) and "Write `X`".
- **Missing dependency:** `hex::package_of` maps a module to a package from a fixed table
  of 71 module prefixes of common packages (longest prefix wins). Not declared in `mix.exs` → "Add
  Dependency `jason`…" opens C-12's package view (previewed, nothing written yet);
  declared but not fetched → Mix: Get Dependencies (certain: `mix.exs` lists it and
  `deps/` lacks it). Add Dependency is **likely**: another package could define the
  module. No network lookup: tests and the app never ask hex.pm for this.
- Text is matched as a whole name on the reported line (`find_name`), and a fix whose text
  occurs twice there is not offered.

## Alternatives considered
- **Search hex.pm for the module.** Rejected: network on the error path; the table covers
  the packages new users hit, and the rest still get the explanation.
