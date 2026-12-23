# 0640 — Evaluate and trace: helper methods 0x0360–0x0365, capability bit 8, one module that reuses DBG-05's evaluator and DBG-07's trace engine

**Status:** accepted
**Date:** 2026-12-22 · **Decided by:** implementing agent for C-20, under spec §13.0 · **Tickets:** C-20 · **Related:** ADRs 0100–0103 (helper protocol, markers, masking), 0525 (DEBUG range), 0500 (scratch bit 7), 0571 (DBG-05 evaluator), 0605 (DBG-07 trace engine), 0641–0648

## Context
C-20 evaluates a selection in the running app, an IEx session or the scratch VM, and
traces a function's calls there. The brief says to reuse DBG-05's
`iridis_dbg_eval:eval/3` and DBG-07's `iridis_dbg_trace`, and to number methods
0x0360–0x036F and events 0x0460–0x046F. A new capability bit is the next free one
after bit 7. Evaluation and tracing must work on OTP 27+ and without `+D`. The
debugger's own methods (0x0301–0x03FF) need `+D` and OTP 29.

## Research
- **The helper's routing** (`iridis_helper.erl`) sent all of 0x0301–0x03FF to the debug
  agent (`?IS_DEBUG`). That agent exists only under `+D`. So a live method in that range
  had to be carved out *before* the debug check, or it would answer NOT_SUPPORTED in
  every ordinary run.
- **DBG-05's evaluator** runs Elixir source with a file, module and line environment
  (aliases, imports, requires and uses of the module in scope at the line). It runs in a
  new process with a deadline, and has no dependency on the debugger. It needed two
  small changes:
  - the buffer's text instead of the file on disk (`env/4`, unsaved edits);
  - a syntax error's line and column.
- **DBG-07's trace engine** (`iridis_dbg_trace`) already owns an OTP 27+ trace session,
  with rate and backlog guards and secret masking (ADR 0605). Its call history is per
  *process*. A per-*function* call trace is a new kind of recording inside the same
  engine, not a second tracer.
- **The term layer** is shared by STATE, DEBUG and SCRATCH: markers, `bound/2`,
  `is_secret/1`, and `iridis_dbg_vars` for bounded, masked previews and paths. TermPart
  plus `TermView<TermPart>` (ADR 0577) already page a debugger value lazily on the host.

## Decision
1. **A module of its own, `iridis_helper_live`**, loaded in every helper deployment
   (BEAMS list: 19 files). `iridis_helper` routes `?IS_LIVE` (0x0360–0x036F) to it before
   `?IS_DEBUG`, and `?IS_DEBUG` excludes the range.
2. **Capability bit 8 (256), `CAP_LIVE`**, advertised when the `trace` module exists
   (OTP 27+). Evaluation itself would work on older OTPs, but the project's floor is 27
   and one bit for both keeps the host simple. The host requires the bit before any live
   request (`RuntimeClient::require`).
3. **Methods** (requests only; no events were needed, ADR 0644):

   | ID | Name | Params | Answer |
   |---|---|---|---|
   | 0x0360 | EVAL | `source` ≤ 64 KiB, `file`, `module` (existing atom only), `line`, `text` ≤ 4 MiB, `timeout` (5 s default, ≤ 60 s), bounds | `#{ok => true, value, truncated, masked, remaining, preview, us, handle, total_us}` or `#{ok => false, kind, message, line?, column?}` |
   | 0x0361 | EVAL_VALUE | `handle`, `path`, `offset`, bounds | a TermPart (bounded, masked) |
   | 0x0362 | EVAL_RELEASE | `handles` (list) or `all` | `#{released => N}` |
   | 0x0363 | TRACE_START | `module`, `function`, `arity?`, `max_calls` (100, ≤ 1000), `max_ms` (30 s, ≤ 300 s), `max_rate` (1000/s), `preview` (480 B) | `#{id, functions, loops, max_calls, max_ms, setup_us}` |
   | 0x0364 | TRACE_STOP | `id` | the trace's summary |
   | 0x0365 | TRACE_READ | `id`, `after` (revision), `limit` (200), `wait` (≤ 10 s) | a page: `#{id, rev, more, state, reason, calls, seen, max_calls, max_ms, pending, elapsed_us, entries, offset_ns}` |

4. **Values stay in the VM.** An EVAL runs in a *keeper* process: it evaluates with
   `iridis_dbg_eval:eval/3` (secret test `iridis_helper_term:is_secret/1`), answers a
   bounded first view, and keeps the value for EVAL_VALUE.
   - The keeper is registered in the connection's cache ETS as `{live_value, Handle}`.
   - It monitors the connection process, so nothing outlives the session.
   - At most 32 keepers per connection; the 33rd stops the oldest.
5. **Host strings never become atoms** (ADR 0525; the gated import audit
   `helper_never_imports_distribution_or_cookie_functions` checks that the helper imports
   no `binary_to_atom` or `*_existing_atom`). Names are found among what exists, which
   yields the atom:
   - a module is a loaded one (`erlang:loaded/0`, ~0.4 ms), else a `.beam` of that name on
     the code path (`iridis_dbg_channel:module_atom/1`, `beam_lib:info/1`);
   - EVAL caches the hit in the connection's cache table, so the next evaluation in the
     same module costs one ETS lookup;
   - TRACE_START loads the module (`code:ensure_loaded`), then takes the function from
     `M:module_info(functions)`.
6. **Host API** in `ide-runtime::helper::live`:
   - `RuntimeClient::evaluate`, `eval_value`, `eval_release`, `trace_start`,
     `trace_stop`, `trace_read`;
   - decoders `decode_eval`, `decode_trace_page`;
   - the `CallLog` fold.

   The helper beams are built with OTP 27 (`cargo xtask helper`; `--check` passes).

## Alternatives considered
- **Evaluate through the debugger's EVALUATE (0x030x).** Rejected: it needs `+D` and OTP
  29, and runs in a paused frame. C-20 evaluates in a running app with no debugger.
- **A second evaluator for the live path.** Rejected: the brief says reuse. DBG-05's
  already resolves the module environment, masks secrets and enforces deadlines.
- **Return the whole value, no keeper.** Rejected: a 10 MB term would cross the wire, and
  the host would have to bound it again. A keeper costs one process per result (≤ 32),
  and paging reuses TermView's fetch requests unchanged.
- **One capability bit per feature (eval, trace).** Rejected: both ship together, need
  the same OTP floor, and a single bit keeps the negotiation one check.

## Consequences
- An ordinary Run, Run in IEx and the scratch VM all answer live methods; nothing needs
  `+D`.
- `docs/protocol/runtime-helper.md` lists the methods and bit 8.
- 0x0366–0x036F and events 0x0460–0x046F stay free.
