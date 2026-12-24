# 1196 — An LSP change that starts or ends between `\r` and `\n` is widened over the pair

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch R, under spec §13.0 · **Tickets:** hardening R (review finding 6) · **Related:** ADRs 0080 (LSP client core), 1112 (CRLF), 1156 (rows and LSP lines)

## Context
An LSP position cannot name the point between `\r` and `\n`: LSP 3.17 ends a line at
`\r\n`, so the point after the `\r` has no line and character of its own. `LineIndex::to_lsp`
moves such an offset back before the `\r` (ADR 1156). `didChange` sent the editor's edit
range through `to_lsp` as it was, so the server applied a different edit than the editor
made:
- inserting `a` between the `\r` and `\n` of `…€\r\na`: the server's copy became `…€a\r\na`,
  the editor's `…€\ra\na`;
- a reload from CRLF to LF plans "delete 1..2" in `a\r\nb`: both ends became `(0, 1)`, an
  empty range, and the server kept its `\r`.

From then on every position the server sent (diagnostics, definitions, formatting edits)
could be off for the rest of the session.

## Decision
`pos::incremental_change` plans each incremental change. Its ends are snapped to character
boundaries. An end that splits a `\r\n` is widened over its half of the pair, and that half
goes into the text sent (a `\r` before, a `\n` after). Replacing the widened range with that
text gives the editor's result in the server's copy. `actor::change` sends it and applies the
same replacement to its own copy of the document.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Widen the range by one byte at a split end** | Two byte reads per change | Server and editor agree | — | — |
| B. Send the full text when a change splits a pair | Full text of a large file on those edits | Same result | — | Servers re-parse the whole file |
| C. Forbid edits between `\r` and `\n` in the editor | — | — | — | Every edit source (paste, reload, LSP edits, Vim) must obey it |

## Tests
- `ide-lsp` `pos::tests::a_change_between_cr_and_lf_is_widened` (the reload case and an
  insert between the pair).
- `pos::tests::the_servers_text_follows_every_edit`: a proptest applies random edits (CRLF
  splits, lone CRs, multi-byte characters, UTF-8 and UTF-16) to the editor's text and,
  through the LSP range, to a model server's text (`from_lsp` on its own copy, as an LSP 3.17
  server reads it), and compares them after every edit. On main it failed with the first
  example above.
