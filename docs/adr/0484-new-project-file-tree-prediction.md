# 0484 — New Project: predict the generated file tree from the generators' template lists, checked against the real generators

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-16, under spec §13.0 · **Tickets:** C-16

## Context
Spring Initializr's Explore shows the files before download. Here the files come from a
local generator, and running it to preview would be slow (a process, 0.3–0.5 s) and write to
disk.

## Alternatives
| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| A. Run the generator into a temp folder for each change | 300–500 ms per change, disk writes | Exact | Flickers |
| **B. A static prediction per template and option set (from `mix new`'s and phx_new 1.8's template lists), tested against the real generators** | Microseconds | Exact for the tested versions | Instant |
| C. No preview | — | — | Less trust in Create |

## Decision
`tree::expected(spec)` returns the paths for `mix new` (plain, `--sup`, `--umbrella`) and
`mix phx.new` (single and umbrella; with or without Ecto, HTML, LiveView, assets, mailer,
dashboard, gettext). Empty directories end in `/`. The view shows the count and an indented
tree. A gated test (`IRIDIS_ELIXIR_TESTS=1`) runs the real `mix new` variants and five
`mix phx.new` option sets and compares the trees; all match. What Igniter installers add is
not predicted, and the preview says so.

## Consequences
A new phx_new release that changes its templates makes the gated test fail, which is the
signal to update the lists; until then the preview may be off by a file, never the command.
