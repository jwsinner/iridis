# 0500 — Macro expansion runs in a warm scratch VM through the runtime helper's scratch mode

**Status:** accepted
**Date:** 2026-12-19 · **Decided by:** the C-18 agent · **Tickets:** C-18

## Context
The macro viewer (C-18) has to run the project's macros: `use ShopWeb, :controller` calls
`ShopWeb.__using__/1`, an Ecto `schema` block calls `Ecto.Schema`'s macros, and in
authoring mode the unsaved buffer of the macro module itself has to be compiled. That is
running project code, so spec §8.8 and G9 apply: never in the IDE process, never in the
user's running application, only for trusted folders, and always killable. It also has to
be fast enough to follow typing (the ticket's pause-to-panel budget), so a VM cannot be
started per request: `mix run` of the library fixture takes ~0.6 s to boot here, a large
project several seconds.

What already exists: ide-proc's supervisor (every child is spawned and reaped through it),
`RuntimeRun` (starts a Mix command with the runtime helper injected through `ERL_AFLAGS`
and waits for it to attach over its channel, ADR 0340), and the helper's request/reply
protocol with per-request worker processes that the connection process kills on a
deadline or a CANCEL (`docs/protocol/runtime-helper.md`).

Options considered:
1. **Expand in Expert's node.** Expert 0.2.6 offers no execute command for it (its
   `initialize` result lists none, `crates/ide-lsp/src/caps.rs`), and loading an edited
   macro module into the language server's node would change what Expert sees for every
   other file. Rejected.
2. **Expand in the user's running app (RUNTIME's helper).** Needs a running app, and
   compiling an unsaved buffer into it changes the app the user is debugging. The helper
   the user's app gets is read-only by design (spec §8.8.4). Rejected.
3. **A dedicated scratch VM per project, kept warm while the panel is open.** Chosen.

## Decision
- **The VM.** `mix run --no-start --no-compile --no-deps-check --no-halt -e
  ':iridis_helper_scratch.loaded()'` in the project root, started by `RuntimeRun` (so the
  supervisor owns it, with the run's trust token) and with `IRIDIS_RUNTIME_SCRATCH=1`. It
  loads the project's compiled code and its dependencies' code paths and starts no
  application: no Repo, no endpoint, no supervision tree, nothing listening. It never
  compiles and never writes `_build`, so it takes no job-queue reservation; a project with no
  `_build` shows "Not Compiled Yet" with a Compile button instead.
- **Helper scratch mode.** The same helper beams, with a new module
  `iridis_helper_scratch` (additive: the existing modules' behaviour is unchanged). At boot
  the helper reads and unsets `IRIDIS_RUNTIME_SCRATCH`; only then does it advertise
  capability value 128 (bit 7, `CAP_SCRATCH`) and accept methods `0x0501 MACRO_PREPARE` and
  `0x0502 MACRO_EXPAND` (range `0x0500–0x05FF` routed to the scratch module; `0x03xx`
  requests, `0x04xx` events and bit 6 are DBG-02's DEBUG, ADR 0525). In every
  other VM, the user's runs included, the methods are UNKNOWN_METHOD and the bit is not
  sent. The host refuses to send them unless the bit was negotiated.
- **The expander** is Elixir source (`helper/elixir/iridis_scratch.ex`) embedded in the IDE
  and sent once per VM by MACRO_PREPARE, which compiles it in memory (idempotent by hash).
  The helper attaches while Elixir is still booting, so PREPARE first waits for the `-e`
  callback (`loaded/0`), which runs once Mix has loaded the project; without that wait the
  compile raced Elixir's own start (`ets:lookup(elixir_config, …)` badarg).
- **Requests** carry the caller (file + position, or a typed call) and, in authoring mode,
  the unsaved macro module. Short buffers go inline; longer ones (over 48 KiB) are written to
  a per-service scratch directory and sent by path.
- **Isolation per request.** Modules a request defines (the edited macro module, the
  caller's module while it is compiled for its environment) are purged and reloaded from the
  code path afterwards, and `ignore_module_conflict` is set, so every request sees the
  project's compiled code plus its own buffers only. Only `defmodule` forms of the caller
  are evaluated, never its top-level script code.
- **Kill switch.** Each MACRO_EXPAND runs in a helper worker with the request's deadline
  (default 5 s, clamped 0.1–60 s). On a deadline the helper kills the worker and the host
  stops the VM and boots a fresh one after answering "timed out" (a macro that loops may
  have left state behind). The service restarts a crashed VM on the next request, at most
  three times a minute; Restart the Scratch VM clears that limit.
- **Lifecycle.** One `MacroService` (a worker thread) per window, started only from
  `ProjectServices::mix_context` (trusted folder, toolchain known) and only while the panel
  is open. Changing folders, revoking trust, closing the panel and quitting stop it (quit
  waits for it, the others drop it without blocking the UI thread). Newest-wins: a request
  queued or in flight is cancelled when a newer one arrives.

## Consequences
- Expansions follow the code as compiled plus the open buffers: a macro module changed on
  disk but not recompiled is seen as compiled, unless it is the buffer being authored.
- One extra BEAM (~60–90 MB RSS for a Phoenix project) while the panel is open.
- `docs/protocol/runtime-helper.md` documents bit 7 (value 128) and the two methods.
