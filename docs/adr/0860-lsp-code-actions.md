# 0860 — Expert's code actions: typed, with the published diagnostics as context

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for O-02, under spec §13.0 · **Tickets:** O-02 · **Related:** ADRs 0242, 0861

## Context
Ctrl+. must show Expert's quick fixes next to Iridis's. `ide-lsp` had no
`textDocument/codeAction`.

## Decision
- `Session::code_actions(path, version, range) -> Pending<Vec<CodeAction>>`, through the
  actor like the other requests (superseded by a newer one, stale when the document moved
  on). The client advertises `codeAction` with literal support, `isPreferred` and
  `disabled`.
- **Context diagnostics** are the ones Expert itself published for the file that overlap
  the range (kept per path from `publishDiagnostics`), so its quickfixes for them come
  back.
- **`CodeAction`** holds title, kind, preferred, disabled reason, the edits per file
  (`TextEdit` ranges in the client's line/UTF-8-byte-column positions, from
  `documentChanges` or `changes`) and whether it had a command. `is_quickfix()` is the
  `quickfix` kind family. Actions with only a command are dropped: this client runs no
  server commands.
- Tests: a fake-server test (context, edits, staleness) and the gated
  `expert_quick_fixes`: Expert 0.2.6 returned "Rename to `_discount`" (quickfix),
  Extract variable/function (`refactor.extract`) and Introduce IO.inspect (quickfix).
