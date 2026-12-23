# 0791 — The text recogniser: Logger headers, strong starts and continuation rules

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for O-01, under spec §13.0 · **Tickets:** O-01 · **Related:** ADR 0790

## Context
Plain runs, pasted text and job output have no structure besides the text. Elixir's
Logger prints `HH:MM:SS.mmm [meta] [level] message`; exceptions, compile diagnostics
(box format), "== Compilation error in file ==", ExUnit failures and SASL reports each
have a recognisable first line; their bodies are indented or follow fixed keys.

## Decision
- A per-line state machine (`model::Mode`: Blank, Text, Log, LogReport, Exception, Compile,
  CompileBlock, Test). A Logger header always starts an entry. Other lines continue the
  open entry unless they are a *strong start* (`** (Exc)`, `warning:`/`error:`,
  `== Compilation error`, `  N) test`, `Compiling N files`), except inside a compile box
  (indented lines) and an ExUnit failure (indent ≥ 5), whose bodies contain such lines.
- Blank lines always continue the open entry (they are part of multi-line messages); a
  run of blank lines between entries is its own `Blank` entry, never drawn.
- Recognised facts are stored as offsets into the entry's lines (`ErrorInfo`,
  `CrashInfo`, `QueryInfo`, `RequestInfo`, `CompileInfo`), not as copied text.

## Alternatives considered
- **Regexes per kind over the whole buffer.** Rejected: re-scans, and no good answer for
  where an entry ends.
- **Indentation only.** Rejected: Logger message bodies are not indented (crash reports
  print `Last message:` and `State:` at column 0).

## Why
It matched every recording on Elixir 1.19.7 and 1.20.5 at ~0.5 µs per line (bench
`flood`), and the bodies it must not split were found by the corpus tests.
