# 0890 — Framework facts: a separate, incremental pass beside the index, not inside it

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-23, under spec §13.0 · **Tickets:** C-23 · **Related:** ADRs 0710, 0891–0909

## Context
C-23 needs what Phoenix and Ecto define with macros: routes, function components with
their `attr`/`slot` declarations, schemas and migrations. The generic index (cold path,
budgets in `perf/*.toml`) does not see them: `get "/products", ProductController, :index`
is a plain call to it. ADR 0710 says "DSL rules are evaluated during indexing, under the
index budgets". The ticket also says to prefer the index for speed and not to duplicate
Expert, and that static routes, HEEx navigation and the schema browser must work in an
untrusted folder (no Mix, G9).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Run the rules inside the cold index's extraction, per file | adds a node walk to every file on the hot path; index budgets move | facts arrive with the index | — | ADR 0710's wording; harder to keep `ide-index` hot-path rules |
| B. A separate pass in `ide-index::framework`: walk the project (not deps), a byte prefilter picks the few files worth parsing, tree-sitter rules on those, reuse unchanged files by (size, mtime), up to 4 threads past 64 files to read | cold index untouched; a pass costs milliseconds and runs off the UI thread | facts a moment after the index; queries are lookups | — | a second walk of the project tree (directory reads only for most files) |
| C. Ask the project's VM (`Phoenix.Router.__routes__/0`, `__schema__/1`, `__components__/0`) | exact | needs a compiled, trusted project; nothing untrusted | — | G9: cannot be the base of the static view |

## Decision
B. `FrameworkFacts::build(root, prev)`:

- **Activation** first (ADR 0891). With no Phoenix or Ecto package, it reads `mix.lock`
  (or `mix.exs`) and returns.
- **Walk** the project, skipping `deps`, `assets`, `node_modules`, `cover`, `doc`, `tmp`
  and `_build`. Also read `deps/phoenix_live_view/lib/phoenix_component.ex` when LiveView
  is active, for `Phoenix.Component`'s own components (`<.link>`, `<.form>` …).
- **Prefilter** each `.ex`/`.exs` file by byte markers (`Phoenix.Router`, `:router`,
  `Phoenix.Endpoint`, `attr :`, `slot :`, `embed_templates`, `Ecto.Schema`,
  `embedded_schema`, `Ecto.Migration`, `__using__`, `~H`). Only matching files are parsed.
  Every source and template is also byte-scanned for `~p` (ADR 0896).
- **Reuse** a file's facts when its size and modification time match the previous build
  (router files also need the same dev flags, ADR 0892).
- **Threads:** one, or up to 4 when 64 or more files need reading.
- The result is an immutable `Arc<FrameworkFacts>`. The workspace swaps it into a shared
  handle in one pointer write (ADR 0904).

ADR 0710's "during indexing, under the index budgets" is met in spirit and not in letter.
The rules run after the index publishes, under their own budget, so the cold index
budgets do not move. FW-01 keeps this split.

## Consequences
- Measured cost (release `framework_report`, 20 runs, 16-thread Linux host at load 2.6):
  - phoenix-with-deps: 1,186 files walked, 333 parsed (408 routes, 512 components, 12
    schemas, 233 migrations, 956 `~p` uses). Cold median 39.5 ms (min 38.7, max 52.4).
    Unchanged rebuild median 4.0 ms.
  - fixtures/phoenix: 29 files, 8 parsed. Cold 1.54 ms, unchanged 0.16 ms.
- Paired main/branch runs of the touched index budgets showed no regression beyond noise
  (progress entry).
- Proposed for the lead (protected): a `framework.build` scenario in `perf/*.toml`,
  p95 ≤ 100 ms cold and ≤ 10 ms unchanged on phoenix-with-deps (ADR 0907).
