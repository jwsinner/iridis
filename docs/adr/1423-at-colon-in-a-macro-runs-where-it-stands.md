# 1423 — `@:` in a macro or after `<C-o>` runs where it stands in the keys

**Status:** accepted
**Date:** 2026-12-25 · **Decided by:** implementing agent for hardening batch AO, under spec §13.0 · **Tickets:** hardening AO (review of batch AL, `@:` ordering) · **Related:** ADRs 1130, 1393

## Context
`@:` repeats the last command line. The engine put its keys at the end of the queue, so in
a macro (`qa@:xq`) or after `<C-o>@a` they ran after the macro's keys that follow it. On
main (`vim::tests::hao::at_colon_in_a_macro_runs_where_it_stands`, 8 of 8 runs): after
`:d<CR>`, `qa@:xq` on `a\nb\nc\n5e\n6f`, then `j@a` gave `c\n¦5e\n6f` (Vim: `c\n¦e\n6f`:
the line deleted, then `x`).

## Research
- `:help @:`: "Repeat last command-line [count] times", at that point of the keys.
- Vim 9.1 (tmux) for both cases of the test.

## Decision
`@:` puts its keys at the front of the queue, after `<C-o>`'s end marker when `<C-o>` is
pending (`queue_ctrl_o_end`), so they run before the keys that follow it, as a register's
keys do (ADR 1130). A count repeats them in order (`repeat_n`). The cost is the same as
before: the keys are inserted once.

## Consequences
- **Tests:** the test above (a macro, and `<C-o>@a` with a macro that uses `@:`), native and
  engine typing, LF and CRLF; the random-keys test types `@:` and `qa@:xq`.
