# 0897 — HEEx component-call checks: Phoenix's own rules and messages, off the UI thread, as a Phoenix producer in Problems

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-23, under spec §13.0 · **Tickets:** C-23 · **Related:** ADRs 0242, 0837, 0838, 0894

## Context
The ticket asks for a diagnostic for an unknown attr or a missing required one, without
adding to the keystroke path and with diagnostics off the UI thread. Phoenix emits these
as compile warnings, but only on compile, and only in trusted projects.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Wait for compile warnings (Expert or `mix compile`) | a compile | late; not untrusted; not while typing | — | — |
| B. A small HEEx tag lexer and Phoenix's checks against the declarations the facts read, on the background executor when typing pauses, when a tab opens and when the facts change | a lex of the file's HEEx regions (`.heex` or `~H` contents) and lookups | warnings as you type, untrusted, worded like the compiler's | squiggles and Problems entries like Credo's | rule drift with Phoenix versions (gated test compares) |
| C. A full HEEx parser | more work per check | — | — | out of scope |

## Decision
B.

- **Lexer** (`heex.rs`): component tags `<.name …>`, `<Mod.name …>` and `<:slot …>`. It
  skips EEx tags, comments, quoted values and `{…}` expressions, so a `>` inside an
  expression does not end a tag.
- **Checks**, as in `Phoenix.Component.Declarative`:
  - `undefined attribute "x" for component M.f/1`, and the same in a slot;
  - `missing required attribute "x" for component M.f/1`, and the same in a slot;
  - `missing required slot "x" for component M.f/1`;
  - `undefined slot "x" for component M.f/1`;
  - `global attribute "x" in component M.f/1 may not be provided directly`.

  Globals are the `phx-`, `aria-` and `data-` prefixes, the HTML global list and
  `include:`. A root `{@rest}`-style spread suppresses the missing-required checks.
  `:if`, `:for` and `:let` are special. `inner_block` counts as present for any tag with a
  closing tag and missing only for a self-closing one; this is Phoenix's rule
  (`TagEngine` builds `inner_block` from the tag's body, even when the body holds only
  slots). Calls the facts can't resolve, and components that declare nothing, are not
  checked, as in Phoenix.
- **When:** `Editors::heex_check` runs on the background executor when typing pauses (the
  existing pause hook), when a tab opens and when new facts land. The result is tied to
  the document version and mapped through later edits, like Credo's issues (ADR 0838).
- **Where:** `Producer::Phoenix` in Problems (ADR 0837), with severity warning, as
  Phoenix reports them.

## Consequences
- On the fixture plus a file of bad calls, the static set equals the compiler's set of
  Phoenix component warnings on Elixir 1.19.7 and 1.20.5 (gated, ADR 0907).
- Only open files are checked. A project-wide pass over unopened templates did not land
  (ADR 0909).
