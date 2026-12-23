# 1000 — Runtime values are masked wherever Iridis shows or copies them; "Use Actual Value as Expected" is withheld for a value with a secret

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch D, under spec §13.0 · **Tickets:** O-02, O-01, D-01, F-03a · **Related:** ADRs 0624 (redaction canaries), the debugger's variable masking (`helper/src/iridis_dbg_vars.erl`), `ide_output::mask`

## Context
A test that calls a function with `%{user: "ada", password: "…"}` that matches none of
its clauses fails with a FunctionClauseError. The suspect card (O-02) showed the
arguments in full in its clause comparison, and TEST RESULTS showed them in the failure
message. The debugger and the runtime inspector already mask a value by its name
(`password`, `token`, `secret`, `api_key`, …), and the O-01 readable view masks values in
its rows. The card and TEST RESULTS were built straight from ExUnit's text, without that
rule.

The audit (below) also found an O-01 leak: a crash's headline (`** (MatchError) no match
of right hand side value: %{password: …}`) and its N-01 explanation ("Here it was `…`")
were shown unmasked, although the rows under them were masked.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Mask at each view's model, where a runtime value becomes something shown: the card's `Shown`, the TEST RESULTS `FailureView`, O-01's headline and explanation. The analysis keeps the raw text** | one `mask_text` pass per shown string, when a view is built (microseconds) | the suspect and its fix still see the real value; one function per view, unit-tested | the masked value reads `password: **masked**`, as in the debugger | a new view must remember to call it: covered by the journeys' canary checks |
| B. Mask ExUnit's output once, as it is parsed (`ide-exunit`) | the same | the suspect (O-02) would compare masked values with clause heads and "Use Actual Value as Expected" would write the mask into the test | — | changes batch C's crate |
| C. Mask only values whose name is secret in the clause head | — | — | — | misses a secret passed in a map with a neutral parameter name, the case reported |

For "Use Actual Value as Expected" (an assertion's left side written into the test as
the new expected value) when that value has a secret-named field:

| Option | Developer experience | Risk |
|---|---|---|
| **A. Not offered; a note says why** | the user edits the test by hand | none |
| B. Write the real value | one click | puts the secret into a test file, which is committed, and shows it in the fix preview |
| C. Write the masked placeholder | — | the test then expects `"**masked**"` and fails, and it hides what was wrong |

## Decision
A and A.

- `ide_output::mask::mask_text` is the one rule (secret words in `name: v`, `"name" => v`,
  `name=v`, URL passwords). It is idempotent, so a view can mask text that was masked
  already.
- `ClauseReport::masked` (`ide-suspect`): each shown argument is masked by that rule, and
  an argument is masked whole when any clause head names its parameter with a secret word
  (`def unlock(password)`), as the debugger masks a variable by its name. The clause heads
  are the program's source and are left as written.
- `Shown::masked` (`ide-ui/src/suspect/card.rs`): title, message, clause comparison,
  mismatch (both sides), notes and explanation. `SuspectCard::new` and `set` call it.
- `exunit_ui::failure::masked`: every TEST RESULTS failure's message, assertion (message,
  expression, context, left, right; the diff is recomputed when a side changed),
  formatted text, captured logs, console text and tag values. Both places that build a
  `FailureView` call it.
- O-01 (`ide-output/src/display.rs`): the crash headline and the explanation's title and
  body (`mask_explanation`).
- `assertion::holds_secret`: "Use Actual Value as Expected" is not offered for a value
  with a secret-named field (or one masked already); the card's note says why
  (`SECRET_NOTE`).
- CLAUSE_MATCH (`iridis_helper_clause.erl`) returns only true, false or unknown for each
  argument, and its error texts are fixed strings. It never returns a value, so no helper
  change was needed.

## Audit of display, log, export and clipboard paths
- **Masked now:** the suspect card (clause comparison, value against pattern, mismatch,
  notes, recompile notice); TEST RESULTS (failure messages, assertion sides and diff,
  formatted text, logs, console, tags); the O-01 crash headline and explanations.
- **Masked already:** O-01 readable rows, frames and terms, and its Copy; the O-01
  exception headline; the RUN dock (it shows the readable view); the runtime inspector's
  copy (terms masked by the helper); the debugger's variables and C-20's evaluation
  (helper masks); Export Diagnostics (`ide-diag`'s redactor writes `<redacted>`).
- **No runtime value:** the suspect's fixes (the stub clause is built from shapes and
  atoms only); TEST RESULTS "Copy reproduction" and the dock's copy (a command); suspect
  logging (timings only); Learn Elixir's failure notes (built from the masked
  `FailureView`); the other clipboard writes (diff ids and patches, paths, the terminal's
  selection, generator commands, Vim yank, the editor), which copy the user's own text.
- **Unmasked by design:** O-01's Raw view and "Copy All Raw", the program's own output
  shown as the terminal shows it (the same as running `mix test` in a terminal). The
  readable view is the default.

## Consequences
- Tests: `shown_arguments_are_masked_like_the_debugger_masks_them`,
  `a_value_with_a_secret_is_not_written_into_the_test` (ide-suspect);
  `crash_reasons_and_arguments_are_masked` (ide-output corpus; it fails without the
  display fix); `every_reported_value_is_masked` (ide-ui); the corpus case
  `function_clause_secret` (captured on Elixir 1.20.5 and 1.19.7) with `expect.secret`:
  the raw arguments hold the secret, the masked ones and every fix do not.
- The `go-to-suspect` journey runs a FunctionClauseError test whose `password:` is a
  canary. It requires `**masked**` in the card's arguments and in TEST RESULTS, and fails
  if the canary appears in any shown text. The journey probe now reports TEST RESULTS
  (`test_results`) for the canary scan of every journey.
- A user who needs the raw value can use O-01's Raw view or the terminal.

## How to overrule
Remove the `masked` calls in `SuspectCard::new`/`set` and around `FailureView::build`,
and the `holds_secret` check in `assertion::analyze`. The journeys' canary checks then
fail.
