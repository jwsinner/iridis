# 0696 — Explanations are made when shown: on the popover's first display, and off the UI thread for the cockpit

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for N-01, under spec §13.0 · **Tickets:** N-01 · **Related:** ADRs 0694, 0697, 0273

## Context
"Explanations must not slow the diagnostics path. They are looked up lazily, when a
popover or cockpit row is shown."

## Research
- The editor's diagnostic popover is gpui-component's `DiagnosticPopover`, which renders
  the diagnostic's message as Markdown. The input state exposes
  `diagnostic_popover()`, `present_diagnostic()` and `diagnostics()`.
- The hover code keeps the popover while the pointer stays on an *equal* entry. An entry
  replaced in the set is therefore shown once it is presented again, and is then stable.
- The editor already observes the active tab's state (cursor facts, session).

## Decision
1. **Popover.** The active tab's observer calls `Editors::explain_popover`.
   - It does nothing unless the popover's `Rc` changed (a pointer compare).
   - The first time a diagnostic is shown, it calls `explain` once and stores the
     Markdown on the diagnostic (`Diag::explained`, also when there is nothing to add).
     It then rebuilds the tab's diagnostic set and presents the new entry.
   - The Markdown is the original message, a rule, then "**In plain words: title**", the
     paragraph, then either the fix's before and after with its key (Alt+Enter) or the
     example, then the links.
   - A new diagnostics set starts unexplained. Problems keeps the original message.
2. **Cockpit.** When TEST RESULTS gets a failure view, `failure_notes` runs on the
   background executor.
   - It reads the line of the first project frame (files up to 1 MiB) to tell a `^` pin
     apart, and to preview a fix.
   - It returns one optional note per failure. An "In plain words" card (light-bulb
     icon, info tint) shows under the failure's assertion, above the stack.
   - Notes for a view that is no longer shown are dropped.
3. **`LearnElixir.NotSolvedYet`** has no explanation. Its own message is the help.

## Alternatives considered
- **Explain every diagnostic as it arrives.** Rejected: it does work on the diagnostics
  path for messages nobody opens.
- **A popover of our own.** Rejected: it would duplicate gpui-component's positioning and
  dismissal. The Markdown popover renders code blocks and links already.
- **Reading the source line on the UI thread.** Rejected: it is file I/O.

## Consequences
- The cost on hover is a few substring searches plus one set rebuild per diagnostic per
  diagnostics set.
