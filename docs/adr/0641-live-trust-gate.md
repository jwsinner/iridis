# 0641 — Evaluate and trace need the folder's trust token per request; stop, read and release do not

**Status:** accepted
**Date:** 2026-12-22 · **Decided by:** implementing agent for C-20, under spec §13.0 · **Tickets:** C-20 · **Related:** G9, ADRs 0130–0135 (trust), 0573 (DBG-05 evaluation gate), 0640

## Context
"An untrusted folder runs nothing." Evaluating runs the user's code in their VM, and a
trace makes the VM record call arguments. Both must be impossible from an untrusted
folder, including after trust is revoked while a VM still runs.

## Research
- **Untrusted folders start no VM** (`ProjectServices::mix_context` refuses, and
  `RuntimeRun::start` takes a `TrustedProject`). So in practice there is no client to send
  to. But a folder can be revoked while its run lives (the revoke dialog stops runs, but
  not instantly), and the scratch VM is shared with the macro viewer.
- **DBG-05 (ADR 0573)** gates conditions, log points and the console on an `EvalGate` the
  UI derives from trust. That is a UI-level check.
- **`TrustedProject::is_valid()`** is a cheap atomic read and turns false the moment the
  store revokes the grant.

## Decision
1. **The host API takes the grant.** `evaluate`, `eval_value` and `trace_start` take a
   `&TrustedProject`.
   - Before encoding anything they check `is_valid()`, and answer the new
     `RuntimeError::Untrusted` when it is not.
   - Nothing is sent.
2. **What only reads or stops needs no grant:** `trace_stop`, `trace_read` and
   `eval_release`. Stopping must always be possible; revoking trust stops traces too.
3. **The UI checks first and says why.** With no valid token, Evaluate Selection draws a
   card saying "This folder is not trusted: trust it to evaluate code in the app", and
   Trace Calls posts a notice. Revoking trust (`live_trust_changed`) fails a waiting or
   running evaluation and stops every trace.
4. **Tested in the gated suite** (`untrusted_folder_runs_nothing`):
   - a revoked grant makes `evaluate` and `trace_start` return `Untrusted`;
   - a `File.write!` marker expression creates no file;
   - `launch_in` with the revoked grant refuses within 2 s;
   - re-trusting makes the same expression run.

## Alternatives considered
- **UI-only gate (as DBG-05).** Rejected: the shared scratch VM and a run that outlives
  revocation make a host-library check the safer place. It costs one atomic load.
- **Gate in the helper (send the grant).** Rejected: the helper cannot verify a host
  token, and the VM is the user's own; the host is the trust boundary (G9).
- **Gate stop and read too.** Rejected: a trace started while trusted must be stoppable
  after revocation, and reading recorded entries runs no user code.

## Consequences
- `RuntimeError::Untrusted` is a new variant: "this folder is not trusted: trust it to
  run code in the app".
