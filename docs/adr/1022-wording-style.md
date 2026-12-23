# 1022 — One wording style: names of things in Title Case, prose in sentence case, no upper-case view names

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch E, under spec §13.0 · **Tickets:** hardening E · **Related:** design rule 5 (`docs/design/README.md`), ADR 0711

## Context
The screenshots showed three styles side by side:
- upper case in prose: "Open PROCESSES to load", "in the TESTS view";
- lower case: the Keys sheet's "Command palette", About's "window opened";
- mixed case in empty-state titles: "No routes found" next to "Nothing Running".

"Restricted mode" was written three ways. The runtime tabs were upper-case pills
(SUPERVISION, PROCESSES, NODES), the only upper-case tabs in the app.

Conventions:
- **Apple HIG:** title-style capitalisation (Title Case, with short articles,
  conjunctions and prepositions in lower case) for menu items, buttons, tab and window
  titles. Sentence case for descriptions.
- **IntelliJ:** Title Case for actions, menus, tool window and tab names. Sentence case
  for notifications and descriptions.
- **VS Code:** Title Case for command names and view titles. The *Explorer* and
  *Problems* section headers are upper case only by CSS.
- **Zed:** Title Case for commands. Panel headers vary.

## Alternatives

| Option | Developer experience | Risk |
|---|---|---|
| **A. Title Case for names (views, tabs, commands, buttons, dialog and empty-state titles, modes such as Restricted Mode); sentence case for prose, notices and table labels; views named in prose as they appear in the window, never upper case** | one style, matching IntelliJ and Apple | strings that tests or journeys match must move together |
| B. Sentence case everywhere (GNOME, Material) | short rule | every command name, a hundred and more, would change; the palette, menus and demo READMEs too |
| C. Leave it | none | the polish bar (IntelliJ-level) is not met |

## Decision
A. The style guide is the "Wording" section of `docs/design/README.md`. In this batch:
- Runtime tabs: Supervision, Processes and Nodes, with the count as a caption.
- The Keys sheet's names: `humanize` gives Title Case, so it shows "Keys for This View"
  and "Command Palette".
- About's labels start with a capital.
- Empty-state titles are in Title Case.
- "Restricted Mode" is written the same everywhere (status bar, trust dialog, notices).
- Prose names views as they appear: "the Run dock", "Packages", "the Runtime view".

Batch D's TEST RESULTS and TESTS strings are listed as not done in `docs/progress.md`:
journeys match them.

## How to overrule
Change the guide in `docs/design/README.md` and the strings with it.
