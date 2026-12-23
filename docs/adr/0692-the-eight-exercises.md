# 0692 — Eight exercises, each linked to its guide page and its API page

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for N-01, under spec §13.0 · **Tickets:** N-01 · **Related:** ADR 0691

## Context
The ticket names pattern matching, pipes, structs, GenServer and a Phoenix route. Each
exercise links to HexDocs and the guide.

## Decision
The exercises, in order:
1. Pattern matching
2. Multi-clause functions and guards
3. Pipes
4. Maps and keyword lists
5. Structs
6. `with`
7. A GenServer
8. A Phoenix route (only with Phoenix)

Each has a guide link and a reference link (`Exercise.guide`, `Exercise.reference`).
The guide anchors were checked against the Elixir 1.20.5 docs sources
(`pattern-matching`, `case-cond-and-if`, `enumerable-and-streams#the-pipe-operator`,
`keywords-and-maps`, `structs`, `docs-tests-and-with#using-with`, `genservers`). The
Phoenix exercise links to `routing.html` and `controllers.html` in Phoenix's guides.
The links point at the live HexDocs pages, so the text stays Apache-2.0 upstream and
is not copied.

## Alternatives considered
- **Fewer, larger exercises.** Rejected: "3 of 8 solved" gives small wins, and each
  exercise teaches one idea.
- **Links to a pinned version** (`/elixir/1.20.5/`). Rejected: unversioned HexDocs URLs
  follow the latest release, which the anchors match.
