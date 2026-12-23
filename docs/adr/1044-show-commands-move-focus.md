# 1044 — Show commands, and clicks on a panel's tab, move the keyboard into the panel

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch F, under spec §13.0 · **Tickets:** hardening F, U-01, V-01 · **Related:** ADRs 1020 (Escape returns to the editor), 0623 (palette focus), 0956 (dialog focus)

## Context
Show Files, Find in Project, Show Application Outline, Show Debug and Show Terminal moved
the keyboard into their panel. Show Tests, Show Changes, Toggle Problems, Show Run Dock,
Show Test Results, Show Console and Show Calls only made the panel visible, and the
keyboard stayed in the editor. A user who chose Show Problems and pressed ↓ moved the
editor's cursor. In Vim mode, `j` moved it. The `learn-elixir` journey had to click the
Tests view before `?` reached it.

Conventions:
- **IntelliJ:** a tool window's shortcut (Alt+1 Project, Alt+6 Problems) or its stripe
  button activates the window, and the keyboard goes into it. Pressed again, it hides the
  window. Escape returns to the editor.
- **VS Code:** *View: Show Problems* / *Toggle Problems* (Ctrl+Shift+M), *Show Explorer*
  (Ctrl+Shift+E) and the other Show or Focus view commands open the view and focus it.
  Clicking an activity-bar icon or a panel tab focuses the view. Ctrl+1 goes back to the
  editor.
- **Zed:** the panels' toggle-focus actions (project panel, terminal, outline) open the
  panel and focus it. Project diagnostics open as a focused tab.
- **Xcode:** ⌘1…⌘9 show a navigator. *Move Focus To* (⌘J) moves the keyboard between the
  areas.

## Alternatives

| Option | Developer experience | Risk |
|---|---|---|
| **A. Every Show command focuses what it shows, and so does a click on a sidebar icon or a dock tab. Escape gives the keyboard back (ADR 1020)** | IntelliJ's, VS Code's and Zed's rule; the arrow keys and Vim keys work at once in the panel | scripts and journeys that typed into the editor right after a Show command must press Escape first |
| B. Show without focus (as before), plus a separate Focus command per panel | the editor keeps the keyboard | two commands per panel; the bug as reported |
| C. Focus only from the keyboard, not from clicks | fewer focus changes | clicks and keys behave differently |

## Decision
A.
- **Show Tests and Show Changes** focus the Tests and Changes views. So does a click on
  their navigator icon, and on the Files, Application, Search and Packages icons (their
  Show commands already focused).
- **Toggle Problems** (when it opens Problems), **Show Run Dock**, **Show Test Results**,
  **Show Console**, **Show Calls** and a click on a dock tab focus that panel. The Console
  focuses the output list, the IEx terminal or the empty state. Show Debug and Show
  Terminal already did. Toggle Problems on a shown Problems still closes it and returns
  to the editor.
- **References** keeps the editor's focus: Find References runs while editing, and the
  list is read, not driven.
- The Run dock and Test Results gained focus handles so that the dock's Escape (ADR 1020)
  works there too.
- Journeys: `learn-elixir` drops its click on the Tests view. `failure-cockpit`
  (Show Test Results) and `credo` (Toggle Problems) press Escape before typing in
  the editor.

## How to overrule
In `workspace.rs` and `workspace_lsp.rs`, make the Show handlers set the panel without the
`window.focus` call (`show_bottom`, `focus_nav`).
