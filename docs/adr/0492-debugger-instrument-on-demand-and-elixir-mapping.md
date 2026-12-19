# 0492 — Instrument on demand; exact line tables; Elixir variable mapping; stepping by scoped temporary breakpoints

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-01, under spec §13.0 (lead agent reviews) · **Tickets:** DBG-02, DBG-04, DBG-05, DBG-06

## Context
`erl_debugger` only breaks in code compiled with `beam_debug_info`, and that option disables
most optimisations in the module (0–27% slower, 5× in loops with `beam_debug_stack`; ADR
0490). It reports variables by their compiler names, in registers, per line, without saying
which function a line entry belongs to. The engine (ADR 0491) has to decide what gets
compiled that way and how its output becomes Elixir.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Instrument on demand: when a breakpoint is set in module M, the agent recompiles M from its own debug_info chunk and hot-loads it; restore the `.beam` when M's last breakpoint goes** | Only modules with breakpoints pay; 5.8 ms median / 29 ms p95 to arm a breakpoint in a project module; 2.2 ms to restore | No "debug build" step, works in the running app, dependencies debuggable per module | Breakpoint verified in ~10 ms | Hot-load rules (old code still running), re-instrument after a code reload |
| B. Project-wide debug build (`ERL_COMPILER_OPTIONS` + parse transform, own build root) | Every project module 0–27% slower (5× loops) all the time; compile is no slower (−6%) | A rebuild before debugging and a second `_build` | — | Two build roots to keep in sync |
| C. Debug build of everything (deps too) | Worst; +25% beams | Same as B, slower switch | — | — |

## Decision
**A.** B is used only for in-memory test modules (DBG-08), which have no `.beam` to
recompile from.

**Recompiling a module (prototype `iridis_dbg:instrument/2`).**

- **Elixir modules** (`elixir_erl` backend). Steps:
  1. Read `erlang_v1` forms from the chunk.
  2. Run `sys_coverage:beam_debug_info/1` ourselves.
  3. Add a `{debug_line, Line, Index}` at the start of every fun clause body that has none,
     but only in funs the pass instrumented, which start with its `fake:is_beam_bif_info()`
     entry clause. This makes one-line `fn`s and captures breakable.
  4. Translate with `v3_core:module/2` and compile with `compile:forms(Core, [from_core,
     no_core_prepare, beam_debug_info, beam_debug_stack, no_auto_import, …])`. This is the
     route Elixir itself takes, so the pass does not run twice.
  - Verified: a breakpoint inside `&Map.get(&1, id)` stops the `Agent`'s process.
- **Erlang-source modules** (records, imports; e.g. `plug_multipart`) use plain
  `compile:forms(Forms, [beam_debug_info | …])`. The v3_core route rejects them.
- **`beam_debug_stack` is on** for instrumented modules: dead variables stay readable. The
  cost is confined to the module being debugged and ends when its breakpoints are gone. A
  per-module setting turns it off.
- **Load and restore:**
  - Load with `code:soft_purge/1` + `code:load_binary/3`. Restore with `soft_purge` +
    `load_file`.
  - **Never** `code:purge/1`, which kills processes. If old code is still running
    (`Bandit.Clock` in the spike), the operation is reported as pending with those pids, and
    retried when they move on.
- **Code reloads.** After the user's code is reloaded (Phoenix code reloader, C-10
  iteration loop), the agent re-instruments modules that still hold breakpoints. It is told
  by the IDE when a compile it ran finishes, and it checks the loaded module's MD5 for
  breakpoint modules once per second as a fallback.
- **Line tables:**
  - **Prewarm.** Work moves from the first stop (6.5–8.1 ms cold in the spike) to
    breakpoint-set time: the line table and each module's source path are computed once.
  - **Exact table: `{Function, Arity, Line} → entry`.** `code:get_debug_info/1` lists the
    `line` entries in code order, and the disassembly (`beam_disasm:file/1` on the loaded
    binary, 1.7 ms for a small module) lists each function's `debug_line` instructions with
    the same index order. Zipping the two gives the table. If the counts disagree, fall back
    to line-only lookup and mark the variables as approximate.
  - **One adapter per OTP major** for the `get_debug_info` shape (29: map with `calls`).
- **Breakpoint line resolution.** A requested line that is not breakable moves to the next
  breakable line in the same function, as JetBrains does. The IDE shows the resolved line
  as verified, or says why the line is not breakable (function head, comment, macro-only
  line).

**Variables as Elixir (prototype `iridis_dbg:elixir_vars/1`):**

- Values come from Y slots (frame) or X registers (top frame, saved in the `'<breakpoint>'`
  frame) via the exact table.
- `_name@N` → `name`; the highest `N` in scope is the current binding. Older versions are
  listed as "rebound (k earlier)", and their values are shown on request.
- `__name@N` → `_name`. Erlang variables are kept as they are.
- `_N` compiler temporaries are hidden, except inside capture funs, where they are shown
  as `&N`.
- **Macro hygiene** (DBG-05): variables whose Elixir AST carries a macro context (from the
  `elixir_v1` chunk's definitions) are marked "from macro `…`". A frame whose line is a
  `use`/macro call site is marked "generated by `…`".
- **Values:**
  - Previews are rendered by `Kernel.inspect/2` (limit 20, printable_limit 120) in the
    agent.
  - Full values come lazily through `peek_stack_frame_slot/4` and the E-03 `TermView`, with
    paths, pages and masking (ADRs 0294, 0103). They are never shipped whole:
    `stack_frames/2` gets a small `MaxTermSize`, and anything larger is
    `{too_large, Size}`.

**Stepping (prototype `prepare_step/3`):**

- **Step over** sets process-scoped temporary breakpoints on every breakable line of the
  current function and of each instrumented caller frame, and records the stack depth. On a
  hit by that pid it stops if the depth is ≤ the start depth, so recursion deeper is
  skipped. Hits by other pids, or deeper, are resumed at once.
- **Step out** is the same over the callers only, stopping when the depth is less than the
  start depth.
- **Step into** adds every line of each call target that the line's `calls` list names,
  instrumenting project modules on the way (`Shop.Catalog`: 7–8 ms including the compile).
  Dependency modules are entered only when the user opts in per module or package.
- Temporary lines are reference-counted and switched off when the last step that needs them
  ends, unless a user breakpoint is on the same line.
- **Across processes.** A `GenServer.call` to a project GenServer can be stepped into:
  - Arm a one-shot breakpoint on the callee module's `handle_call/3` first lines, filtered
    on `From`'s pid = the stepping process (read from the entry frame).
  - Funs handed to `Agent`/`Task` are followed the same way, by scoping the fun's lines to
    the receiving pid.
  - Otherwise a step over a call into another process simply returns when the reply
    arrives, as the spike shows with `Agent.get/2`.

## Consequences
- **Zero cost without breakpoints:** nothing is instrumented, and `+D` alone was not
  measurable.
- **Cost with breakpoints:** limited to the modules that hold them, removed when the last
  one is cleared.
- Internal OTP functions (`sys_coverage:beam_debug_info/1`, `v3_core:module/2`) become a
  maintenance dependency, covered by the per-OTP gated test (ADR 0491).
- **Pipeline stage values need DBG-06 to choose.** Two options:
  - rewrite the debug copy's forms so each stage binds a temporary; or
  - do it at Elixir AST level, as `IEx.Pry` does, then `:elixir_erl` compile with the
    parse-transform route.
