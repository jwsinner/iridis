# 0832 — The job queue can keep stdout and stderr apart (Credo's JSON, Dialyzer's warnings)

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-22, under spec §13.0 · **Tickets:** C-22 · **Related:** ADRs 0170, 0831

## Context
The queue keeps one interleaved output ring per job (the RUN dock shows it). The tools print:

- **Credo** (`--format json`): the JSON on stdout, after any `Compiling …` lines from Mix;
  warnings and errors on stderr.
- **Dialyxir 1.4**: its progress ("Checking PLT…", "Adding 271 modules to …",
  "Total errors: 1") on stdout, and the warnings in long format on stderr.

Interleaved, a stderr line can land inside the JSON or inside a warning block.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Parse the interleaved ring | no extra copy | fragile: chunk boundaries split lines from the two streams | — | a corrupted result on a busy machine |
| B. `--format json` written to a file (`mix credo … > file` needs a shell) | — | shells are not used for jobs (argument arrays only) | — | — |
| C. `JobRequest::separate_streams(cap)`: per-stream rings next to the interleaved one, read with `JobHandle::stream_output(Stream, since)` | one more copy of the bytes, only for jobs that ask | the dock still shows the interleaved output | — | memory: capped per stream |

## Decision
C.

- Caps: Credo's stdout 16 MiB (a project with thousands of issues prints a few MB);
  Dialyzer 4 MiB per stream. A truncated Credo result is reported as a failure, not
  parsed partly.
- Credo's parser tries each line-start `{` that is followed by `"issues"` within 64 bytes,
  so compile output and stray lines before the JSON are skipped.
- Tested in `jobs/tests.rs` (`separate_streams_keep_stdout_and_stderr_apart`).
