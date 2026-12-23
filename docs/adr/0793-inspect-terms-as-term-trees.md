# 0793 — `inspect` output is parsed into the helper's term tree and shown in the existing TermView

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for O-01, under spec §13.0 · **Tickets:** O-01 · **Related:** ADR 0294 / 0577 (TermView), DBG-07

## Context
Crash reports print the state and last message as one long `inspect` line; Phoenix prints
`Parameters:`. The ticket asks for one folded line that expands into TermView with search
inside, and changeset errors summarised as `field: message`.

## Decision
- `term::parse` reads Elixir's inspect syntax (maps, structs, keyword lists, tuples, lists,
  strings, atoms, numbers, `#Name<…>` structs; PIDs, refs, ports, functions, sigils and
  bitstrings stay opaque text) into `Value`, then encodes it as ETF and decodes it into the
  helper's `TermTree`, so the RUNTIME inspector's `TermView` draws it unchanged (lazy
  rows, expand all). `inspect`'s own cuts (`...`) become the tree's cut markers.
- Folded, the field is one row (`State: %Shop.Cart.State{…}`, 160 characters). Open, its
  tree rows are rows of the view (uniform height). Search inside: with a query, opening a
  term expands it fully and matching rows are highlighted; Expand All on the field.
- An instrumented run's crash record carries the state and last message as bounded terms
  from the helper itself (ADR 0799); those are preferred over the text.
- `term::changeset_errors` turns `errors: [field: {"msg", [count: 3]}]` into
  `field: msg` lines with `%{count}` filled.

## Alternatives considered
- **A text tree (indentation of a pretty-printed string).** Rejected: a second tree UI and
  no reuse of masking, cuts and rows.
- **Evaluate the text in the VM.** Rejected: plain runs and pasted text have no VM, and
  G9 forbids running anything for untrusted projects.

## Why
Reuses the inspector users already know; the parse is linear and bounded (depth 64).
