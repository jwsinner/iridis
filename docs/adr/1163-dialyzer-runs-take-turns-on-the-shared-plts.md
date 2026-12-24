# 1163 — Dialyzer runs take turns on the shared PLTs

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch O, under spec §13.0 · **Tickets:** hardening O (batch L follow-up) · **Related:** ADRs 0830–0842, 1128

## Context
Dialyxir 1.4 keeps three PLTs:
- `dialyxir_erlang-<otp>.plt` and `…_elixir-<v>.plt`, shared by every project, under
  `plt_core_path` (default `MIX_HOME`);
- `…_deps-<env>.plt`, the project's own, under `plt_local_path`.

Each one is copied from the one before it (`File.cp!`) and then changed by OTP's
Dialyzer. Dialyzer writes the file in place (`dialyzer_iplt:to_file` and
`dialyzer_cplt:to_file` call `file:write_file`), with no lock, temp file or rename. While
a project has no PLT of its own, Dialyxir checks (and can rewrite) the shared PLTs before
copying the last one. So two projects whose runs start together build or rewrite the
same files at once, and one can copy the other's half-written file.

The gated test below shows both:
- **Both runs build the shared PLTs at once.** Two projects on one fresh core folder,
  run main's way, both built the Erlang and the Elixir PLT, and their shared steps
  overlapped (0.0–58.8 s and 0.0–59.5 s).
- **Existing shared PLTs are rewritten too.** A second project's first run on shared
  PLTs that already exist still rewrote the Elixir one (`Removing 6 modules from` and
  `Adding 6 modules to …_elixir-1.20.5.plt`).

**What Iridis controls.** It controls when its own runs start and what it reads of their
output. It does not control how Dialyxir or OTP write the files. Making that safe in
place (a temp file and a rename) is Dialyxir's or OTP's code. Iridis could pre-build the
core PLTs itself, but that is a new feature in the hardening window (ADR 0711), and
Dialyxir would still check and rewrite them.

## Decision
1. **A lock, one per user**: `PltLock` is an advisory lock (`File::try_lock`) on
   `<cache>/locks/dialyzer-plt.lock`. It holds across windows and across Iridis
   processes, and the operating system lets it go if Iridis dies. The file is opened
   close-on-exec, so Mix does not inherit it.
2. **A run starts only while it holds the lock.** The lock is taken off the UI thread,
   tried every 250 ms. While another run holds it, the toolbar says "waiting for another
   run to finish the shared PLTs…", and Cancel ends the wait.
3. **A run lets go once it is past the shared PLTs.** That is the first `Adding`,
   `Checking` or `Removing … modules` line for the project's own PLT, which Dialyxir
   prints only after copying the last shared one. It also lets go at `PLT is up to
   date!`, at `Starting Dialyzer` or when the run ends (`Progress::shared_plts_done`).
   A second project waits for the first one's shared steps only (about 30 s on a fresh
   folder in the test), not for its whole analysis.
4. If the lock cannot be made (no cache folder, an I/O error), the run goes ahead
   without it, as on main, and the reason is logged.
5. **Not covered:** a `mix dialyzer` started outside Iridis (a terminal, CI on the same
   machine) does not take the lock. That needs the fix in Dialyxir or OTP (see Upstream).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A lock until the run is past the shared PLTs (chosen)** | A file lock try per 250 ms while waiting; nothing on the UI thread | Shared PLTs built once; a second project waits about 30 s, not minutes | The toolbar says why it waits | A terminal `mix dialyzer` is not covered |
| B. A lock for the whole run | Same | Serialises every analysis: minutes of waiting | — | Needless waits |
| C. Temp file and rename | — | — | — | Not ours: Dialyxir and OTP write the files |
| D. Give each project its own `plt_core_path` | Each project builds its own core PLTs: minutes and about 100 MB more each | — | — | Changes the user's configuration |
| E. Leave it (main) | — | A corrupt or half-copied PLT, now and then | — | — |

## Tests
- `crates/ide-mix/src/lint/tests.rs`:
  - `the_shared_plts_are_done_once_the_project_plt_is_worked_on`: against the recorded
    first-run output, the lock is let go at `Checking 494 modules in …_deps-dev.plt`.
    It is kept through a check of an existing Elixir PLT and its copy.
  - `the_plt_lock_has_one_holder_at_a_time`.
- `crates/ide-mix/tests/lint.rs::two_first_runs_build_the_shared_plts_once` (gated, real
  Dialyxir 1.4.9).
  - **Main's way** (`IRIDIS_PLT_RACE_UNLOCKED=1`) failed: "the runs worked on the
    shared PLTs at the same time: a 0.0..58.8 s, b 0.0..59.5 s", and both built the
    Erlang PLT.
  - **With the lock**: a's shared steps ran 0–29.1 s, b's 29.3–74.4 s. The Erlang PLT
    was built once and each project built its own.
  - Load was 10–17 during the runs.

## Upstream
These are worth reporting (not filed: the GitHub rule is read-only):
- Dialyxir: build each PLT into a temp file and rename it into place.
- OTP Dialyzer: write PLTs atomically.
