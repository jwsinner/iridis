# 0710 — Plugins: first-party framework adapters first, then narrow user integrations; no marketplace

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** lead, under spec §13.0 · **Tickets:** FW-01–FW-04 · **Related:** spec §8.9, §117 (out of scope), risks ("Feature creep across Phoenix/Ecto/Oban/Erlang"), anti-goals ("another general-purpose extension ecosystem"); ADR 0454 (user keymap); G9 (trust)

## Context
The founder asked about plugin support, and about features for libraries such as Oban and Absinthe.

The spec already sets the frame:
- The internal typed extension points (test providers, inspectors, navigation providers, framework adapters) exist inside the app.
- There is "no public plugin API or marketplace until domain contracts and a sandbox policy are stable".
- Framework adapters come after the core, with "no support claims without fixtures".
- A general-purpose extension ecosystem is an anti-goal.

What users of Oban and Absinthe need is mostly the same three things:
1. The editor understands the library's macros as definitions. Examples: a `field :name` inside `object`, a worker's `queue:`, a cron entry naming a worker.
2. A view of the library's state in the running app, such as queues and jobs, or a query and its resolvers.
3. Checks for the mistakes newcomers make. One example is matching atom keys on Oban job args, which arrive with string keys.

## Decision
Three layers, in this order.

1. **Framework adapters, first-party (FW-01–FW-03).** One internal adapter contract, proved on two real libraries before anything is public. Each adapter has three parts:
   - **DSL rules, declarative.** Which macro calls define which symbols, with names, kinds, the parent and the source range. The index, outline, Go to Symbol, Find References and the breadcrumbs use them without per-library Rust code.
   - **Runtime inspectors, through the helper.** Library-specific helper methods in the running app return typed data: tables, trees and actions. Native components render it, so the polish and the speed are ours and do not depend on a plugin's UI code.
   - **Checks and actions.** Diagnostics with plain-language explanations (N-01's format), and commands added to the palette.
2. **User integrations, narrow (FW-04, later).** These open only after the contract has held for two adapters:
   - Declarative packs in TOML: DSL rules, snippets, tasks, keymaps and themes. They are data, so there is no sandbox question.
   - Project-side Elixir integrations. A dev-only dependency that implements a small behaviour and runs in the project's own VM, so only in trusted projects (G9). It extends the inspectors the same way first-party adapters do.
3. **No marketplace, no arbitrary UI code, no native plugins.**

Throughout:
- Adapters are never on the keystroke path.
- DSL rules are evaluated during indexing, under the index budgets.
- Inspectors are pull-only, bounded, and time-limited, like the other helper methods.
- An adapter switches on only when the library is in `mix.lock`. It costs nothing otherwise.

## Alternatives
- **A WASM extension host (Zed's model: a sandboxed runtime with an interface definition).** It is the right shape if we ever run third-party code in the IDE process. But it is a large, permanent API surface to version and document, and the spec rules it out until the domain contracts are stable. Reconsider it in FW-04 only if declarative packs plus project-side Elixir can't cover real requests.
- **A JavaScript extension host (VS Code's model).** It brings a second runtime into the app, with its memory and startup cost, and extensions draw their own UI. Both cut against perf > devx > polish.
- **JVM-style in-process plugins (IntelliJ's model) or Rust dynamic libraries.** Rust has no stable ABI, and in-process native code has full access and can crash the IDE. Rejected.
- **Lua or a scripting language in the IDE.** It's familiar to Neovim users. But it is a third language to support, and the Elixir developers we target already have Elixir. Rejected for now.
- **Build Oban and Absinthe support as one-off code, with no contract.** It's faster for the first library, but every later library (Ash, Ecto, Commanded, Broadway) would repeat the work. The contract also gives FW-04 something tested to open up.

## Consequences
- Oban and Absinthe support shows what Iridis does that a generic editor can't, without committing to a public API yet.
- Each adapter needs a fixture project (spec: no support claims without fixtures) and gated tests against the library's supported versions.
- A Pro or paid add-on of a library (Oban Pro, for example) is out of scope unless a fixture can use it legally. Adapters must not break when one is present.
- FW-04 gets an ADR of its own before anything opens. It covers versioning, trust and what a pack may contain.
