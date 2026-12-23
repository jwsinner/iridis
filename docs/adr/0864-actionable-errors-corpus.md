# 0864 — The actionable-errors corpus: real output on two Elixirs, accuracy, and the fix check

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for O-02, under spec §13.0 · **Tickets:** O-02 · **Related:** ADRs 0807 (O-01's corpus), 0850, 0854, 0856, 0859

## Context
O-02 requires at least 25 real cases from the phoenix and learning fixtures, on Elixir
1.19.7 and 1.20.5. Every applied fix must compile or make the test pass. "Likely" suspects
must be right at least 80 % of the time, and the misses must be listed. The corpus has to
be committed redacted.

## Decision
- **`crates/ide-suspect/tests/corpus/`** holds 33 cases:
  - 24 on `fixtures/library` (SampleBank, the learning fixture), each adding whole files
    under `lib/sample_bank/o02/` or `test/o02/`;
  - 9 on `fixtures/phoenix`, reusing O-01's recordings and overlay.
- Each case is one `case.txt` with these keys:
  - `base`;
  - `run` (what produced the output);
  - `select` (`first-error` or `contains:`);
  - `expect.kind` (N-01's topic);
  - `expect.suspect` (`file:line`);
  - `expect.label` (certain or likely);
  - `expect.fix` (a title that must be offered);
  - `check` (`compile` or `test`).
- **`capture.sh <1.19.7|1.20.5>`** runs each library case in a scratch copy, with stdout and
  stderr piped (not a TTY) and `HEX_OFFLINE=1`.
  - It saves `elixir-<version>.log`, redacted: the scratch dir becomes `/w`, `$HOME` becomes
    `~`, and the host and user names become placeholders.
  - The committed logs contain no personal paths.
- **`corpus` (ungated)** analyses all 66 recordings. Every certain suspect must be exact,
  likely ones must be right in at least 80 % of cases, and the expected fix must be
  offered. Applying every fix and then undoing it must give back the original bytes. It
  prints the table.
- **`fixes_compile_or_pass` (gated, `IRIDIS_ELIXIR_TESTS=1 --ignored`)** applies each library
  case's expected fix (`expect.fix`, when it is an edit) in a scratch copy, then runs
  `mix compile --warnings-as-errors` or the failing test with Elixir 1.20.5.

## Results (2026-12-23)

| Measure | Result |
|---|---|
| Cases / recordings | 33 / 66 (24 library, 9 phoenix; each on 1.19.7 and 1.20.5) |
| Certain suspects right | 50 / 50 |
| Likely suspects right | 16 / 16 (8 cases × 2 versions) |
| Expected fix offered | 66 / 66 |
| Apply then undo gives the original bytes | 66 / 66 |
| Fixes applied with Elixir 1.20.5 that compile or pass | 22 / 22 |

- **The likely cases:**
  - `missing_end_def`, `missing_end_if`, `missing_end_module`;
  - `missing_paren`;
  - `unexpected_end`;
  - `phx_compile_cascade`;
  - `phx_genserver_function_clause` (a Logger crash, with no blame);
  - `protocol_nil`.
- **Misses: none in this corpus.** This number is in-sample: the agent who wrote the
  heuristics also wrote the cases, so it is an upper bound. The cases follow how the
  errors are usually made, for example deleting one `end` from a well-indented file. They
  cannot show:
  - mis-indented code, where the block scanner's indentation rule (ADR 0853) is weaker;
  - a missing `end` several blocks above the one that is reported;
  - several errors at once.

  The alpha should add the cases it meets.
- **Cases with a suspect but no edit fix** (`-` in the table):
  - `genserver_match_error` and `phx_genserver_match`: the value is shown against the
    pattern, and there is no rewrite because the value is not an `{:error, _}` tuple;
  - `phx_undefined_variable` has no "did you mean" candidate.
- **The 11 remaining recordings' fixes aren't applied by the gated test:**
  - 9 are phoenix cases, whose base would need the phoenix deps compiled offline;
  - 2 are library cases without an edit fix.

  Their edits are still checked for apply and undo.

## Alternatives considered
- **Synthetic messages written by hand.** Rejected: O-01 showed that real output differs
  in small ways that matter, such as `│` gutters, the `(for "do" starting at line …)` suffix
  on 1.19 only, and Logger's metadata.
- **Capturing from a TTY.** Rejected: ExUnit's and IEx's marks become colours. The TTY
  case is tested separately as `Evidence::BlameUnmarked` (ADR 0857).

## Consequences
- A change to the analysis that breaks a case fails `cargo test -p ide-suspect`, with no
  Elixir needed.
- New Elixir versions need `capture.sh <version>` and a new `VERSIONS` entry.
