# 0245 — Navigation (F12/Ctrl+click into `deps/`, Navigate Back, Find References panel), symbols from ide-index, and Expert's state in the status bar with crash countdown and Restart

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-04, under spec §13.0 (lead agent reviews) · **Tickets:** C-04 (parts 3, 6, 7)

## Context
Go to definition (F12 and Ctrl+click), including into `deps/`. Find references in a
results list. Document and workspace symbols, preferring ide-index's local symbols.
Expert's state (downloading, starting, building, ready, crashed with restart), progress,
and crash restart with backoff through the existing supervision (ide-lsp's restart policy
and the PriorityHandle registered with the job queue, ADR 0171).

## Research
- gpui-base's editor (Apache-2.0) asks the `DefinitionProvider` on Ctrl+hover (per word)
  and on its `GoToDefinition` action. On click, or when the action's answer arrives, it
  calls the host's `show_document` handler with the first `LocationLink`, and stops there
  when the handler returns true. Positions in that link reach only the handler, so they
  can carry ide-lsp's (line, UTF-8 byte column) unchanged.
- Expert answers definitions into `deps/` with the dependency's source path. Checked on
  `umbrella-with-deps`: F12 on `JasonV.encode_to_iodata!` in
  `apps/elixir_ls_utils/lib/wire_protocol.ex` opened `deps/jason_v/lib/jason.ex` at line
  210, col 7.
- `textDocument/references` uses the same location type. ide-lsp now has
  `Session::references` (superseding, like definition).
- ide-index already provides symbols for Go to Symbol (Ctrl+Shift+O / Ctrl+T, ADR 0194)
  and the breadcrumbs. They are local, instant, work untrusted, and stay current while
  typing.
- ide-lsp's session restarts a crashed server itself (0.5 s, 1 s, … ≤ 15 s; gives up after
  5 crashes), reopens open documents, and reports `Status::Crashed{restart_in}`. Measured:
  after `kill -9` of Expert, the GUI showed the crash and Expert was ready again 0.8 s
  later.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Definition through the editor's hooks, positions in bytes, opening through `Editors::jump_to` (opens the file if needed, exact column, remembers where the jump started)** | One request per F12; Ctrl+hover asks per word (superseded requests are cancelled) | Reuses the editor's Ctrl+hover underline and click handling | Same gesture as other editors | — |
| B. Own key and mouse handling | Same | Duplicates the editor's | — | Two code paths |

Symbols: **ide-index** (A) versus Expert's `documentSymbol`/`workspace/symbol`. Expert's
need a trusted, ready server and a round trip, and add nothing ide-index lacks for
navigation.

Status: **a state machine in the client** (`ExpertState`: off with reason, waiting for
toolchain, needs consent, downloading %, starting, busy with Expert's progress title and %,
ready, crashed with countdown, failed with reason) versus showing raw `Status` events.

## Decision
- **F12** is bound to the editor's `GoToDefinition` in its key context. Ctrl+click is the
  editor's own. The palette's "Go to Definition" focuses the active editor and dispatches
  the same action. Targets open through `jump_to`, which pushes (path, offset) onto a
  100-entry back stack. **Navigate Back**: Alt+Left (Ctrl+- on macOS).
- **Find References** (Shift+F12, palette): the REFERENCES tab of the bottom panel lists
  them grouped by file with each line's text (read off the UI thread), sorted by path and
  position. Clicking a row jumps there.
- **Bottom panel**: PROBLEMS and REFERENCES tabs in a vertical split under the editors.
  Ctrl+Shift+M toggles Problems.
- **Symbols**: Go to Symbol stays on ide-index. No Expert symbol requests are made.
- **Status bar**: Expert's state (hidden while off: the trust item already says why),
  with a spinner, error or warning icon, and error/warning counts. Clicking the state
  opens a dialog with the explanation, the last crash's reason and stderr tail, and
  **Restart Expert** (also in the palette), which calls `Session::restart`: a fresh
  server and the restart count reset, through the same supervision. While a restart is
  scheduled, the label counts down (`Expert crashed: restarting in N s`).

## Consequences
- Ctrl+click needs the pointer to move with Ctrl held (that is how the editor learns
  the target). The in-app driver cannot hold modifiers while moving, so the screenshots
  use F12.
- Commands that need Expert are shown disabled in the palette of an untrusted folder,
  with the reason (ADR 0194's rule).
- No deviation from earlier ADRs. Licences: gpui-base/gpui-component (Apache-2.0),
  lsp-types (MIT).
