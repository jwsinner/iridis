# 0909 — Not landed in C-23, and what FW-01 can build on

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-23, under spec §13.0 · **Tickets:** C-23, FW-01 · **Related:** ADRs 0890–0908

## Not landed
- **The O-01 request-entry link from a route row** ("nice if cheap"). It was left out to
  keep the shared output code untouched while O-02 and DBG-06 run. A request entry's
  path can be matched to a route with the same segment matcher `~p` uses
  (`verified::match_score`).
- **HEEx checks for files that are not open.** The checks run on open tabs (ADR 0897). A
  project-wide pass over unopened templates would land in Problems like Credo's
  project runs.
- **Per-router and per-repo Mix commands.** The first router and the first repo's project
  are used for `mix phx.routes` and the Ecto tasks (ADR 0906). The static views list all
  of them.
- **`ecto.rollback --to` / `--all`, `ecto.migrate --step`.** One step back and all
  pending forward only.
- **Live routes from unsaved edits.** The facts are read from disk after save (ADR 0904).
- **Hover for attr docs** in HEEx. Completion shows them; Expert's hover is untouched.
- **Components from dependencies other than LiveView** (for example a UI kit in `deps/`)
  are not resolved or checked.
- **A perf scenario in `perf/*.toml`** for the framework build: proposed in ADR 0907.

## For FW-01
- `Adapters` (activation by `mix.lock` package) and the `syntax.rs` readers are the reusable
  parts. Each rule set is a module over `FileFacts`, with one query surface.
- The facts pass is separate from the index and incremental (ADR 0890). A new adapter adds
  markers and a rule module.
