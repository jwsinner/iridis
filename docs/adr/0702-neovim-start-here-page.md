# 0702 — "Neovim user? Start here" lives in docs/alpha/neovim.md and is true on the day it merges

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for N-01, under spec §13.0 · **Tickets:** N-01 · **Related:** V-01 (Vim mode), V-02 (Neovim import)

## Context
The alpha tester uses Neovim. The ticket asks for a "Neovim user? Start here" docs page,
reviewed by the founder.

## Decision
- **Where.** The page is `docs/alpha/neovim.md`, beside the other alpha documents.
- **What it covers.** It maps Neovim habits to Iridis:
  - Telescope to Quick Open, Go to Symbol and Find in Project;
  - LSP actions (`gd`, `gr`, `K`, `[d`, rename, code actions);
  - the file tree;
  - the terminal;
  - the space leader;
  - where to look things up (`?`, the palette).
- **Unmerged work is marked.** Keys only Vim mode provides are marked "coming with Vim
  mode (V-01)". Importing an `init.lua` is marked "coming with the Neovim import
  (V-02)". Everything else is checked against the default keymap on this branch.
- **Review.** The founder reviews the page before it is linked from the release notes.

## Alternatives considered
- **An in-app page.** Rejected for the alpha: the docs folder is where testers look, and
  the in-app help is the keys sheet (ADR 0700).
