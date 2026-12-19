# 0502 — `unquote` tracking: tag what each unquote produced, in its metadata

**Status:** accepted
**Date:** 2026-12-19 · **Decided by:** the C-18 agent · **Tickets:** C-18

## Context
In authoring mode the founder's ask is to see "the expanded elixir code in real time as
you're going into and out of quote/unquote": hovering an `unquote(...)` in the macro should
highlight the code it produced in the expansion, and the other way round. The expansion is
a fresh AST; nothing links its nodes back to the source `unquote` calls. Alternatives:

1. **Diff the expansion against one with each unquote replaced by a sentinel.** One extra
   expansion per unquote; sentinels change what the macro computes (pattern matches, guards
   on the unquoted value). Rejected.
2. **Use the `:line`/`:column` meta that `quote` keeps.** It records where the *quote*
   was, not which unquote produced a subtree, and `location: :keep` changes it. Rejected.
3. **Tag the unquoted values.** Chosen.

## Decision
- Before compiling the edited module, the expander walks its AST. Inside a `quote` (depth
  1; nested quotes and `quote(unquote: false)` are left alone) every `unquote(expr)` becomes
  `unquote(IridisScratch.Mark.tag(id, expr))` and every `unquote_splicing(expr)` becomes
  `unquote_splicing(IridisScratch.Mark.tag_list(id, expr))`, `id` being the unquote's index in
  source order. The source positions (line, column, and the `closing` paren's) are recorded
  per id.
- `tag/2` adds `iridis_u: id` to the metadata of a node with metadata. A literal (atom,
  number, string, list, two-tuple) has none, so it is wrapped as `{:__block__, [iridis_u: id,
  iridis_lit: true], [literal]}`; the wrappers are removed before any further expansion and
  before printing, so they never reach the compiler or the user.
- The tags ride through expansion untouched (metadata is preserved by `quote`, `Macro`'s
  walkers and the compiler's expansion), so the final AST still says, per subtree, which
  unquote made it, including when a value is passed through other macros.
- Function names in heads (`def unquote(name)()`) are tagged at the call, and printed with
  a head marker so only the name is highlighted, not the whole call.
- Source ranges are line/column from Elixir (characters) converted to byte offsets on the
  host from the exact buffer text the request was made from. If the buffer changed before
  the answer arrived, the source marks are not drawn for that answer (the next one has them).

## Consequences
- The macro runs on the same values as without tagging: the tag is applied to the value
  the unquote evaluates to, after the macro's own code ran.
- A value that the macro inspects *after* unquoting (rare: `Macro.prewalk` over its own
  generated quote) sees one extra metadata key, or a block around a literal. Expansions of
  such macros are still correct except that a literal pattern-matched on afterwards may not
  match; the call-site mode (no tagging) is unaffected.
- Tests: the gated suite checks `unquote(name)` → `max_rate_bps` and `unquote(value)` →
  `500` for `defconst`, and `unquote(verified_routes())` → the `use Phoenix.VerifiedRoutes,
  …` block in `ShopWeb.controller/0`.
