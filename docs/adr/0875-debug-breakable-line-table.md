# 0875 — The breakable-line table is an agent request of the Erlang API, not a wire method

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for DBG-06, under spec §13.0 · **Tickets:** DBG-06 · **Related:** ADRs 0523, 0550, 0870

## Context
DBG-06's acceptance compares the variables module's breakable lines with a snapshot. The
table is also what a later gutter preview ("lines you can break on") or C-20 would read.
The ticket allocated method IDs `0x0420`–`0x042F` and event IDs `0x0520`–`0x052F`; those
ranges are taken: `0x0420`–`0x0422` are DBG-07's events (RAISED, CRASHED,
HISTORY_STOPPED), and `0x05xx` are the macro methods. DEBUG methods are
`0x0301`–`0x03FF`.

## Decision
- **`{lines, Module}`** is a request of the agent's Erlang API
  (`iridis_dbg:call(Agent, {lines, M}, Timeout)`), not a wire method. It instruments the
  module the way a step does when it is not already (the copy lingers, then the disk code
  is back), reads `erl_debugger:breakpoints/1`, drops the raise points (DBG-07), and
  answers `{ok, #{module, exact, lines => [#{line, functions, kind, label, generated}]}}`,
  sorted by line; `kind` says what made a line breakable (`line`: the compiler's; `stage`,
  `clause`, `body`, `condition`, `element`, `branch`: the line pass), `label` a stage's
  function, `generated` the macro when only its code holds the line (ADR 0876).
- **No ID is used**: no new method, event or capability bit. If a host needs it, a later
  ticket takes a free DEBUG method (`0x0310`–`0x031F` are free today) and lists it under
  the `pipeline_stages` feature.
- The session lab's `lines <Module>` command calls it for `lines_elixir.rs`.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Erlang API only (chosen)** | — | Tests and helper code read it; the host does not need it yet | — | — |
| B. A wire method at `0x0420` as allocated | — | — | — | Collides with RAISED; hosts would mis-dispatch |
| C. A wire method at a free DEBUG ID | — | Unused by the UI in DBG-06 | — | An unused protocol surface to keep |

## Consequences
- The snapshot test runs inside the VM's lab, through the agent the session started.
- The lead may want a wire method when the gutter shows breakable lines; this ADR names
  the range.

## How to overrule
Add a DEBUG method calling the same request; `iridis_dbg_table:lines/2` is the answer.
