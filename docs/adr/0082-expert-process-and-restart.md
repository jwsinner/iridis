# 0082 — Running Expert: the doctor's toolchain via PATH, no login shell, restart with backoff

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for A-09, under spec §13.0 (lead agent reviews) · **Tickets:** A-09 (used by C-01, C-04, C-05, C-08, G7)

## Context
Expert must run only in trusted projects (spec §9.2), through `ide-proc` (ADR 0011), with
the project's toolchain as `ide-mix::resolve` found it (MX-02: never substitute another
runtime silently). Expert builds and runs its engine with the project's Elixir/OTP. A crashed
Expert must restart (UX-02, G7) without leaving processes behind and without unbounded
restart loops. Choices: how Expert is told which Elixir/OTP to use, how settings are sent,
the crash/restart policy and what happens to in-flight requests and open documents.

## Research
- **Expert 0.2.6 source** (`apps/expert/lib/expert/port.ex`): to find `elixir`/`erl` it
  uses, in order, the `elixirExecutablePath`/`erlangExecutablePath` settings, else a `PATH`.
  On Unix that `PATH` comes from running **`$SHELL -i -l -c 'cd <root> && printf $PATH'`**
  (interactive login shell in the project), unless `SHELL` is unset or missing, in which case
  it uses its own `PATH` minus the release root. On Windows it always uses its `PATH`. The
  environment of the engine is built from that `PATH` either way.
- **Settings** arrive only through `workspace/didChangeConfiguration` (`settings` map;
  `Expert.Configuration.on_change`); `initializationOptions` are ignored. The engine is
  started from the `initialized` handler; a later change of either executable path makes
  Expert **restart every project engine** (`State.apply_configuration_side_effects`).
- **Observed** (library fixture, this machine): with `SHELL` removed and the toolchain's
  bin directories first on `PATH`, Expert logs `Found elixir executable at
  ~/.local/iridis-toolchains/elixir-1.20.5-otp-29/bin/elixir` and `Found erl executable at
  …/otp-29.2/bin/erl`; it builds the engine under `~/.cache/expert/0.2.6/elixir-1.20.5-erts-17.1.3`.
- **Process tree** (Linux): root `beam.smp` (manager) → `erl_child_setup` → `bash` (the
  project's `elixir` script) → `beam.smp` (engine) → `erl_child_setup` → `inet_gethost`. All in
  the owned process group. Killing the root with SIGKILL closes our stdout pipe at once; the
  engine is left orphaned in the group until the session kills the group.
- **Exit**: after `shutdown`, Expert halts 50 ms after `exit`; measured `exit` → end of
  output ≈ 70 ms.
- Expert writes into the project: `.expert/` (build, indexes, log) and, with its default
  `autoFetchDependencies`, runs `mix deps.get` (creating `deps/` and `mix.lock`) when the
  project's deps are missing.
- **Memory**: Expert process group RSS after the first definition on the library fixture was
  165-175 MiB on all four local cells, OTP 27 included (Expert's documented OTP 27 memory
  caveat was not reproduced here).

## Alternatives

### D1. Selecting the toolchain

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Expert's env = the toolchain's env (`PATH` with resolved bin dirs first, version-manager variables); `SHELL` removed (Unix)** | No interactive login shell per engine start (100 ms–seconds with heavy rc files) | Expert runs exactly what the doctor showed; deterministic in CI and GUI launches | — | Variables only a login shell would set are not seen by Expert (the IDE's own env + the toolchain's are, like every other IDE-run Mix job) |
| B. Send `elixirExecutablePath`/`erlangExecutablePath` after `initialized` | Races the engine start; a change restarts the engine (double build on first open) | Explicit | — | Login shell still runs for the env |
| C. Leave Expert to its login shell | Shell start on every engine start | May pick a different runtime than the doctor (violates MX-02) | — | rc files run |

### D2. Restart policy

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Exponential backoff 0.5 s, 1 s, 2 s, 4 s, 8 s (cap 15 s); give up after 5 consecutive crashes; the count resets after 60 s of healthy uptime; manual `restart()` always allowed** | A crash loop costs at most 5 starts | Crashes heal on their own; a persistent failure stops with the stderr tail and a restart action | Status shows "restarting in N s" then an actionable failure | — |
| B. Restart immediately, forever | Busy loop on persistent failure (each start compiles) | — | Flapping status | Burns CPU |
| C. Never restart automatically | — | User must notice and act | Worse | Violates UX-02 |

### D3. In-flight requests and documents at a crash

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Fail all in flight with `ServerCrashed`; keep documents (text + version) in the session; re-send `didOpen` for each after the new `initialized`** | No replay storm | Callers see one clean error; edits made while down are not lost | Unsaved text is what the new server sees (G7) | — |
| B. Replay in-flight requests after restart | Answers arrive late and may be stale | Hidden retries | Surprising late popups | — |

## Decision
D1 A, D2 A, D3 A. Also:

- Spawned as `expert --stdio` in the project root through the caller's `Supervisor` (audit
  log), stdin/stdout/stderr piped; one owned process tree per server process.
- Crash detection: end of stdout (or a framing error) for the current server generation, or
  no `initialize` answer within 120 s (first run extracts Expert's runtime). The tree is then
  stopped with zero grace (the root is dead; this kills the orphaned engine) before the
  restart is scheduled. The last 8 KiB of stderr go into `Status::Crashed`.
- Stop: `shutdown` (2 s), `exit` (2 s for the process to exit), then `ide-proc` stops the tree
  (300 ms grace, then kill). Dropping the `Session` does the same in the background.
- Settings (`SessionConfig::settings`) are sent once, right after `initialized`; they should
  not include the executable paths (D1).
- Expert's `deps.get`/`.expert` writes are Expert's behavior, left at its defaults in A-09;
  C-01's trust prompt must mention them, and C-08 may send `{"autoFetchDependencies": false}`.

## Reasoning
Performance: no login shell per engine start and no double engine build from a late
settings change; restarts are bounded. Developer experience: the same toolchain in the
doctor, in Mix jobs and in Expert; crashes surface as one typed error plus a status event.
UI polish: the status bar can show starting / ready / restarting in N s / failed with the
stderr tail, and documents come back with the user's unsaved text.

## Consequences
- G7 ("kill Expert during an edit") is covered by `tests/expert.rs` on every cell: the
  in-flight request fails `ServerCrashed`, the process group is empty afterwards, the
  restarted server answers definition on the unsaved buffer. CI runs the same test on one
  cell (1.20/OTP 29) on Linux and Windows (`expert`, `expert-windows` jobs) when ide-lsp or
  what it builds on changes, or on dispatch (`jobs: lsp`).
- C-05 can call `Session::set_priority(Priority::Low)` while a user build runs (ADR 0011).

## How to overrule
Letting Expert use the login shell is deleting the `env_remove("SHELL")` line in
`launch.rs`. Policy constants are `RestartPolicy::default()`.
