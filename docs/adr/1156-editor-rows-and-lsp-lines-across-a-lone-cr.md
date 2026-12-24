# 1156 — Editor rows and LSP lines are translated separately, so a lone CR no longer shifts positions

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch N, under spec §13.0 · **Tickets:** hardening N (ZED-39, ZED-40) · **Related:** ADRs 0080 (LSP client core, UTF-8 positions in the API), 0124, 1112 (CRLF)

## Context
LSP 3.17 ends a line at `\n`, `\r\n` or a lone `\r`. Expert does the same:
`Forge.Document.LineParser` splits on `["\r\n", "\r", "\n"]`. Expert names no
`positionEncoding`, so it gets UTF-16, which `ide-lsp` already negotiates and translates
(`handshake_utf16_definition_and_sync`). The editor's rope counts rows at `\n` only
(ropey's LF metric), and `ide-lsp`'s `TextPos`, documented as the editor's row and byte
column, used the LSP line table. In a file with a lone `\r` (a pasted string, old Mac line
endings), every row below it was sent as the wrong line: definitions, diagnostics,
completions and formatting edits landed one line off per lone `\r`. On main,
`pos(foo)` in `"s = \"é\rb\"\r\nfoo(ü)\n"` gave `TextPos { line: 2 }` where the editor's row
is 1.

## Decision
`LineIndex` keeps the LSP line starts and, only when the text has a lone `\r`, a second
table of row starts at `\n`. `pos`/`offset` (`TextPos`) use rows. `to_lsp`/`from_lsp` use
LSP lines. The translation goes through byte offsets, so it is the same code for UTF-8 and
UTF-16. A text with no lone `\r` has one table, as before.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Two tables, the second only when needed** | No cost without a lone `\r` | Positions right everywhere | — | — |
| B. Make the editor count `\r` as a row break | — | A lone `\r` shows as a line break, unlike the file's own tools | Surprising | Changes the text model (K1) |
| C. Normalise lone `\r` on load | — | — | — | Changes the user's file on save |

## Consequences
- **Tests:** `pos::tests::a_lone_cr_ends_an_lsp_line_but_not_a_row` (CRLF, lone CR, UTF-16
  and UTF-8 columns, a column inside a character). The proptest `round_trips_on_char_boundaries`
  now also checks that `TextPos` lines count `\n` only.
- **ZED-40** stays Covered: `crash_mid_request_restarts_and_reopens` and the `kill-expert`
  crash case. A request in flight when the server dies gets an error, the session
  restarts, and the documents are reopened.
