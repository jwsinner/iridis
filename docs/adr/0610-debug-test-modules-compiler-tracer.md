# 0610 — Debug test: test modules captured by an Elixir compiler tracer (`on_module`), not a parse transform

**Status:** accepted
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-08, under spec §13.0 · **Tickets:** DBG-08 · **Related:** ADRs 0092, 0490, 0492, 0525, 0611

## Context
"Debug" on a test runs `mix test <file>:<line>` under `+D` with the runtime helper. A
breakpoint must stop in the test body as well as in the code the test calls.

The engine instruments a module on demand (ADR 0492). It reads the module's code from its
`.beam` (the `debug_info` chunk), recompiles it with `beam_debug_info` and loads the result.
Test modules have no `.beam`: Mix compiles each `*_test.exs` file in memory. So the engine
needs some other way to get their code.

The ticket offers two routes:
- a parse transform, which makes the compiler emit debuggable code;
- an Elixir compiler tracer (`on_module`), which captures the bytecode as each module is
  defined.

## Research
Done on Elixir 1.20.5 / OTP 29.2, against the sources in the installed toolchain.

- **`Mix.Compilers.Test.require_and_run/4`** sets `debug_info: false` for the test files.
  Their modules therefore carry no `debug_info` chunk: neither route works unless that is
  turned back on.
- **`ExUnit.async_run/0`** starts the runner while `Kernel.ParallelCompiler.require/2` is
  still compiling the files. A test can run before every module is defined. ADR 0611
  closes that race.
- **Order inside `elixir_module`:**
  1. `code:load_binary`
  2. `make_module_available`
  3. `@after_compile`; ExUnit.Case's hook calls `ExUnit.Server.add_module`
  4. `elixir_env:trace({on_module, Binary, none}, E)`

  So a tracer sees each module's final binary, including the `debug_info` chunk when the
  option is on. For a module loaded from memory, `code:which/1` returns `[]`.
- **When tracers and options are read.** The compiler reads `tracers` from
  `elixir_config` when it starts compiling a file (`elixir_compiler`), and reads
  `debug_info` when it compiles each module (`elixir_erl_compiler`'s `take_debug_opts`).
  A tracer can set `debug_info: true` at a file's `:start` event and that file's modules
  get the chunk.
- **The parse-transform route.**
  - `ERL_COMPILER_OPTIONS="[beam_debug_info,{parse_transform,M}]"` works with no warning.
    It is cached in a `persistent_term` at the first compile
    (`elixir_erl_compiler:env_compiler_options/0`). It applies to **every** module the VM
    compiles: the project and its dependencies too, if they are stale. Those are written
    to `_build/test` behind Mix's back.
  - Every compiled module, not only the test modules, would then run 0–27% slower
    (5× in tight loops; ADR 0490).
  - `@compile {:parse_transform, M}` in the test module warns: "@compile
    {:parse_transform, :id_pt} is deprecated. Elixir will no longer support Erlang-based
    transforms in future versions".
- **The tracer route.**
  - `Code.put_compiler_option(:tracers, …)` is public and documented ("Compilation
    tracers", since 1.10).
  - `{:on_module, bytecode, :none}` is a documented event, since 1.11.
  - Neither emits a warning.
  - A tracer installed before Mix starts sees every file. The formatter's boot hook
    (`-s Elixir.Iridis.ExUnit.Boot start`, ADR 0092) runs before `elixir start_cli`, so
    it can start `:elixir` and add the tracer there.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Compiler tracer: `debug_info` on for test files, `on_module` hands the binary to the engine** | Only test modules change, and only by the chunk. The engine instruments a module when it has a breakpoint (ADR 0492) | No warning; nothing written to `_build`; plain `mix test` is unchanged | Breakpoints in test bodies behave like those in `lib/` | Mix could one day stop honouring a `debug_info` set by a tracer. The gated test catches that |
| B. Parse transform through `ERL_COMPILER_OPTIONS` | Every module the VM compiles runs instrumented (0–27%, 5× in loops), deps included when stale | Writes debug builds into `_build/test`, so the next plain run uses them | — | Erlang transforms are deprecated in Elixir |
| C. `@compile {:parse_transform, …}` injected into the test modules | Test modules only | Deprecation warning in every debug run | A warning the user did not cause | Needs source rewriting |
| D. Write test modules to a temporary `ebin` | — | Fights Mix's in-memory model; leftover files | — | — |

## Decision
- **A.**
  - `Iridis.ExUnit.Debug` is part of the formatter (`formatter/lib/iridis/ex_unit/debug.ex`).
  - When `IRIDIS_EXUNIT_DEBUG` names the run's test files, its `boot/0` (called from
    `Iridis.ExUnit.Boot`) does three things:
    1. starts `:iridis_dbg_capture`;
    2. starts `:elixir`;
    3. prepends itself to `tracers`.
  - At the `:start` of a `.exs` compiled once `ExUnit.Server` is up, the tracer sets
    `debug_info: true`.
  - At `on_module` it calls `iridis_dbg_capture:put(Module, Binary)`.
  - At `:stop` it reports the file as done.
- **`iridis_dbg_capture`** (helper, OTP-only):
  - keeps the binaries in a public ETS table, capped at 64 MiB;
  - `iridis_dbg_compile:instrument/2` falls back to it when a module has no `.beam`.
    Instrumenting and restoring then work exactly as for a `.beam`.
- **Errors never break a compile.** The tracer catches everything and every other event
  returns at once.
- **The capture runs only in debug runs.** Without the variable the tracer is not
  installed and `iridis_dbg_capture` is never started.

## Consequences
- A debug run's test modules carry the `debug_info` chunk; nothing else changes. Measured
  with the run's other costs (`+D`, helper, barrier) in ADR 0612.
- Test helpers compiled from `.exs` (rare; `test/support` is normally compiled from `.ex`
  through `elixirc_paths`) are captured too.

## How to overrule
Pick B. The tracer would then only report files as done (for the barrier, ADR 0611), and
`iridis_dbg_compile` would read the transformed modules' own `debug_info`.
