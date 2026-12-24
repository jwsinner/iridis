# 1293 — Replace mode keeps its caret after a character that paired with the text after it

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AB, under spec §13.0 · **Tickets:** hardening AB (review of batch Z, finding 4) · **Related:** ADRs 1190, 1191, 1270

## Context
A regional indicator committed on its own (🇩, the first half of a flag) in Replace mode
replaces one character, and can pair with the regional indicator after it: on `AX🇺🇸` at
`X`, 🇩 replaces `X` and joins 🇺 (`A🇩🇺🇸`, clusters `A`, `🇩🇺`, `🇸`). The engine's caret,
after 🇩, is inside the cluster `🇩🇺`. Between two keys of one run that is allowed (ADR 1270),
but when the keys have run `vim_settle` snapped it to the cluster's start (ADR 1190), before
the 🇩 just typed. Backspace then put the replaced `X` back over the `A` before it
(`X🇩🇺🇸`), and the next character typed replaced the cluster `🇩🇺`, so the 🇺 was lost.

A typed character can also join a cluster from before where `R` began (an accent typed
after the `e` before the caret, 🇩 after a lone 🇩). It replaces nothing (ADR 1270), and no
entry of the session covers that cluster, so Backspace only moved over it and left what was
typed.

On main's engine: `vim::tests::hab::replace_mode_after_a_lone_regional_indicator` failed all
14 cases (7, each with native and engine typing; `🇩` then Backspace on `A¦X🇺🇸` gave
`¦X🇩🇺🇸`), and `replace_mode_lone_regional_indicators_then_backspaces_give_the_text_back` 62
of 168.

## Research
- `:help Replace-mode`: Backspace puts back the character the last typed one replaced, and
  the next character replaces the next one.
- UAX #29 (GB12, GB13): regional indicators pair from the start of a run of them, so one
  put in before another pairs with it.
- In Replace mode the engine types every key (the platform's text is keys there, ADR 1227);
  the editor never types at the caret. `Text::prev` and `Text::next` find cluster boundaries
  from any character boundary.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Replace mode's own caret (where the engine put it, on a character boundary, not inside `\r\n`) is not snapped when the keys have run; a character that joins a cluster from before `R` began records it, and Backspace there puts it back as it was** | none | Backspace and the next character act where the user typed | the caret is drawn between 🇩 and 🇺 until the next key, where the typing is | an editor action at that caret (a paste) puts its text between the two indicators, as anywhere else |
| B. Pop Replace mode's entries by byte length | none | Backspace removes what was put in | — | the caret still snapped before 🇩: the next character replaced `🇩🇺` |
| C. Snap to the cluster's end | none | — | — | Backspace takes 🇺 too |

## Decision
**A.** `Vim::adopt` keeps Replace mode's own caret also when the keys have run (insert mode
still snaps it: the editor types there). `InsertSession::joined` records the clusters from
before the session's start that a typed character joined, with the stack depth then;
Backspace at that depth puts the cluster back, the caret after it.

## Consequences
- **Tests:** `vim::tests::hab::replace_mode_after_a_lone_regional_indicator` (7 cases,
  native and engine typing) and
  `replace_mode_lone_regional_indicators_then_backspaces_give_the_text_back` (4 texts with
  flags and lone indicators, 6 inputs, every start, native and engine typing). The
  random-keys test commits lone regional indicators and a combining mark, in Replace mode
  too; its caret check allows Replace mode's own caret inside a cluster.
- ADR 1190's rule (the caret never rests inside a cluster) has this one exception, Replace
  mode's own caret.
