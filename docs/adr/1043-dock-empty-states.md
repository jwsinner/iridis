# 1043 — Dock panels' empty states are centred, with the next action and its key

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch F, under spec §13.0 · **Tickets:** hardening F, U-01 · **Related:** ADRs 0453 (the shell), 0763 (fitted empty states), 1041 (Restricted Mode)

## Context
Debug's idle state is a centred icon, a title, one line of help and a button. The other
dock panels put one line of muted text in the top-left corner: Run ("No runs yet. Run
tests from…", wrapped in a 300 px list column), Console, Problems and References. Test
Results said "0 failing tests" before any run, over "Select a test in the Tests view…".
Changes said "No changes" in its header and "The working tree matches HEAD." under it,
which mean the same.

Conventions:
- **Xcode:** empty navigators and the debug area show a centred grey title ("No
  Issues", "No Debug Session").
- **IntelliJ:** empty tool windows centre a short text with action links and their
  shortcuts ("Nothing to show", "Run tests with Ctrl+Shift+F10").
- **VS Code:** empty views centre a message, often with a button ("Open Folder") or a link
  with the key.

## Alternatives

| Option | Developer experience | Risk |
|---|---|---|
| **A. One centred empty state for dock panels (`ui::dock_empty_state`): icon, Title Case title, one or two lines of help naming the key where there is one, and the next action as a button** | the same shape as Debug's; the next step is a click away | must fit the 220 px dock: padding 16 px, one short body |
| B. Centre the existing text only | small change | no next action |
| C. Hide empty tabs | fewer tabs | tabs that come and go are harder to learn |

## Decision
A.
- **Run:** "Nothing Has Run Yet", with the Command Palette's key and a Run All Tests
  button (Trust Folder… in Restricted Mode, disabled with the reason when tests cannot
  run). It replaces the whole dock, not just its 300 px list column.
- **Test Results** before any run: "No Test Results Yet" and the same button. After a
  run, the header says "No failing tests" (it said "0 failing tests"), and with nothing
  selected the body is a centred "No Test Selected".
- **Console:** "Nothing Running" (the Runtime view's title) with a Run the App button and the Command Palette's key
  for Run in IEx and Run Plain; while starting, "Starting the App".
- **Problems:** "No Problems" (with Run Credo when Credo is available), "Every Problem Is
  Hidden" when filters hide them, or "Problems Are Not Available" with the reason.
- **References:** "No References Yet" or "No References Found", with Find References' key.
- **Changes:** the header shows the counts only when there are changes; the empty list is a
  centred "No Changes". Its help says the working tree matches HEAD, and that edits show
  here to stage and commit.
- Keys are written with `actions::shortcut_label`, so macOS shows ⌘ and ⇧.

## How to overrule
Use `ui::empty_state` or plain text in the panels above. `dock_empty_state` is in
`design/ui.rs`.
