# 0781 — Opening a file: show it where it is visible, else in the focused group

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for B-08, under spec §13.0 · **Tickets:** B-08 · **Related:** ADRs 0771, 0775

## Context
Go to definition, test failures and debugger stops must open in the focused group, unless
the file is already visible in another one. All of them go through `Editors::open` /
`jump_to`, which ended in `activate(ix)`.

## Decision
`activate(ix)` is now "reveal": if a group's active tab shows the file (the focused group
first), focus that group; otherwise show it in the focused group, as its existing tab or a
new one (the owner when no group has the file, else a mirror). A file open in a hidden tab
of another group gets a view in the focused group rather than stealing focus to that group.

## Reasoning
This is VS Code's `revealIfVisible` and IntelliJ's behaviour; one rule for every caller.
