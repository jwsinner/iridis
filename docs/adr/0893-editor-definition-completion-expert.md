# 0893 — HEEx and `~p` in the editor: definition and completion from the framework facts first; Expert keeps everything else

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-23, under spec §13.0 · **Tickets:** C-23 · **Related:** ADRs 0242, 0894, 0896, 0897

## Context
`<.component>` and `<Module.component>` should go to their definitions, and `~p"/path"` to
its route. Inside a component tag, completion should offer `attr` and `slot` names. The
ticket says not to duplicate Expert, to prefer the index for speed, and not to add work
to the keystroke path beyond what completion already does.

Expert does not resolve function components in HEEx (no definition or completion on
`<.header>` or its attributes), and it has no notion of routes. It does answer
definition, hover and completion for ordinary Elixir in `.ex` files and inside `~H`
interpolations.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Wait for Expert, fall back to the facts | an LSP round trip first, then the lookup | slower; Expert returns nothing for these | — | — |
| B. The facts first, only at HEEx tags, attributes, slots and `~p` paths; everything else goes to Expert as before | a byte scan back to the tag start (≤ 512 bytes) and a lookup: microseconds | instant jumps and completion where Expert has none | items carry type, default, `required` and doc | two sources of truth if Expert adds HEEx support (then defer to it: the facts answer only where Expert does not) |
| C. Merge both answers | double work | duplicates | — | — |

## Decision
B. `Editors::framework_definition`, `framework_completion` and `framework_trigger` run
before the LSP providers and return `None` outside their cases.

- **Definition:** a component tag goes to its `def`. Resolution follows the calling
  module's own components, then its imports (including those `use` injects), then aliases
  for remote tags. If that fails, it goes to the only public component with that name
  anywhere. An attribute name goes to its `attr` line, a slot tag to its `slot` line, and
  a `~p` path to the best-matching route (ADR 0896).
- **Completion:** component names after `<.`; attribute names inside a component or slot
  tag, required first, with type and default; slot names after `<:`. When the component
  has a `:global` attribute, its `include:` names are also offered ("HTML attribute,
  through :rest").
- **Trigger:** `.` or `:` right after `<`, or a space inside a component tag, opens
  completion without Expert. The test is a backward look of at most 512 bytes, on those
  characters only.

## Consequences
- No new work on ordinary keystrokes. The trigger check runs only for `.`, `:` and space.
- Untrusted folders get all of it: the facts come from source.
- A hover with the attr's doc was not added (Expert's hover is untouched).
