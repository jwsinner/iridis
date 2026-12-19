# 0526 — The debug engine is separable from Iridis: OTP-only modules, a plain-message API, one channel adapter

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-02 on the lead's instruction, under spec §13.0 · **Tickets:** DBG-02, DBG-03, F-02

## Context
The lead's constraint for DBG-02: the founder may later want other editors to use the
debugger, or to publish it as its own package (a licensing decision, F-02). The engine
must not be tied to the Iridis helper or its framed channel. The founder then decided
(2026-12-19, DBG-00 in tickets.md) that the debugger stays Iridis-only through the alpha:
no DAP adapter and no separate package, but the engine stays separable so that a later
release is cheap. This ADR is that separation; the DAP notes below are for that later
decision, not alpha work.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Engine modules depend only on OTP (kernel, stdlib, compiler); API = Erlang functions and messages with documented types; one adapter (`iridis_dbg_channel`) maps it to the helper channel** | Same as a fused design: the adapter is a term → ETF step the helper did anyway | Another transport is one more adapter; the engine is testable from any Erlang shell | — | Two names for the same thing (request atoms vs method codes) |
| B. Engine speaks the framed channel directly | Saves one function call | Tied to Iridis; a DAP adapter would have to parse our frames | — | Harder to publish |

## Decision
**A.**
- **Engine:** `iridis_dbg`, `iridis_dbg_guard`, `iridis_dbg_compile`, `iridis_dbg_table`,
  `iridis_dbg_vars`. Their remote calls are all to OTP (checked: `beam_disasm`, `beam_lib`,
  `code`, `compile`, `sys_coverage`, `v3_core`, `erl_debugger`, `erl_anno`, `lists`,
  `maps`, …). `Elixir.Kernel:inspect/2` is used only if loaded; otherwise previews use
  `io_lib`.
- **API:** `iridis_dbg:start(Owner, Opts)`, `request(Agent, Req, ReplyTo, Tag)` (answer
  `{iridis_dbg_reply, Tag, Result}`), `call/3`; events `{iridis_dbg_event, Agent, Event}` to
  the owner. Requests, results and events are documented in `docs/debug-protocol.md`
  (schema version 1). The engine never encodes bytes.
- **Options:** `secret`, the masking predicate (the helper passes its own list).
- **Adapter:** `iridis_dbg_channel` decodes method + ETF map into requests (host strings
  never become atoms), encodes results, errors and events, and bounds exit reasons.

**What a DAP adapter would need (not built).**
- A process that owns the engine and speaks DAP's JSON over stdio or TCP.
- **Threads:** each paused process is a DAP thread (`threads` lists `paused`); a STOPPED
  event becomes `stopped` with `allThreadsStopped: false`, which is DAP's non-stop.
- **Breakpoints:** `setBreakpoints` per source → set/clear by module and line; the
  module comes from the source path (the IDE's job today: E-04 links and `compile_info`).
  Our resolution maps to `Breakpoint.verified`/`line`/`message`.
- **Stack and variables:** `stackTrace` → FRAMES; `scopes`/`variables` → one scope per
  frame with our names, previews as `value`, lazy children through `variablesReference`
  (DBG-05's paths).
- **Continue/step:** `continue` → CONTINUE; `next`/`stepIn`/`stepOut` → DBG-04's requests.
- **Custom requests** for what DAP has no words for: mailboxes, callers about to time out,
  process-scoped breakpoints, crash and raise events, call history.
- **Cost:** a JSON codec and DAP's sequence/handle bookkeeping (≈ 800–1,200 lines of
  Erlang, or an Elixir package with Jason); one round trip per scope and variable list;
  the BEAM-only features would only work in editors that implement our custom requests.

## Consequences
- Publishing the engine means moving five modules and the protocol document, plus a
  licence decision (F-02). The `iridis_` prefix can be renamed then.
- DBG-03 onwards keep this split: new engine features add requests and events here, and
  the adapter maps them.
