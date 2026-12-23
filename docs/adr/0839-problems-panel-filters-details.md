# 0839 — Problems panel: source chips, a Credo filter menu, Run/Cancel with status, and a details pane

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-22, under spec §13.0 · **Tickets:** C-22 · **Related:** ADRs 0242, 0835, 0837

## Context
The panel was a flat list grouped by file. C-22 adds two producers, filters by category and
priority, the check's explanation, Dialyzer's note, and Run/Cancel with progress. The
polish bar is IntelliJ's and Xcode's issue navigators.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Explanations inline under each row | taller rows, no `uniform_list` | long docs push the list apart | cluttered | — |
| B. Toolbar plus a details pane on the right for the selected entry | the list stays a `uniform_list` of fixed-height rows; the pane renders one entry's Markdown | the full message, docs, fix and link at a glance; the row click still opens the file | like IntelliJ's problem description pane | narrow docks: the pane is 400 px wide and closable |
| C. A separate "Credo" panel | — | two places to look | — | — |

## Decision
B.

- **Toolbar:**
  - Source chips "Expert n", "Credo n", "Dialyzer n" (toggle buttons; a chip shows when
    the tool is available or has entries).
  - A "Credo Filter" menu with checkable categories and priorities, each with its count,
    and "Show Every Category and Priority". The menu label shows how many are selected.
    An empty selection means all. The filters apply to Credo entries only.
  - At the right, each available tool's status ("Credo: checking the saved file…",
    "Dialyzer: Building PLT 2 of 3 · Elixir · 271 modules", "Credo: 1 issue in the saved
    file · 0.5 s") with a spinner while it runs, and its Run or Cancel button. Run is
    disabled with the reason in an untrusted folder.
- **Info row:** while Dialyzer entries are shown, a row with Dialyzer's note (ADR 0833).
- **Rows:** severity icon and word, first line of the message, the check's short name,
  the source and the position. A click selects the row and opens the file there.
- **Details pane:**
  - severity, the check's name, category and priority badges, file and line;
  - the whole message (Dialyzer's in a monospaced block);
  - the first fix as a button with its key (Alt+Enter);
  - "From the Check's Documentation" with the explanation as Markdown;
  - Dialyzer's note and an "Open on HexDocs" link.
- Filters are per window and not persisted (they are quick filters).
