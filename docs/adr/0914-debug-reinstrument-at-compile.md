# 0914 — Re-instrumenting on in-VM recompiles: an Elixir compiler tracer, synchronous at `on_module`

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for DBG-09, under spec §13.0 · **Tickets:** DBG-09 · **Related:** ADRs 0523, 0915, 0918

## Context
A breakpoint lives in the instrumented copy of a module (ADR 0523). When Phoenix's code
reloader (`Phoenix.CodeReloader`, on a request) or IEx `recompile` (C-10) compiles the
module in the VM, the new code replaces the instrumented copy. Until DBG-09 the agent's
1 s tick noticed the MD5 change and re-instrumented: the request that triggered the
reload, and every request in the next second, ran without the breakpoint. The acceptance
needs the reload request itself to stop.

What Elixir 1.20's Mix compile does (read in `elixir_module`, `Kernel.ParallelCompiler`,
`Mix.Compilers.Elixir` and confirmed in a lab): with compile-to-path the module is **not**
loaded at definition; after `@after_compile` the compiler emits the tracer event
`{on_module, Binary, none}`; the `.beam` files are written at the end of the compile; the
module is loaded lazily from disk on its first call. Mix purges and deletes the stale
module before compiling. Mix keeps the global `Code` tracers for its compiles
(`tracers ++ Code.get_compiler_option(:tracers)`).

## Decision
`iridis_dbg_capture:trace/2` is an Elixir compiler tracer. The agent installs it into
`Code`'s global tracers **only while some module has a breakpoint** (`reload_watch/1`, a
protected ETS set `iridis_dbg_reload` of watched modules owned by the agent; re-checked on
the tick in case a compile restored the options) and removes it when none has.

At `on_module` for a watched module the compiling process sends the binary to the agent
and waits (monitor alias, at most 5 s). The agent instruments **from those bytes**
(`iridis_dbg_compile:instrument_bin/4`: the module may not be loaded yet, so the file
path comes from `code:which/1`, the old module's info, or `code:where_is_file/1`), loads
the instrumented copy, re-resolves its breakpoints at their lines, and replies. The
compiler continues; when the beam is written and Mix's lazy load comes, the module is
already loaded, instrumented. Unwatched modules cost one `ets:member/2` per module.

## Alternatives
- **Tick / `modules_changed` only (status quo).** Rejected: misses the reload request and
  the first second.
- **Trace `code:load_binary/3` or `erlang:load_module/2`.** Rejected: Mix 1.20 does not
  load at definition; the lazy load goes through the code server, and tracing it means a
  call trace on a hot path for every module.
- **A Mix compiler (`compilers: [..., :iridis]`) or `Mix.Task.Compiler.after_compiler`.**
  Rejected: needs a change to the user's `mix.exs` or runs after the request already
  started executing the new code.
- **`-on_load` injection or `error_handler` replacement.** Rejected: rewrites user
  modules on disk, or replaces a process-wide handler the app may rely on.

## Consequences
- Measured (`running_app_elixir`, host load 4–25): the reload request stops at the
  breakpoint 89–229 ms after it was sent, compile included; IEx `recompile` 67–182 ms,
  and the next request stops. In the GUI the same edit-and-request stopped the request
  in the new code (`docs/demo/img/dbg09-stop-after-reload-*.png`).
- Compile cost with the tracer installed: no measurable difference (lab, the fixture's
  in-VM compile: median 438 ms without, 406 ms with, noise-dominated).
- The agent's reply bounds a compile's wait at 5 s if the agent is stuck.
- Helper change stays inside `iridis_dbg*` modules; no wire change.

## How to overrule
Do not call `reload_watch/1` from `iridis_dbg:sync_reload/1`; the tick fallback remains.
