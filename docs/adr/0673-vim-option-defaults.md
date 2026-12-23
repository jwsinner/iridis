# 0673 — Vim options default to LazyVim's: ignorecase, smartcase, hlsearch, incsearch, wrapscan, shiftwidth 2, clipboard=unnamedplus, timeoutlen 300, Y = y$

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for V-01, under spec §13.0 · **Tickets:** V-01 · **Related:** ADRs 0674, 0678

## Context
The alpha tester uses Neovim; LazyVim is the most common Neovim distribution and the
ticket names its defaults for the leader. Vim's own defaults (`noignorecase`,
`clipboard=`, `timeoutlen=1000`) surprise a Neovim user.

## Decision
`Options::default()`: `ignorecase`, `smartcase`, `hlsearch`, `incsearch`, `wrapscan`,
`shiftwidth=2` (Elixir style), `clipboard=unnamedplus`, `timeoutlen=300`, and `Y` yanks to
the line end (Neovim's default). `:set` (with `no…`, `inv…`, `…!`, `…?`, `…=N`) changes
them for the session. There is no vimrc (out of scope).

## Alternatives considered
- **Vim's defaults.** Rejected: the users who want Vim mode in an IDE mostly come from
  Neovim.
- **Settings keys for each option.** Deferred: one more format to support before anyone
  asked; `:set` covers the session.

## Consequences
- `/foo` is case-insensitive unless it has a capital letter.
- Every yank and delete also writes the system clipboard (ADR 0674).
