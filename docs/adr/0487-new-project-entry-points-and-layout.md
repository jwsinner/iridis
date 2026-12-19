# 0487 — New Project: File menu, welcome screen and palette; a page in the editor area on the design system

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-16, under spec §13.0 · **Tickets:** C-16

## Context
Users look for New Project under File (macOS menu), on the welcome screen and in the
command palette. The page holds a form, a package list, a preview and streamed output,
which needs more room than a 640 px dialog. U-01's rules (ADR 0453) apply: tokens, Title
Case section labels, the primary action last in a footer that never scrolls.

## Alternatives
| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| A. A modal dialog | — | Cramped; the toolchain doctor cannot open over it | Two columns do not fit 640 px |
| B. A multi-step wizard (IntelliJ) | — | More clicks; the preview is on another step | — |
| **C. One page in the editor area (like the toolchain doctor), two columns: settings left (460 px), packages and preview right; footer with the blocker or the Enter hint, Cancel, Create** | Nothing on the open path; the view is built on first use | Everything visible at once, like start.spring.io | Footer per ADR 0453 |

## Decision
- Entry points: `NewProject` action, palette "New Project…" (aliases: create, generate,
  template, mix new, phx.new, phoenix, igniter, initializr, scaffold, app), the welcome
  screen's **New Project…** button next to Open Folder…, and the macOS **File** menu (New
  Project…, Open Folder…).
- Built on `crate::design`: palette roles, `TypeScale`, `space`/`radius`/`icon`/`size`,
  `ui::panel_header`, `ui::section_label` (Template, Project, Options, Toolchain, Packages,
  Preview, Output), `ui::badge` (Igniter installer, Required/Optional, env scope, file
  count, elapsed seconds), `ui::kbd` (the Enter hint), `ui::empty_state` (no search results,
  search error, nothing to preview), `ui::footer` (Cancel, then **Create** last; while
  running only Cancel). `new_project/` passes the token lint with no allowlist entry.
- Keyboard: Enter in Name, Module or Location creates; Escape closes when idle; every
  control is a focusable gpui-kit widget.
- Opening is instant: the view reads nothing on the UI thread; the toolchain, archives and
  `mix help` are read on workers and cached for the session. Measured 52–82 ms to the first
  frame of the page (debug build, Xvfb/llvmpipe, loaded machine; `new_project.open` log).

## Consequences
The page replaces the editor area while open (like the doctor); the open project's tabs
come back on close.
