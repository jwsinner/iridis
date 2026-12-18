# 0242 — Diagnostics in the GUI: byte offsets at the version Expert saw, mapped through later edits; squiggles re-applied after every edit; gutter markers; one Problems store with freshness; `s2f.diag` split into Expert and IDE time

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-04, under spec §13.0 (lead agent reviews) · **Tickets:** C-04 (part 2), spec LS-03

## Context
Squiggles, a Problems list (one source of truth: LS-03) and gutter markers. Stale
diagnostics must not stay where the text changed, and positions must follow later edits.
Expert's `publishDiagnostics` carries **no version**, so a set can describe text that was
edited since. Positions arrive in UTF-16 (Expert's choice). gpui-base's editor uses
lines and chars, and ide-doc and ide-lsp use bytes.

## Research
- ide-lsp converts positions with the open document's line index. Since C-04 it also
  gives each diagnostic `offsets`, byte offsets into the open document's text at
  `doc_version` (the session's version when the set arrived), and `received`, the time it
  reached the session thread.
- gpui-base's `DiagnosticSet` (Apache-2.0) is a sum tree keyed by byte range, built from
  `Position`s (line, char) against the editor's rope. The editor **clears it on every
  edit** (`diagnostics.reset` in its edit paths), so a host that wants diagnostics to
  survive typing must re-apply them after each edit. Pushes must be in range order.
- The editor has line decorations with gutter icons (`LineDecorationProvider`), queried
  per visible row range.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Keep each tab's diagnostics as byte ranges. On arrival, map them from the version Expert saw to the current one through ide-doc's change log. On each edit, shift them by that edit and drop any the edit touched, then re-apply to the editor** | Per edit: one pass over the file's diagnostics (none for most files) | Same mapping code for both paths (`map_range`) | Squiggles follow the text; touched ones vanish at once; untouched ones stay until Expert rechecks | — |
| B. Clear everything on edit until Expert answers again | Free | Simple | Squiggles flicker off while typing | Problems list empties while typing |
| C. Show positions as received | Free | Simple | Squiggles land on the wrong text after edits | Wrong text marked |

## Decision
- **Base version:** each tab remembers its last 8 flushed `Version`s. A set whose
  `doc_version` matches one of them is mapped from there through `changes_since` to the
  current text. An unknown base (e.g. before the first flush) is taken as current. A
  `Resync` (log truncated) drops the set until Expert's next one.
- **Mapping** (`lsp::map_range`): unchanged if the edit is after the range, shifted if it
  is before, dropped if it overlaps (the text it described changed).
- **Editor:** after every edit, and when a set arrives, the tab's ranges (sorted) are
  re-pushed into the editor's `DiagnosticSet` with severity, source and code. Their
  messages show on hover through the editor's own diagnostic popover. Gutter markers come
  from a `LineDecorationProvider`: the worst severity per line, binary-searched per
  visible row range.
- **Problems** (`problems::Store`, the only store): sorted by path, one entry per file.
  Files not open keep Expert's positions, and their sets are remembered, so opening the
  file shows its squiggles at once. Each file shows its freshness: "current" (with age
  after a minute), or "edited since Expert checked it" once the editor moved its
  diagnostics. The panel is updated when typing pauses (150 ms), not per keystroke. The
  status bar shows error and warning counts. Clicking a row opens the file at the
  diagnostic.
- **`s2f.diag`:** a save marks `save.issued`. The first set for that file after it is
  logged with the split (Expert's time to the set reaching the session thread; the IDE's
  time from there to the frame showing it) and marks `save.diagnostics_shown` on that
  frame.

## Consequences
- Measured: `docs/perf/c-04-language.md` (s2f.diag on the library fixture: about 260–360
  ms, of which the IDE's share is 5–25 ms).
- No e2e scenario for `s2f.diag` yet: it needs an in-app driver that edits and saves after
  Expert is ready. That is a follow-up, so no `perf/e2e.toml` text is proposed here.
- Columns in the Problems list are UTF-8 bytes + 1, which differs from the status bar's
  character column on lines with non-ASCII text before the diagnostic (follow-up).
- No deviation from earlier ADRs. Licences: gpui-base/gpui-component APIs (Apache-2.0).
