# 0857 — The clause comparison: Elixir's blame first, marks kept, colours noticed

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for O-02, under spec §13.0 · **Tickets:** O-02 · **Related:** ADRs 0856, 0858, 0862

## Context
A FunctionClauseError should show each clause head against the arguments with the
failing argument or guard highlighted. ExUnit and IEx print Elixir's blame ("Attempted
function clauses"), marking each failing part `-like this-` when colours are off and in
red when they are on. A GenServer crash or a request error printed by Logger has no
blame, only the arguments in the first frame.

## Decision
- **Blame** (`clause::parse_blame`): the arguments (`# 1` blocks), the heads with the
  marked ranges, "showing n out of m". Each mark is mapped to an argument (by
  `split_args`) or the guard, then onto the head in the source (`clause::heads`, by
  clause order), so the card highlights the source's own text. Evidence: blame, certain.
- **Blame without any mark** means the marks were colours that the text lost (a terminal
  running ExUnit or IEx). Every clause failed somewhere, so "no mark" cannot be "matched":
  the clauses are shown as not compared (`Evidence::BlameUnmarked`, likely, "Elixir's marks
  of the failing parts were colours, lost in this text"), and the helper is asked when
  the app runs (ADR 0858). The bug this prevents was seen in the first screenshots: both
  clauses read "matches".
- **Iridis's ExUnit formatter** keeps the marks: its plain formatter callback now returns
  `-…-` for `:blame_diff`, as ExUnit's CLI formatter does without colours, so TEST
  RESULTS always has the evidence.
- **No blame** (Logger): the arguments from the first frame and a CLAUSE_MATCH request
  to the helper, shown when it answers (ADR 0858).

## Alternatives considered
- **Read the terminal's cell colours** to recover the red parts. Rejected for now: it
  needs a coloured text export from `ide-term`, a hot crate; Go to Suspect from TEST
  RESULTS has the marks.
