# 0490 — Debugger research: `erl_debugger`, `edb`, `:int`, `IEx.break!`

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-01, under spec §13.0 (lead agent reviews) · **Tickets:** DBG-00, DBG-01

## Context
The founder made a debugger an alpha must-have that "needs to be state of the art to be a
differentiator". The epic's bar is in DBG-00. It has three parts: the JetBrains/Xcode basics
with Elixir names; BEAM-only features such as non-stop pausing, mailboxes, caller-timeout
warnings, process-scoped breakpoints and call history; and zero cost for code without
breakpoints. This record gathers what the spike verified. The decisions are in 0491
(engine), 0492 (instrumentation and Elixir mapping), 0493 (protocol), 0494 (budgets) and
0495 (tickets). The numbers are in `docs/perf/dbg-01-spike.md`.

## Research

### `erl_debugger` (kernel, OTP 28+)

Sources: `lib/kernel-*/src/erl_debugger.erl` and `code.erl` in the installed OTP 28.5.0.10
and OTP 29.2, the compiler sources, and experiments.

- **API.**
  - One process per node registers as the debugger
    (`register/1` → `{ok, Session}`; a second one gets `{error, already_exists}`).
  - Line breakpoints: `breakpoint(M, Line, Bool)`. Breakable lines per function:
    `breakpoints/1,3`.
  - Events: `{debugger_event, Session, {breakpoint, Pid, MFA, Line, Resume}}`.
  - Frames and registers: `stack_frames/2`, `peek_stack_frame_slot/4`, `xregs_count/1`,
    `peek_xreg/3`.
  - Instrumentation control: `instrumentations/0`, `toggle_instrumentations/1`.
  - There are no exception, function-entry or process-exit events, and no conditional
    breakpoints. Everything beyond line breakpoints is built on top.
- **Non-stop by construction.** Only the process that hits a breakpoint pauses. It waits in
  `erts_internal:breakpoint/4` (status `waiting`) until `Resume()` is called. Every other
  process keeps running.
  - The paused process still receives messages. Its mailbox can be read with
    `process_info/2`.
  - `stack_frames/2` returns `running` unless the process is also suspended. A reader calls
    `erlang:suspend_process/1`, reads, then calls `resume_process/1`, as `edb` does.
  - The X registers of the top frame are saved in a `'<breakpoint>'` frame.
- **Needs `+D` at emulator start.** Without it, `supported()` is `false` and the BIFs are
  `undef`. You cannot attach to a VM that was started without `+D`.
  - `+D` can be given in `ERL_AFLAGS` or `ELIXIR_ERL_OPTIONS`, which is the helper's route
    (ADR 0105).
  - The JIT stays on (`emu_flavor` = `jit`).
  - Measured cost of `+D` with no debug code: within ±1.4% on four CPU-bound workloads, and
    none at Phoenix request level.
- **Needs `beam_debug_info` code.** Only modules compiled with `beam_debug_info` have
  breakable lines (`debug_line` instructions and a `DbgB` chunk). The option implies
  `no_copt`, `no_ssa_opt`, `no_bool_opt`, `no_recv_opt` and similar, so most optimisations
  are off in that module. `beam_debug_stack` (in 28 and 29) also keeps dead variables
  readable.
  - Runtime cost in the module that has it: 0–20%. With `beam_debug_stack`: up to +27%, and
    5× in a tight tail-recursive loop.
- **`code:get_debug_info/1`** maps each breakable line to the variables live there, giving
  each variable's name (as the compiler sees it) and its location (`{x,N}`, `{y,N}` or
  `{value,Literal}`).
  - OTP 29 returns `[{Line, #{frame_size, vars, calls}}]`. `calls` lists the calls on the
    line, which step-into needs.
  - OTP 28 returns `[{Line, {FrameSize, Vars}}]` with no calls.
  - Entries do not say which function they belong to, and one line can appear several times
    (a function and a fun defined on the same line). ADR 0492 resolves this.
- **API stability.** The module is marked EXPERIMENTAL ("expect frequent incompatible
  changes"). In practice `erl_debugger.erl` is byte-identical between 28.5.0.10 and 29.2.
  Two other things did change between the two majors: the shape of `code:get_debug_info/1`
  and the `DbgB` chunk layout.
- **OTP 28 is not safe.** On OTP 28.5.0.10 under `+D`, loading some Elixir modules compiled
  with `beam_debug_info` aborts the emulator (`beamfile_get_literal(): illegal literal
  index`).
  - It happens with the compiler's standard route as well as the spike's route.
  - The same bytes load fine without `+D`, and fine on OTP 29.2.
  - Reproducer: `spikes/dbg-01/repro/otp28_literal_crash.ex`. Upstream status not checked.

### Elixir and `beam_debug_info`

- **`@compile :beam_debug_info` alone gives no breakable lines.** Elixir 1.20's
  `elixir_erl_compiler:noenv_forms/3` translates forms with `v3_core:module/2` and compiles
  `from_core`. That skips the compiler's abstract-code passes, which is where the
  `beam_debug_info` pass (`sys_coverage:beam_debug_info/1`) inserts the `debug_line`s. The
  result is an empty `DbgB` chunk and `code:get_debug_info/1` = `none`.
- **With a parse transform, it works.** If any `{parse_transform, M}` option is present,
  Elixir takes the full `compile:noenv_forms(…, [to_core0 | Opts])` route, and the pass runs.
  - `ERL_COMPILER_OPTIONS="[beam_debug_info,{parse_transform,iridis_dbg_pt}]"` with an
    identity transform gives Mix-compiled modules breakable lines at Elixir line numbers.
    `elixir_erl_compiler:env_compiler_options/0` appends `ERL_COMPILER_OPTIONS` to every
    module's options.
  - `@compile [:beam_debug_info, {:parse_transform, …}]` also gives breakable lines per
    module. However, Elixir 1.20 warns that "`@compile {:parse_transform, _}` is deprecated.
    Elixir will no longer support Erlang-based transforms in future versions". The
    environment-variable route prints no warning today, but it relies on the same code
    path. It is a fragile route, so the design uses it only where nothing else works:
    in-memory test modules (DBG-08).
  - `elixirc_options` and Mix offer no Erlang-compiler option, and `ERL_COMPILER_OPTIONS`
    reaches dependencies too. Mix does not track the variable, so a change does not
    recompile anything.
- **Recompiling from the debug chunk works, in milliseconds.** Mix dev and test builds keep
  `debug_info`. `beam_lib:chunks(File, [debug_info])` plus
  `Backend:debug_info(erlang_v1, M, Data, [])` returns the Erlang forms; `compile:forms/2`
  with `beam_debug_info` and `code:load_binary/3` follow.
  - Cost: 5.8 ms median and 29 ms p95 per project module on the Phoenix fixture, up to
    1.2 s for the largest dependency module (`Jason.Decoder`).
  - Elixir's own `IEx.break!`/`IEx.Pry` (`instrument/5`, `deinstrument/1`,
    `fetch_elixir_debug_info_with_fa_check/2`) already does this at the Elixir AST level, for
    function-entry breaks.
- **Variable names.** Elixir variables appear as `_name@N`. `N` is a per-function version:
  rebinding `id` gives `_id@1`, `_id@2`. A source `_params` appears as `__params@1`. Compiler
  temporaries appear as `_N` (capture arguments `&1`, `with`/`case` fallbacks). Macro
  variables (`conn_before` from Phoenix's `action/2`) look like user variables.
- **Lines.**
  - **Pipelines:** a stage on its own line is breakable when it is an argument of the next
    stage (`munge_args`). The last stage's line is not: the call itself is on that line, and
    it runs after its arguments.
  - **One-line funs:** a fun body on the same line as the enclosing expression
    (`&Map.get(&1, id)`, a one-line `fn`) gets no breakable line, because funs inherit the
    enclosing function's seen lines. This matters for the BEAM, because such funs often run
    in another process (`Agent.get/2`).
  - **Macro-generated code:** it carries the call site's line (the `use` line, line 1 for
    Phoenix's `action/2`).

### WhatsApp `edb`

Sources: the GitHub repo at `08aac52`, 2026-12-16; release 1.0.0 of 2026-10-13; the README
and DAP guide; PR #21; the Erlang 2025 workshop paper cited by the README.

- **Licence and OTP.** Apache-2.0. Built on `erl_debugger`. Since 1.0.0 it no longer needs
  a modified OTP (the commit "Remove OTP submodule now that OTP 29 is out"). Building needs
  OTP 29; the release tarball bundles an OTP 28 escript and an OTP 29 escript. Linux and
  macOS only, no Windows.
- **Shape.** A DAP server (`edb dap`) plus an `edb_core` library: `edb_server`, stepping in
  `edb_server_break`, eval, and a node monitor.
- **All-stop by design.** On every breakpoint or step stop it calls
  `suspend_all_processes(erlang:processes() -- excluded)`, as the README says ("freezes the
  whole node"). Exclusions are kept by app, registered name and pid, with `kernel` excluded
  by default.
  - Measured suspend + resume of all processes: 2 ms at 542 processes, 29 ms at 10,042, per
    stop and per step.
- **Stepping technique worth reusing.** Temporary breakpoints on every line of the current
  and caller frames, with frame addresses distinguishing recursion. Step-in targets come
  from `calls` and runtime values (fun_info, dynamic calls).
- **No exception breakpoints** ("No exception breakpoints are supported yet").
- **Elixir support is only a hook.** PR #21 (Gary Rennie) added a `dap_language` behaviour
  that maps a source path to its modules, so an Elixir wrapper escript can be built. There is
  no Elixir variable naming, no pipeline handling and no on-demand instrumentation: you
  compile what you want to debug with `beam_debug_info`.
- **It takes the node's single debugger slot,** so it cannot run alongside another
  `erl_debugger` client on the same node.

### `:int` (the `debugger` application)

- What it is:
  - The classic interpreter and what ElixirLS's DAP uses.
  - `:int.ni/1` interprets a module from its abstract code, which Elixir's `erlang_v1` debug
    info provides.
  - Breakpoints, stepping and bindings work per process, through a meta process.
- Costs:
  - Interpreted modules run many times slower, and NIFs cannot be interpreted.
  - Interpretation is node-wide for the module.
  - Calls across interpreted code time out under load (ElixirLS users' main complaint).
- It is the only native-free option for OTP ≤ 28.

### `IEx.break!/2`, `IEx.pry/0`

- Function-entry breaks with a clause and pattern guard.
- They need an IEx shell attached to the node, and the shell takes over the stopped process.
- `dbg/2` with `IEx.Pry` steps through a pipeline stage by stage (`__dbg_pipe_step__`),
  which is precedent for the pipeline feature.
- Not an IDE engine, but a model for Elixir-level instrumentation.

## Decision
These findings are the inputs for ADRs 0491–0495.

## Consequences
- The native engine needs OTP 29+ (0491). Today the only cell that has it is
  Elixir 1.20 × OTP 29 (ADR 0050).
- Everything that `erl_debugger` lacks is ours to build: conditions, exceptions, crashes,
  function breaks, history and Elixir naming.
