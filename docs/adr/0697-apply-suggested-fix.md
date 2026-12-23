# 0697 — Apply Suggested Fix (Alt+Enter, ⌥↩): the safe fix at the cursor, as one undo step

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for N-01, under spec §13.0 · **Tickets:** N-01 · **Related:** ADRs 0695, 0696, 0454

## Context
The popover previews a fix, so the user needs a way to apply it. The popover is
gpui-component's Markdown view, which has no buttons.

## Decision
- **The command.** `ApplySuggestedFix` is bound to `alt-enter` in the workspace (on
  every OS; IntelliJ's quick-fix key) and is in the palette as "Apply Suggested Fix".
- **Which fix.** It takes the diagnostics on the cursor's line, the one under the cursor
  first. It explains each one again (no stored state) and takes the first fix that
  applies to the line now.
- **The edit.** It replaces the line as one editor edit (one undo step) and puts the
  cursor after the new name. The status bar says "Applied: Use String.upcase", or why
  nothing was done.
- **Key collisions.** Alt+Enter is free in every context: neither the editor (gpui-base)
  nor Iridis binds it.

## Alternatives considered
- **An entry in Refactor This (Ctrl/Cmd+.).** Rejected for now: that menu lists
  refactorings planned against the index. A one-line fix does not need a plan, and
  mixing the two would blur both. O-02 can revisit this when there are several fixes.
- **A link in the popover.** Rejected: links in the popover open URLs through the OS,
  and an `iridis:` URL scheme is more surface than one key.
