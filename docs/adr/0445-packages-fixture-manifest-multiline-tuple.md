# 0445 — `fixtures/manifest.toml`: name the new `multiline_tuple` shape in the `packages` fixture

**Status:** proposed (touches a protected path; the lead applies it)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-15, under spec §13.0 · **Tickets:** C-15

## Context
C-15's acceptance asks for a fixture with a multi-line tuple. None of the existing
`fixtures/packages/*` shapes had one, so C-15 adds `fixtures/packages/multiline_tuple/mix.exs`.
It is `mix format`ted and contains:
- `{:phoenix_live_view, github: …, branch: "main", override: true}` split over two lines;
- a "# Test-only helpers." comment line before
  `{:plug, "~> 1.16", only: [:dev, :test], runtime: false}`;
- jason and telemetry.

It is listed in `fixtures/packages/README.md`. The fixture's `manifest.toml` entry points to
that README for sizes, but its `description` lists the shapes, and `fixtures/manifest.toml`
is protected.

## Alternatives
| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other |
|---|---|---|---|---|
| A. Leave the description as is | – | The manifest under-describes the fixture | – | |
| **B. Add "multi-line tuple" to the description** | – | The manifest matches the README | – | One-line change by the lead |

## Decision
Option B. Replace the `description` line of the `packages` entry in `fixtures/manifest.toml`
with exactly:

```toml
description = "Package edits: deps-list shapes (simple, comments, trailing commas, declared, conditional, concatenated, helper-built, conflicting, umbrella child, multi-line tuple)"
```

## Consequences
- No budget or test reads the description. The fixture is in use whether or not this lands:
  `crates/ide-hex/tests/remove.rs` and the gated formatter test read
  `fixtures/packages/multiline_tuple/mix.exs` directly.
