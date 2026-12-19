# 0582 — A cheaper VM step: the edited module stays loaded, its quotes run as templates, a leaner compile, and the host wakes on the reply

**Status:** accepted
**Date:** 2026-12-19 · **Decided by:** the C-18b agent · **Tickets:** C-18b (amends ADR 0500's per-request isolation)

## Context
With the typing pause gone (ADR 0580), the VM's time per request is paid after nearly every
key. C-18b asks to measure each part and then cut, for example by recompiling only the
macro's own function or module and keeping it warm.

## Measurement (before)
A new gated test, `authoring_latency_breakdown` (`crates/ide-runtime/tests/macro_elixir.rs`),
times each part of an authoring edit: the VM's own `timings` (macro module compile, caller up
to the call, expansion, the two prints), the channel (send → reply minus the VM's total) and
the host's decode. 40 edits per case, alternating two texts so every request is a real
change. On `main`, load average ~5–9, library `defconst`:

| Part | p50 (ms) |
|---|---:|
| compile the edited `SampleBank.Macros` | 8.3 |
| caller up to the call | 1.8 |
| expansion + two prints | 0.1 |
| channel and helper (send → reply − VM) | 4.4 |
| host decode and mapping | 0.06 |
| **submit → decoded** | **14.6** |

So the module compile and the round trip around it are the cost; the expansion itself is
~0.1 ms. Inside the VM (`mix run` script on the fixture, 30 runs each):
- Compiling the 40-line module costs 8.3–9.3 ms, and a trivial one-macro module 3.5–3.8 ms.
  A profile (`:tprof`) puts ~60 % of it in the Erlang compiler (`beam_ssa*`, `beam_types`,
  `beam_validator`, `v3_core`), the rest in Elixir's expansion, the type checker and loading.
- Restoring the module from the code path after the request (`code:purge`, `delete`,
  `load_file`) costs 1.4–1.6 ms; it ran after every request, inside the round trip.
- The service polled the reply every 2 ms (`recv_timeout` on its command queue), adding
  ~1 ms on average.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Risk |
|---|---|---|---|---|
| A. Compile only the macro's function | Elixir has no per-function compile; a module is the unit | — | — | Not possible without a stand-in module, which changes `__MODULE__`, private calls and attributes |
| B. Interpret the macro body (`Code.eval_quoted` of the `defmacro` body with the arguments bound) | No compile | Re-implements macro dispatch | — | Local and private calls, module attributes and `@before_compile` break |
| C. Leaner compile: `@compile :no_ssa_opt` and `module_definition: :interpreted` | 9.2 → 6.2 ms for the library module | Two lines | — | None for code that only expands macros |
| **D. Keep the edited module loaded ("warm") and run each quote as a template; compile only when code outside the quote bodies changed (with C)** | A quote-body edit compiles nothing: ~0.15 ms instead of ~8 ms | ~150 lines of Elixir, tested against plain compiled quotes | — | The template must give the same AST as the compiled quote: checked by an oracle test |
| E. Cache the caller's env per module and expand outside its compile | Saves the 1.3–1.9 ms caller part | — | — | Macros that call `Module.*` on `__CALLER__.module` (Ecto's `schema`, every `__using__` with attributes) need the module open |

## Decision
D with C, plus two fixes to the round trip (`helper/elixir/iridis_scratch.ex`,
`crates/ide-runtime/src/macros/service.rs`, `channel/host.rs`):

1. **Quotes as templates.** After ADR 0502's tagging, each `quote` in the edited module whose
   options do not change how its body is read (none, or only `location`, `line`,
   `generated`, `context`) is replaced in the code by `IridisScratch.Tpl.build(qid, [v0, v1,
   ...])`, the `vN` being its unquotes' expressions in source order (code, tagged as before).
   The template is the quote itself with each `unquote(...)` replaced by a variable:
   - `build` is a macro: at compile time it stores the quote's environment (`__CALLER__`,
     pruned of tracers and the lexical tracker) in the state table and expands to
     `Tpl.run(qid, values)`. Compiling the env in as a `__ENV__` literal instead cost
     ~0.7 ms of compile per quote (ShopWeb: 7.7 → 12.3 ms).
   - `run` evaluates the template with `Code.eval_quoted` in that environment, the values
     bound to the variables. Elixir's own quote expansion then adds the same aliases,
     imports metadata and hygiene context as the compiled quote: ~30 µs per quote.
   - Quotes with `bind_quoted` or `unquote: false`, and quotes nested in a quote body, stay
     compiled code.
2. **The warm module.** The module (and any others the buffer defines) stays loaded after
   the request. A key of the file and a hash of the code with the templates' bodies and the
   position-only metadata removed (columns, closing brackets, `do`/`end`; lines and every
   other key such as `no_parens` stay) says whether the loaded code is still this code.
   - Same key: the templates are updated (ETS inserts) and nothing is compiled.
   - Another key: the module is compiled (with C); modules the old text defined and the new
     one does not go back to the code path's version.
   - A call-site request first restores the warm modules from the code path, so call sites
     still see the project's compiled code (ADR 0500's rule). So does a request for another
     macro file.
   - The md5 of each warm module is checked before reuse: a caller compile that redefined
     it, or a failed compile, invalidates the entry.
   - State lives in a public ETS table owned by a process started at MACRO_PREPARE (each
     request runs in its own short-lived worker).
3. **Leaner compile (C).** `@compile [:no_ssa_opt]` is added to the edited module's forms, and
   `module_definition: :interpreted` is set in the scratch VM where Elixir has it (1.18+).
4. **The host wakes on the reply.** `Pending::poll_for` / `PendingReply::poll_for` block on
   the reply's channel for up to 2 ms; the service checks its command queue between waits
   (`try_recv`). The answer is picked up when it arrives, not on the next 2 ms poll.
5. **Nested quotes** (a fix found by the oracle test): Elixir turns unquoting off inside a
   `quote` that is itself inside a quote body. ADR 0502's tagging walked into such quotes and
   tagged their unquotes, so `quote do quote do: unquote(x) end end` printed the tag call.
   Both walks now leave a nested quote alone.

## Results (after)
Same test (debug test build; the VM's share is the same in release), this branch, load average ~2 (quiet):

| Case | macro compile | caller | VM total | channel | **submit → decoded** p50 / p95 |
|---|---:|---:|---:|---:|---:|
| library `defconst`, quote-body edit | 0.15 | 1.9 | 2.1 | 0.27 | **2.5 / 2.6** |
| phoenix `controller/0`, quote-body edit | 0.16 | 1.4 | 1.8 | 0.25 | **2.1 / 2.1** |
| phoenix `controller/0`, macro-time edit (full compile) | 4.0 | 1.5 | 5.9 | 0.32 | **6.3 / 6.9** |
| phoenix `use ShopWeb, :controller`, call site | 0 | 1.2 | 1.5 | 0.23 | **1.7 / 1.8** |

`docs/perf/c-18b-macro-realtime.md` has the paired main-vs-branch runs.

## Correctness
- `templates_expand_like_compiled_quotes` (gated): a module with `location: :keep` and
  `unquote_splicing`, an unquote whose argument holds its own quote, a quote inside a quote
  body, `bind_quoted`, and hygiene plus an alias, expanded through templates. The expected
  texts are what plain Elixir prints for `Macro.expand_once` of the same calls with the
  module compiled normally. Each is expanded, again after a literal edit (no compile), and
  back. The hygiene marks and unquote mapping survive, and a call site afterwards sees the
  code path's module.
- The whole C-18 gated suite passes unchanged (call sites, authoring, errors with their
  lines, the kill switch, untrusted, phoenix use and schema).

## Consequences
- A typed character in a quote body costs the VM ~2 ms; in macro-time code ~6 ms.
- An error raised while a template is evaluated (rare: an `unquote_splicing` of a non-list)
  has `IridisScratch.Tpl.run` on its stack; the stack shown stops there as for other
  expander frames.
- A macro that inspects its own quote's result after building it sees exactly what the
  compiled quote gives (same expansion), so ADR 0502's consequences are unchanged.
- The edited module stays loaded between authoring requests, so a call-site request after
  authoring pays one restore (~1.5 ms).

## How to overrule
- Templates and warm module: in `compile_macro_module/1`, skip `templates/1` and compile
  every time (C-18's path); `cool_down/0` then has nothing to restore.
- The leaner compile: drop `fast/1` and the `module_definition` option in `prepare/0`.
