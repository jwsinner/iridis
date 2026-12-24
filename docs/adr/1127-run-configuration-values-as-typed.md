# 1127 — Run configuration variables reach the program exactly as typed

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch L, under spec §13.0 · **Tickets:** hardening L (JB-22, IEX-18) · **Related:** ADR 0414

## Context
JetBrains users report variable values cut at `=` or `;`, quotes dropped, and `$VAR`
expanded or not depending on the dialog (JB-22). The audit found Iridis already keeps
values as typed: a separate name and value field per row, the value untrimmed, stored
in JSON and set on the spawn as an argument-vector environment (no shell). That rule was
not written down or tested.

## Decision
Values are literal. `=`, `;`, newlines, quotes, JSON, spaces at either end, non-ASCII and
the empty value are kept. `$NAME`, `${NAME}` and `%NAME%` are **not** expanded: the program
gets the text, as `env NAME=value program` would give it. Secrets take this session's
value. A name with `=` or whitespace is refused in the dialog. Mix tasks that ask a
question (IEX-18) get end-of-file on stdin, so the job ends and shows Mix's question with its
own non-interactive advice ("use mix local.hex --force").

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Literal values** | Free | What you type is what runs | — | A user expecting `$PATH` expansion writes the full value |
| B. Expand `$NAME` from the IDE's environment | Free | IntelliJ-style | — | Differs by launch (Dock vs terminal); a value with `$` can't be written without escapes |
| C. Run through a shell | A shell per run | Shell rules | — | Quoting bugs on every OS |

## Tests
`crates/ide-mix/src/run_config.rs::tests::environment_values_survive_save_load_and_spawn`
(save, load, spawn `env -0`) and `crates/ide-mix/src/jobs/tests.rs::a_prompting_task_ends_at_once_with_the_question_shown`.
Both pass on main: the classes are Immune; the tests keep them so.
