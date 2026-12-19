# 0546 — Restructurings and their layout: pipe ↔ nested call, extract function, inline variable, extract module attribute, introduce alias, laid out as `mix format` would

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for C-19, under spec §13.0 · **Tickets:** C-19

## Context
A restructuring that leaves code `mix format` would change makes the user's next format a
second diff. The acceptance requires pipe ↔ call and extract function to round-trip on
fixtures and stay `mix format`-clean. Running the formatter on every preview needs a VM and
trust.

## Alternatives
| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| A. Run `mix format` on the result | A VM per preview (hundreds of ms), trusted only | Exact layout | — |
| **B. Lay out the result as the formatter does for these shapes (98 columns, two-space indent): one line when it fits, else the formatter's break (arguments one per line, one pipe stage per line)** | ~2–4 ms per restructuring | The result is format-clean on the fixtures, checked by gated tests and a property | — |

## Decision
- **Pipe → nested calls.** The pipeline at the cursor becomes nested calls, each stage's
  input its first argument. A stage that is not a call is refused.
- **Call → pipe.** The outermost nested call at the cursor with a pipeable first argument
  becomes a pipeline, one stage per line when it does not fit. Stage arguments are joined
  on one line unless comments sit among them (a property test found broken newlines kept
  from a multi-line call). Calls that cannot be stages (operators, special forms,
  `unquote`) stop the chain.
- **Extract function.**
  - The selection must be whole statements, or one expression, inside a `def`/`defp`
    (not a macro or guard).
  - Free variables become parameters, in order of first use. Variables bound inside and
    used after become the result: one is returned as is, several as a tuple
    `{a, b} = f(…)`.
  - A last statement `out = expr` binding the single output ends the function with `expr`,
    so `--warnings-as-errors` sees no unused variable.
  - The new `defp` goes after the enclosing function's last clause, and the cursor goes to
    its name.
  - Conflicts: the module already has `name/arity`; an expression that binds a variable
    used after it (select whole statements).
- **Inline variable.** The value replaces every use (parenthesised where precedence needs
  it), and the match is removed.
- **Extract module attribute.** The selection must be a constant: literals, aliases,
  attributes, and operators of them. It becomes `@name`, defined before the function, and
  optionally replaces the constant's other occurrences in the module. Reserved names
  (`@doc`, `@spec`, `@impl` and the rest) and existing attributes are refused.
- **Introduce alias.** The qualified name at the cursor gets an `alias` in the module, with
  its other aliases or after `use`/`import`, and every qualified use after it in the
  module is shortened. A clash with an existing short name is refused.

## Consequences
- `library_pipes_and_extract_function_stay_formatted` (gated) checks the following on the
  `library` fixture:
  - pipe → call: `mix format --check-formatted` passes, and call → pipe back gives the
    identity;
  - extract function from `statement.ex`: format-clean, `compile --warnings-as-errors`,
    `mix test` pass, and undo restores.
- The property `a_pipeline_to_calls_and_back_is_the_identity` (64 cases) covers pipelines
  as `mix format` writes them.
- Shapes the formatter breaks differently (deeply nested keyword lists in stage arguments)
  may need one `mix format` after. This is not seen on the fixtures.
