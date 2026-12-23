# 1042 — The debugger's side tabs: scroll, keep the selected tab in view, and a menu of all tabs

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch F, under spec §13.0 · **Tickets:** hardening F, U-01, DBG-06 · **Related:** ADR 1021 (the Debug dock's height)

## Context
The Debug view's right column has seven tabs: Variables, Watches, Console, Mailbox,
Callers, History and Breakpoints. At 1280×720 the column is about 330 px wide, and the
strip scrolled sideways with no sign that History and Breakpoints were there. A tab
chosen from elsewhere could also be off screen.

Conventions:
- **IntelliJ:** editor and tool window tabs that do not fit go into a "▾" drop-down at the
  end of the strip, which lists them. Choosing one brings it into view.
- **VS Code:** panel tabs that do not fit collapse into a "…" menu. The editor tab strip
  scrolls, with a "Show Opened Editors" menu.
- **Xcode:** the inspector tabs turn into icons when narrow.
- **Zed:** the tab strip scrolls.

## Alternatives

| Option | Developer experience | Risk |
|---|---|---|
| **A. Keep the scrolling strip; when it overflows, a ▾ button at its end lists all seven tabs (the current one checked); the selected tab scrolls into view** | every tab is one click away and discoverable; labels stay words, which a new user needs | the button appears one frame after the column narrows (it reads the strip's overflow after layout, then asks for one more frame, as ADR 1040's header does) |
| B. Icons with tooltips | fits any width | seven icons for abstract ideas (Callers, History, Mailbox) are hard to tell apart for someone new to the BEAM |
| C. A compact form: smaller text and gaps | no new control | still does not fit at 1024 px, and small text costs readability |
| D. Two rows of tabs | all visible | one more row out of a short dock |

## Decision
A.
- The strip keeps its scrolling. `ScrollHandle::max_offset` read after layout says whether
  it overflows. A change redraws once, with no text measuring.
- The ▾ (`dbg-tab-more`, tooltip "All Debugger Tabs") opens a menu of the seven tabs.
  Choosing one selects it. The strip scrolls the selected tab into view whenever the tab
  changes, from the menu or from anywhere else.

## How to overrule
Remove the `tabs_cut` check and the `dbg-tab-more` button in `DebugPanel::tabs`.
