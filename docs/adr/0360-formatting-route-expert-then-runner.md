# 0360 — Formatting route: Expert first, an IDE-owned `mix format` runner as fallback, hedged after 1 s

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-07, under spec §13.0 · **Tickets:** C-07 (Formatting), spec ED-05

## Context
C-07: "Expert formatting by default; `mix format -` fallback with stdin filename (picks the
right `.formatter.exs` in umbrella subdirectories and with `import_deps`/plugins); failure
leaves the buffer unchanged." Formatting runs project code (`.formatter.exs`, plugins), so it
is trusted-only (G9).

What was checked, on this machine (Elixir 1.19.7 and 1.20.5, OTP 27/28/29; Expert 0.2.6):

- **Expert** advertises `documentFormattingProvider` but **not** range formatting. Its
  `Engine.CodeMod.Format` (read from the release) calls
  `Mix.Tasks.Format.formatter_for_file/2` with a plugin loader that silently **drops
  plugins that are not loaded**, caches `.formatter.exs` for 10 s, and answers whole-line
  edits from `List.myers_difference/2` on lines. A file that does not parse, or a request
  before its engine is up, gets `null`. Timings (umbrella fixture): small file p50
  0.8–1.65 ms warm, max ~3.5 ms; first answer 2.9–3.6 s after Expert starts; the 10k-line
  fixture with a third of its lines to fix 5.6–7.4 s, with 5 lines to fix 190–250 ms.
- **`mix format -`**: `--stdin-filename` (absolute paths work) picks the right formatter in
  umbrella subdirectories (`apps/notify` line length 100 vs `apps/ledger` 98, checked).
  But on Elixir 1.18/1.19 the task's plugin loader runs `loadpaths` and then **`mix
  compile`** when a plugin is not loaded (formatting would compile the project, and
  contend for the build lock with the IDE's own compile); `--no-compile` exists
  only from 1.20 (1.19 rejects it), and even then Mix starts the project's listeners (the
  phoenix fixture crashed: "Phoenix.CodeReloader was given as a child … does not exist"
  before `deps.compile`). It writes `_build/dev/.mix/cached_dot_formatter`. A missing
  `import_deps` dependency fails with "Unknown dependency :ecto given to :import_deps";
  a syntax error with "mix format failed for stdin" + `** (TokenMissingError)`.

## Decision
1. **Route.** Ask Expert when its session is ready, it advertises formatting and it holds
   the buffer's current version; else run the fallback. Expert answering `null` or an error
   starts the fallback (explicit command). On save, `null` from an engine that has
   formatted before in this session is reported at once ("does it parse? see Problems")
   rather than booting the fallback only to get the same syntax error.
2. **Hedge.** If Expert has not answered within **1 s** the fallback starts too; the first
   text wins and the other is dropped (the Expert request is cancelled by dropping its
   receiver, ADR 0080; a late runner answer goes nowhere). Measured: on the 10k-line file
   the runner (1.3–2.9 s in the app, the machine loaded by other builds) beat Expert (5.6–7.4 s) every time; on small files Expert answers
   in ~1 ms and the runner never starts.
3. **Fallback = an IDE-owned runner script**, not `mix format -`:
   `crates/ide-mix/elixir/format.exs`, installed content-addressed into the cache dir and
   run as `elixir -r <script> -e 'IridisFormat.main(System.argv())' <file> <out.json>` in
   the outermost Mix project between the folder root and the file, buffer on stdin, through
   the `TrustedProject` token (ide-proc, normal priority, no queueing behind compiles).
   It calls `Mix.Project.in_project` + `Mix.Tasks.Format.formatter_for_file(file,
   plugin_loader: …)` where the loader runs `loadpaths --no-compile --no-listeners
   --no-deps-check` and **refuses** if a plugin is still not loaded. The result (text, or a
   typed error: syntax with line/column, missing dependency, plugin not compiled, no
   project, other) is written as JSON to a file, so stdout noise from `.formatter.exs` or
   plugins cannot corrupt it. Same behaviour on 1.19 and 1.20.
4. **Never compile, never cache semantics.** Formatting never compiles: a plugin from a
   dependency that is not compiled gives "Formatter plugin X is not compiled: run Mix:
   Compile (formatting never compiles)". Nothing about `.formatter.exs` is cached by the
   IDE (Expert caches 10 s itself; the runner reads it every time, ~0.35 s total).
5. **Timeouts.** Explicit format: the runner is stopped after 20 s. Format on save: the
   whole format has 5 s, then the file is saved as is (ADR 0362). Expert requests are
   cancelled when superseded (one format per document in flight) or on buffer change
   (`Stale`).
6. **Output.** A failure leaves the buffer unchanged and keeps the full stderr/message for
   "Show Formatter Output" (ADR 0363).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| **A. Expert first, runner fallback, 1 s hedge (chosen)** | ~1 ms warm on normal files; big files bounded by the runner (~1.5 s) | Works before Expert is up, when it gives up, with plugins | One code path for the edit |
| B. Expert only | 3 s+ after open, 6–7 s on big files | Nothing before Expert is ready; plugins silently skipped | — |
| C. `mix format -` as fallback | Same as A for 1.20 | Compiles the project on 1.18/1.19 when plugins aren't loaded; listeners crash on 1.20; output parsing from stderr | — |
| D. Always the runner | ~0.35 s per format | Simple, always the project's formatter | Slower than Expert's ~1 ms |
| E. Hedge immediately (race both) | Wastes a BEAM boot per format | — | — |

## Consequences
- Expert and the runner must agree: the gated test `crates/ide-lsp/tests/format.rs` checks
  they produce the same text on the umbrella fixture and on the 10k-line file.
- Expert's plugin caveat stays: with a plugin that is not loaded, Expert formats without it.
  The runner refuses instead. When this matters (a HEEx plugin before deps are compiled),
  the explicit command reports nothing wrong if Expert answers; documented in the crate
  README.
- `IridisFormat` relies on `Mix.Tasks.Format.formatter_for_file/2` (public since 1.13).

## How to overrule
Change `HEDGE` / `ON_SAVE_DEADLINE` in `crates/ide-ui/src/workspace_format.rs`, or make the
route always use one side in `start_format`.
