# 0894 — Function components and what `use` injects: read per module, including `Phoenix.Component`'s own `attr.(…)` declarations

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-23, under spec §13.0 · **Tickets:** C-23 · **Related:** ADRs 0893, 0897

## Context
`<.header>` in a LiveView resolves through what `use ShopWeb, :live_view` injects: the
web module's `html_helpers` quote imports `ShopWeb.CoreComponents`, and
`Phoenix.Component` itself is imported (`<.link>`, `<.form>`, `<.live_component>` …).
To resolve tags and check calls the way the compiler does, the facts need each module's
aliases, imports and `use`s, what each `quote` injects, and the components with their
declarations.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Resolve by name only (any component called `header`) | lookup | wrong for two `header`s, no checks | — | false diagnostics |
| B. Per-module facts: aliases, imports, `use`s, injected imports and aliases per `quote` function, components with `attr`/`slot` (type, required, default, values, doc, slot attrs), `embed_templates`; scope resolved transitively when asked | parse of a few files | resolves like the compiler for the usual shapes | — | dynamic `quote`s (`unquote` of a computed module) not followed |
| C. Ask the VM (`__components__/0`) | exact | trusted and compiled only | — | G9 |

## Decision
B.

- `use M, :which` injects what the `quote` in `M.which/0` imports and aliases, followed
  through `unquote(helper())` calls to the same module's functions. Plain `use M` follows
  `__using__/1`.
- `Phoenix.Component` declares its own components with `attr.(…)` and `slot.(…)`
  (anonymous calls, because the macros are not yet defined while that module compiles).
  `syntax::anon_call_name` reads that form. Without it, `<.link navigat=…>` would not be
  checked.
- `embed_templates "page_html/*"` links `.heex` files to their module, so a template's tags
  resolve from the embedding module's scope.
- Dependencies are not parsed, except `phoenix_component.ex` (ADR 0890).

## Consequences
- The gated test's set of Phoenix component warnings equals the static checks' set on both
  toolchains (ADR 0907), so resolution matches the compiler on the fixture's shapes.
- A component imported from a dependency other than LiveView is unknown. Calls to it are
  not checked (no false diagnostics) and do not navigate.
