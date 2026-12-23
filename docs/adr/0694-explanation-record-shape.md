# 0694 — The explanation record: keyed on a stable error kind, separate from display, with a list of fixes

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for N-01, under spec §13.0 · **Tickets:** N-01 · **Related:** ADRs 0693, 0695, 0696; O-02 (actionable errors) builds on it

## Context
O-02 will add three things to each recognised error: a suspect location, a confidence
label (certain or likely, with a reason), and previewed fixes. The coordinator asked
that N-01's record leave room for these without a format change.

## Decision
- **`Topic`** is the error kind. `Topic::key()` is a stable string that is never
  renamed once shipped. There are 16 keys:

  | Error | Keys |
  |---|---|
  | Clause and match errors | `function_clause`, `match`, `pin_mismatch`, `case_clause` |
  | Undefined names | `undefined_function`, `undefined_module`, `undefined_struct`, `undefined_variable` |
  | Syntax | `missing_terminator`, `unexpected_end` |
  | Other runtime errors | `key_error`, `protocol_not_implemented`, `arithmetic` |
  | Warnings | `unused_variable` |
  | Tests and Phoenix | `assertion`, `no_route` |

  `Topic::from_key` maps a key back to its topic. A unit test checks that keys are
  unique and round-trip.
- **`Explanation`** has these fields:
  - `topic`
  - `title` (one line)
  - `body` (one paragraph, with Markdown code spans)
  - `example` (`Option<&'static str>`)
  - `docs` (`Vec<Link>`, the guide first)
  - `fixes` (`Vec<Fix>`, best first; today at most one)

  It is computed from the `Report` alone and holds no display text from the message.
  The UI combines the original message and the record (ADR 0696). O-02 can therefore
  key its suspect location and confidence on `topic.key()` (or extend the record with
  new fields), and add more `Fix` entries, without changing what N-01 shows.
- **`Fix`** is `{label, find, replace}`, applied to the reported line (ADR 0695).
  `Fix::locate` and `Fix::apply` keep it a pure function of the line. O-02's previewed
  fixes can be `Fix` values, or a richer type that the list's element type grows into.

## Alternatives considered
- **Strings as keys** (the exception module name). Rejected: compiler diagnostics have
  no module, and one module covers several kinds (`MatchError` is either a pin or a
  plain mismatch).
- **Pre-rendered Markdown in the record.** Rejected: the popover and the cockpit render
  differently, and O-02 would have to parse it.
- **`Option<Fix>`** (the first version). Replaced by a list at the coordinator's request.
