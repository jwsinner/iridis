# 1227 — Replace mode: a line break replaces nothing, and an input method's text goes to the engine

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch U, under spec §13.0 · **Tickets:** hardening U (review finding 7) · **Related:** ADRs 0670, 1190

## Context
`:help Replace-mode`: typed characters replace characters; Enter inserts a line break
without replacing; Backspace takes back what was typed, putting back what was replaced.

- **Enter then Backspace.** The engine recorded nothing replaced for the break only on the
  character path, so Backspace after Enter put back the character the earlier key had
  replaced: `Rx<CR><BS>` on `abc` gave `xabc` (6 failed cases).
- **Input method text.** In Replace mode platform text input went to the editor, which
  inserted it: nothing was replaced or recorded, and a later Backspace put an older character
  over it (`¦漢abc` for `zabc`; 10 failed cases).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `type_text` records "nothing replaced" for every cluster it types past the line or as a break; Replace mode's committed text goes to the engine as keys (`TextRoute::Replace`)** | none | Replace mode works with Pinyin, Kotoeri, dead keys | the composition (pre-edit) isn't drawn in Replace mode; the committed text is | — |
| B. Diff the editor's insert and replace after it | O(n) per commit | — | composition drawn | two writers in one mode |
| C. Turn input methods off in Replace mode | — | CJK users can't use `R` | — | — |

## Decision
**A.** Pastes still go to the editor in Replace mode.

## Consequences
- **Tests:** `vim::tests::hu::replace_mode_enter_then_backspace` and
  `replace_mode_takes_an_input_methods_text_as_typed`.
- Known limitation: in Replace mode an input method's composition isn't drawn until it is
  committed. Founder checks on macOS (Kotoeri) and Windows (Microsoft Pinyin) in the demo
  READMEs.
