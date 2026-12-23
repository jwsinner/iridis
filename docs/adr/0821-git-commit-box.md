# 0821 — The commit box: a growing message field (Ctrl/Cmd+Enter commits), Amend checkbox that loads the last message, "Commit (n)" button, an untrusted note, a spinner with Cancel, and the outcome with git's output

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-09b, under spec §13.0 · **Tickets:** C-09b · **Related:** ADRs 0814, 0820, 0826

## Context
Commit with a message, amend; in an untrusted folder "the UI says so"; a commit never
hangs the UI (timeout and cancel).

## Research
- VS Code: one-line field that grows, Ctrl+Enter, Commit button with a dropdown (Amend).
  IntelliJ: a multi-line editor, "Amend" checkbox that loads the last message, Commit
  button; output of failed hooks in a balloon with "Show details". Xcode: a sheet.
- A checkbox makes amend visible and reversible before committing; a dropdown hides it.
- Hooks can print a lot (a failing test run); the outcome needs a bounded, scrollable,
  monospace detail area, not a toast.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Inline box: auto-growing textarea (2–10 lines), Amend checkbox, primary "Commit (n)"/"Amend" button, untrusted note, busy state with Cancel, outcome with dismiss + monospace detail (120 px, scrolls)** | No cost when idle | Ctrl/Cmd+Enter from the field; message kept on failure | IntelliJ-like; state always visible | Takes vertical room in CHANGES |
| B. Commit dialog | — | Extra step each commit | Modal | — |
| C. Toast for the outcome | — | Hook output lost | — | — |

## Decision
**A.** `git_ui::commit_box`. The button shows the staged count and is disabled with nothing
staged (unless amending); an empty message is refused with a note in place. Ticking Amend
fills an untouched box with `HEAD`'s message (read in-process) and restores the typed
text when unticked. In an untrusted folder a warning line says "Untrusted folder: git hooks
will not run."; the outcome names the hooks skipped. While git runs: a spinner, "Committing…",
Cancel (stops the process tree). Success clears the box and shows "Committed 1a2b3c4: summary";
failure keeps the message and shows git's words (signing failures with the pinentry hint).

## Consequences
- The message survives a failed hook, a cancel or a signing failure.
- Screenshots: `docs/demo/img/c09b-changes-{dark,light}.png`.

## How to overrule
The box is one function (`commit_box`) rendered by CHANGES.
