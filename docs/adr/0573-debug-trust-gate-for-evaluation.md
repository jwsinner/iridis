# 0573 — Trust: the host gates evaluation, and the engine is off until told

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-05, under spec §13.0 · **Tickets:** DBG-05 · **Related:** G9, ADRs 0526, 0570

## Context
Evaluation, conditions and log points run user-typed code in the app's VM and let the
parser create atoms. G9: only in trusted folders. The trust state lives in the IDE
(`ide_mix::TrustStore`); the engine runs in the app.

## Decision
Both sides:
- **Host.** `SessionConfig::trust` holds the project's `TrustedProject`. While it is
  valid the session sends DEBUG_OPTIONS `evaluate => true` at every attach, before the
  breakpoints. Without it, `evaluate` and options with a condition or a log message fail
  at once with `EVALUATION_OFF`, and a stored breakpoint with such options is not sent.
  The worker checks the token every round: once revoked it sends `evaluate => false`
  first, ahead of anything queued.
- **Engine.** Evaluation is off when the agent starts. EVALUATE and breakpoints with a
  condition or a log message are refused with `evaluation_off` until DEBUG_OPTIONS turns
  it on. Hit counts and variable pages need no evaluation.

## Consequences
- A host that forgets the trust cannot evaluate by accident; an engine attached by another
  client stays inert unless that client opts in.
- An older engine answers DEBUG_OPTIONS with UNKNOWN_METHOD: evaluation stays
  `EvalGate::Waiting` and nothing is evaluated.
