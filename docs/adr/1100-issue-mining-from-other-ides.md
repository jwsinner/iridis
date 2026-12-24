# 1100 — Mine other IDEs' issue trackers for bug classes, and test against them

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** lead, at the founder's suggestion · **Tickets:** hardening H–L · **Related:** ADRs 0711, 1070–1099

## Context
Iridis is about 211k lines of product code. VS Code, IntelliJ and Zed carry years of fixes for failures that Iridis hasn't met yet: odd file systems, keyboard layouts, half-written files, servers that hang. Their public trackers record those failures with root causes. The founder asked to go over them and write tests, so that Iridis doesn't ship the same bugs to the alpha testers.

## Decision
- **Research first, then fix.** Three read-only research passes cover:
  - VS Code with ElixirLS and Expert;
  - Zed with VSCodeVim;
  - JetBrains YouTrack with intellij-elixir.

  Each pass groups issues into bug classes, judges Iridis's exposure from its code and probes, and proposes a test. The catalogues are in `docs/testing/issue-mining/`.
- **Rules for the research:**
  - GitHub and YouTrack are read with GET only. Nothing is posted, commented on or reacted to.
  - Summaries are in our own words, with links.
  - Zed is GPL, so its issue text is read but never its source, diffs or PRs. No code is copied from any project.
- **Rules for the fixes:**
  - Each class a batch takes gets a test that fails on main, then the fix.
  - Classes judged Immune or Covered need the evidence.
  - Batches are grouped by code area, so parallel work doesn't collide, and ordered by severity (data loss, crash, hang, wrong result, annoyance) times likelihood for 5–10 testers.
- **Platform-only classes go to the founder** as a check list, since Linux is the only platform the lead can run.
- **Deletes go to the system trash, with Undo** (founder, 2026-12-24). This is the one feature-sized change, in batch J.

## Alternatives considered
- **Write tests from our own imagination only.** It misses the failures real users found; the first pass alone found three ways to lose a saved file, which the existing tests didn't cover. Rejected.
- **Wait for the alpha testers to find them.** That costs the testers' trust, and data-loss bugs can't be taken back. Rejected.
- **One big batch.** The classes touch the save path, the LSP client, the file tree, the editor and Mix; one agent would serialise them and parallel agents would collide. Rejected in favour of batches by area.
- **Port fixes from the other projects.** That breaks the licence rules for Zed, and copying code is a bad trade for MIT and Apache projects too. Rejected.

## Consequences
- Five batches (H–L) and a founder check list. Status is kept in `docs/testing/issue-mining/README.md`.
- The catalogues are a reference for later tickets too, for example Erlang and Gleam support (L-tickets) and the AI integrations.
