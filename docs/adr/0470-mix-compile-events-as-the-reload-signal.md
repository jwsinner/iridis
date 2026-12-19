# 0470 — Mix's compile pub/sub is the "the running app has the change" signal; console output is the fallback

**Status:** accepted
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-10, under spec §13.0 · **Tickets:** C-10

## Context
C-10 asks the IDE to show when a running app picked up a saved change. It should use helper
events where the run is instrumented and reloader output otherwise. Saving must never
restart a VM. The code is reloaded in the running VM by Elixir itself:

- **IEx:** `recompile` compiles and loads in the session's VM.
- **Phoenix:** `Phoenix.CodeReloader` compiles on the next request (in practice the browser's
  LiveReload sends one after a save).

The IDE only needs to know when that happened, which modules changed, and whether it
failed.

Since Elixir 1.18, Mix has a compile pub/sub (`Mix.Sync.PubSub`), and IEx and Phoenix use
it themselves to reload when another OS process compiles. It works like this (read from
Elixir 1.19/1.20 sources and checked on the machine):

- **Subscribing:** a subscriber listens on a 127.0.0.1 TCP port and creates an empty file
  `port_<P>` in a directory per build path:
  - Elixir 1.19+: `<tmp>/mix_pubsub_user<uid>/<base64url(md5(build_path))>/`;
  - Elixir 1.18: `<tmp>/mix_pubsub_<base64url(USER)>/<hash>/`.

  `<tmp>` is `System.tmp_dir` (`TMPDIR`, `TEMP`, `TMP`, then `/tmp`). The build path is
  `Mix.Project.build_path`: `MIX_BUILD_PATH`, else `MIX_BUILD_ROOT` or `_build`, plus
  `/<env>`, expanded.
- **Publishing:** after every compile, Mix lists the directory, connects to each port and
  writes `"mixpubsub"`, the 16-byte hash, a u64 big-endian size and `term_to_binary` of
  `{:modules_compiled, %{app:, scm:, os_pid:, modules_diff: %{added:, changed:, removed:,
  timestamp:}}}` (or `{:dep_compiled, …}`).
- **In-VM compiles:** for an in-VM compile (IEx `recompile`, the Phoenix code reloader), the
  modules are already loaded when the message goes out, and `os_pid` is the VM's OS pid.

Measured on this machine: Elixir 1.20.5/OTP 29.2 and 1.19.7/OTP 28 (gated test
`ide-runtime/tests/reload_elixir.rs`), plus a manual `mix phx.server` on the phoenix fixture.

- **IEx:** `recompile` → event 9–25 ms (1.20) and 68–129 ms (1.19) before IEx prints `:ok`.
- **Phoenix:** the event arrives within ~270 ms of the request that triggered the reload.
- **Compile errors:** they publish nothing. The console prints
  `== Compilation error in file X ==`.
- **Up to date:** `:noop` publishes nothing.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Subscribe to Mix's pub/sub, with console output as the fallback (chosen)** | One loopback socket and one thread per open project, idle until Mix compiles; no polling, nothing in the VM | Works for every run: helper-instrumented runs, plain runs, terminal `iex -S mix`, and a `mix compile` in another shell; module names come with the event | Exact moment and module count ("reloaded · 0.31 s, 1 module") | Private Mix protocol: it changed once (1.18 → 1.19 directory). Both formats are written. A future change degrades to the output fallback (no false "reloaded") |
| B. Helper events (runtime helper reports loads) | Needs `code_server` tracing or polling `:code.all_loaded` in the VM | Helper protocol change. Only for instrumented runs, so terminal IEx and plain `mix phx.server` get nothing | Same | Tracing in the user's VM, a helper re-release, and G9 (trust) questions for every run kind |
| C. Parse console output only ("Compiling 1 file (.ex)", IEx `:ok`) | Cheap | Phoenix prints "Compiling N files" before the compile, not after, and prints nothing on success. IEx `:ok` needs the IEx prompt in a PTY | "Compiling…" with no clear "done" for Phoenix | Locale/format drift; no module names |
| D. Watch `_build/<env>/lib/*/ebin` mtimes | A watcher over `_build` (thousands of files with deps) | Says written, not loaded: a beam written by an external `mix compile` is not loaded by a running VM | Would lie ("reloaded" when the VM still runs old code) | Breaks the acceptance's meaning |

## Decision
A, in `ide-runtime::mix_events`, plus `ide-mix::reload` for the state.

1. **Listener.** One `Listener` per open, trusted project with a running session (started
   with the first run or IEx terminal, stopped when the folder closes or trust is revoked).
   - **Keys:** it subscribes for `_build/<env>` of each session's `MIX_ENV`, under both the
     path as given and the canonical path, honouring `MIX_BUILD_PATH`/`MIX_BUILD_ROOT` from the IDE's environment. A session with a
     new `MIX_ENV` restarts the listener with the extra keys.
   - **Directories:** both directory formats (1.18 and 1.19+).
   - **Thread:** one thread `iridis-mix-events` accepts, reads one frame (1 s header
     timeout, 8 MiB cap), checks the hash against its keys and decodes with the existing
     `TermTree` decoder.
   - **Cleanup:** port files are removed on drop.
2. **Whose compile.** An event belongs to a session when `os_pid` is the session's root
   process or one of its live processes. On Unix the run's exec chain ends in the BEAM, so
   the root pid is the VM. The live processes cover Windows wrappers.
   - **Another process's compile:** an event from any other pid (an external
     `mix compile`, Expert's build is in its own build path) is shown as *compiled
     elsewhere*. It is never shown as *reloaded*: the VM has not loaded it.
3. **Fallback and errors.** An `OutputWatch` on each session's output (PTY tap and pipes,
   ANSI stripped, 512-byte line cap) recognises three things:
   - `Compiling N file(s)`: shows *reloading…*;
   - `== Compilation error in file X ==`: shows *compile error* with the file;
   - IEx `:ok` / `:noop` / `:error`: `:noop` gives *up to date*, and `:ok` gives
     *reloaded* when no event came (Elixir older than 1.18).
4. **Nothing runs in the user's VM** and the helper is unchanged.

## Consequences
- **Status per session:** the console header (Run/IEx sessions) and the terminal tab (IEx
  run configurations) show it. A transition to *reloaded* or *compile error* also posts a
  status-bar notice (ADR 0474).
- **Cost and failure:** it costs nothing until a session starts: no work on open
  (`launch.cold`, `ttw.s1`) or keystrokes (`edit.input`). If the listener cannot bind or
  write its port file, the IDE logs a warning and falls back to output parsing.
- **Protocol changes:** the protocol is Mix-private. The gated test runs on 1.19 and 1.20
  and fails if the format changes. A new format means a new directory or framing, written
  alongside.
