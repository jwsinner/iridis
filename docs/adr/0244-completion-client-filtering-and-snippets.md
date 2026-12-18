# 0244 — Completion: Expert is asked once per word, the list is filtered on the client with ide-search's matcher, snippets are expanded with the first placeholder selected

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-04, under spec §13.0 (lead agent reviews) · **Tickets:** C-04 (part 5)

## Context
Completion popup with keyboard navigation, snippet handling and client-side filtering
through ide-search's matcher. It must add no keystroke latency: async requests, results
checked for staleness.

## Research
- gpui-base's editor (Apache-2.0) has the menu, keyboard navigation and documentation
  side panel. It asks `CompletionProvider::completions` on trigger keystrokes and drops a
  result if the text revision or cursor changed meanwhile. It inserts an item's
  `text_edit` (range in char positions) and has **no snippet support** (it inserts
  `new_text` literally).
- Expert's lists for a module (`Money.` on the library fixture) are complete
  (`isIncomplete: false`) and hold every public function, so narrowing them locally gives
  the same items Expert would return for the longer prefix.
- ide-search's `QuickOpen` (ADR 0194) narrows incrementally as a query grows and
  allocates nothing per keystroke after warm-up.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. One request when a word starts (or after a trigger character, or when Expert said the list is incomplete); later keystrokes in the same word filter that list locally with `QuickOpen`** | Typing inside a word: no request, a matcher update on the cached list | Same matcher and scoring as quick-open | The list follows every key at once; same fuzzy ranking as the pickers | Items Expert would add for a longer prefix appear only if the list was incomplete |
| B. Ask Expert on every keystroke | A request, a flush and a list conversion per key | Simple | Lags behind typing by Expert's latency | Server load |
| C. Prefix filter only | Cheap | Simple | No fuzzy matching | — |

Snippets: **expand** `$n`, `${n:placeholder}` (nested), `${n|a,b|}` (first choice),
variables and escapes to plain text, and select the first placeholder after insertion.
The alternative, full tab-stop navigation, needs multi-range selection state in the
editor, which gpui-base does not expose.

## Decision
- `TabLsp` keeps the list for the current word (start offset, the word when asked,
  incomplete flag, items sorted by `sortText`, and a `Candidates` set of
  `filterText`/labels). The fast path, taken when the word grew from the asked one with
  no trigger character, a complete list and nothing in flight, answers synchronously
  (`Task::ready`) from the matcher. At most 200 items. An empty query keeps Expert's order.
- Requests go through `Editors::lsp_completion` after the keystroke (store in step), at
  the current version. Stale answers are dropped by ide-lsp and by the editor.
- Each item replaces the typed word (`word start..cursor`) through `text_edit`.
  Snippets are expanded (`lsp::snippet::expand`), and the inserted text and its selection
  are remembered. When the editor's next edit inserts exactly that text, the selection
  is set to the first placeholder. Without placeholders, the cursor goes to `$0` or the
  end.
- Triggers: a word character, or one of Expert's trigger characters, while Expert is
  ready. Ctrl+Space opens the menu on demand.

## Consequences
- Keyboard: Up/Down, Enter/Tab and Escape are the editor's own.
- Follow-up: tab-stop navigation through later placeholders, once the editor exposes
  multi-range selections.
- No deviation from earlier ADRs. Licences: gpui-base/gpui-component (Apache-2.0),
  lsp-types (MIT); the snippet grammar is from the LSP specification (no implementation
  followed).
