# 1232 — Expert engine starts take turns on a cache folder, and a failed engine is shown, not "ready"

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch V, under spec §13.0 · **Tickets:** hardening V (ADR 1171's finding 4) · **Related:** ADRs 0082, 1080, 1082, 1163, 1171

## Context
Expert 0.2.6 runs its `priv/build_engine.exs` on **every** start (read from the installed
release): it compiles the engine into
`filename:basedir(user_cache, "expert")/0.2.6/elixir-<v>-erts-<v>/_build/prod` (a few
seconds when nothing changed, a minute or more the first time) and then runs its
`namespace` task into `_build/prod_ns`, which the engine node then boots from. Nothing
guards that folder. Two Experts starting together, as two Iridis windows opening two
projects do, rewrite each other's files. Batch P's soak saw one build fail ("could not
read file stats …/consolidated/Elixir.Enumerable.beam"); the status bar still said
"Expert: ready", and the project ran without its engine until Expert restarted.

What Expert says when this happens (gated test below, main's way): its log and
`window/logMessage` carry `[error] Engine build script exited with status: 1` and
`Failed to start project node for <app>: {:shutdown, …}`, and it sends
`window/showMessage` (error) "Engine build failed for <app>…". Its "Starting engine node"
progress then ends with "Engine node started" anyway, and requests are answered with
"Received request … before engine … was initialized. Ignoring." Iridis showed the message
as a passing notice and kept "Expert: ready".

**Per-project caches?** Expert takes the folder from Erlang's `basedir`, so the only way
to move it is `XDG_CACHE_HOME` (Linux only; macOS and Windows ignore it). A folder per
project means a full engine build per project (minutes and tens of MB each) and changes
where Expert's tooling Mix home and Hex cache live. Not taken.

## Decision
1. **An advisory lock per Expert cache folder** (`ide_lsp::engine::EngineLock`,
   `File::try_lock` on `<Expert's cache folder>/iridis-engine.lock`). The folder is the one
   Expert will use, worked out from Expert's own environment as `basedir` does:
   `$XDG_CACHE_HOME/expert` or `~/.cache/expert` (Linux and other Unixes),
   `~/Library/Caches/expert` (macOS), `%LOCALAPPDATA%\expert\Cache` (Windows). It holds
   across windows and Iridis processes; the operating system lets it go if Iridis dies;
   std opens it close-on-exec, so Expert does not inherit it.
2. **A session takes it before each Expert spawn** (first start and every restart) and
   keeps it until Expert's "Starting engine node" progress ends, Expert reports an engine
   failure, the process goes, or 10 minutes pass. While another session holds it, the
   session tries again every 250 ms off the UI thread, and the status bar says
   "Expert: waiting for another window" (`Event::EngineWaiting`). After 10 minutes of
   waiting, or if the lock cannot be made, it starts without it, as on main, and logs why.
3. **A failed engine is shown.** A message or log line from Expert naming a failed engine
   (`Engine build script exited`, `Engine build failed for`, `Build failed due to
   dependency errors`, `Failed to start project node`) becomes `Event::EngineFailed` once
   per process. The status item says "Expert: engine failed. Restart?" (red), its dialog
   explains and offers **Restart Expert**, Problems says "Expert's engine did not start:
   restart Expert.", and a notice says the same once. Requests are not sent meanwhile. A
   restart (or a new process) clears it.
4. `SessionConfig::engine_lock` (on by default) lets the gated test run main's way.
5. **Not covered:** an Expert started by another editor on the same cache folder does not
   take the lock (upstream, below).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A lock around each engine start (chosen)** | A second window waits for the first's start: about 5 s warm, the first build cold (25–80 s in the test, loaded host) | No half-built engine; a failure says so and offers Restart | The status says why it waits | Other editors not covered |
| B. A folder per project (`XDG_CACHE_HOME`) | A full engine build per project: minutes, tens of MB | — | — | Linux only; moves Expert's Mix and Hex caches |
| C. A lock around the build only ("Preparing engine") | Shorter wait | The engine node boots from `prod_ns` while the next start rewrites it | — | Still races |
| D. Detect and restart automatically | — | Hides a race that recurs | — | A loop when the build fails for another reason |
| E. Leave it (main) | — | A project without definitions that says "ready" | — | — |

## Tests
- `crates/ide-lsp/src/engine.rs`: `one_session_holds_the_engine_lock_at_a_time`,
  `the_cache_folder_is_erlangs_user_cache`, `the_engine_start_ends_with_its_node_or_a_failure`.
- `crates/ide-lsp/src/tests.rs` (fake server):
  `a_second_session_on_the_cache_folder_waits_for_the_first_engine` (not spawned, and
  `EngineWaiting`, until the first's "Starting engine node" ends);
  `an_engine_failure_in_the_log_is_reported_and_frees_the_lock` (once, and the next
  session starts).
- `crates/ide-ui/src/services.rs::expert_state_tests::a_failed_engine_never_shows_as_ready`.
- Gated, real Expert 0.2.6 from the local cache, `HEX_OFFLINE=1`:
  `crates/ide-lsp/tests/expert.rs::two_experts_build_one_engine_cache_in_turn` (each round a
  fresh `XDG_CACHE_HOME`, the second project 0, 4, 8… s after the first; Linux).
  - **Main's way** failed 2 rounds of 18 (four runs, load 6–18): round 1 of one run (4 s apart: "Failed
    to start project node for iridis-expert-race-a…: {:shutdown,"), round 7 of another
    (28 s apart: "Engine build script exited with status: 1"; Expert's showMessage "Engine
    build failed for …"; definition never answered; the session reported nothing).
  - **With the lock**: 8 rounds of 8 passed (0–28 s apart, load 3–17). In rounds 0–5
    the second session said `EngineWaiting` and waited 56.4, 76.4, 21.0, 11.8, 5.8 and
    0.8 s; its own start then held the lock 2.0–5.7 s. In rounds 6 and 7 the first had
    finished and nothing waited. The first session held it 20.9–80.8 s (a cold build).
  - **Cost:** the second window's definitions came 2.1–5.9 s after the first's with the
    lock, and 1.3–12.5 s after on main's way (not paired: the rounds ran one after the
    other on a loaded host, so this shows the order of the wait, not a measurement).

## Upstream
Worth reporting to Expert (not filed: the GitHub rule is read-only): take a lock around
`build_engine.exs` and the engine node's boot, or build into a temporary folder and rename
it into place; and keep the status of a failed engine build visible to the client (its
"Starting engine node" progress ends with "Engine node started" after a failure).
