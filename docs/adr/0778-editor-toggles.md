# 0778 — Editor toggles: line numbers, whitespace, indent guides, inline diagnostics and soft wrap, global, in settings.txt

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for B-08, under spec §13.0 · **Tickets:** B-08 · **Related:** ADRs 0744, 0750

## Context
The ticket asks for one palette action for each toggle that maps to an editor setting
already present (line numbers, whitespace, indent guides, inline diagnostics), with
relative numbers, soft wrap and zen as stretch goals. V-02's LazyVim import listed
`<leader>ul/uw/ug/ud` as "no setting for this toggle yet".

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Per file | — | state per tab | surprising when switching files | — |
| B. Global, persisted in `settings.txt` (`editor.line_numbers on|off` …, written only when not the default), applied to every view (owners and mirrors) and to each new editor | one setter per editor when toggled; nothing on open with defaults | `settings::EditorToggles`, `editor/toggles.rs` | the status bar says the new state | none |

## Decision
B. Inline diagnostics off removes the squiggles in the text; the gutter icons and Problems
still show diagnostics. Soft wrap uses the editor's own wrap. Relative line numbers and zen
mode did not land (ADR 0783).

## Reasoning
1. Performance: an editor built with the defaults gets no extra calls.
