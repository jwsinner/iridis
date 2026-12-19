# 0584 — No optimistic echo in the macro panel: the confirmed expansion is already within the budget

**Status:** accepted
**Date:** 2026-12-19 · **Decided by:** the C-18b agent, on the lead's conditional rule · **Tickets:** C-18b

## Context
C-18b's scope had an optimistic same-frame echo. An edit to literal code in a `quote` body
would be patched into the output at its known ranges (ADR 0503's marks), shown as
provisional, then reconciled with the real expansion.

Mid-ticket, the lead made the echo conditional, from the founder's point. 500 keys per
minute is one key every ~120 ms, so a confirmed key → panel update in ≤ 50 ms keeps up with
any realistic typist. The rule: if the confirmed p95 is ≤ ~50 ms on library and phoenix on
a quiet-to-moderate machine, do not build the echo, and record the decision and its numbers
here. Build it only if the numbers miss.

## Numbers
From ADR 0583 (the `IRIDIS_PERF_MACRO` driver, release, the confirmed answer), confirmed
`key_to_panel` p95:

| Fixture | software, load ~3–7 | software, load ~9 | software, load ~15 | Intel (32 ms tick), load ~9 |
|---|---:|---:|---:|---:|
| library `defconst` | 20.5, 21.1 | 20.8, 21.0 | 20.5 | 37.9 |
| phoenix `controller/0` → `use ShopWeb, :controller` | 20.3, 20.6 | 20.8–21.7 | – | 36.7 |

- Every run is under 50 ms, on both fixtures. The worst single key of all runs was 48.8 ms,
  on Intel with its 32 ms software-WSI tick.
- The work without the tick wait is 11–12 ms p95 on software.
- Bursts of 20 keys at 8 and at 15 keys/s end 10–24 ms (p95 ≤ 41) after the last key. Every
  key got its own answer, and none queued.
- The edit is in the `quote` body, which an echo would have covered. An edit in macro-time
  code (a full module compile) costs the VM ~6.5 ms instead of ~2.3 ms (ADR 0582), so about
  25 ms key → panel. The echo would not have covered that case anyway.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Risk |
|---|---|---|---|---|
| **A. No echo: show only confirmed expansions** | p95 ~21 ms key → panel; the panel trails the key by at most one 60 Hz frame | Nothing to maintain | No provisional state to style; never wrong | None new |
| B. Echo literal quote-body edits (the ticket's first plan) | Same frame as the key: one tick (~16 ms) earlier than A at most | A text patcher over the marks, provisional styling, reconcile without flicker, tests for every mark shape | A provisional look that is wrong for a few ms when the macro reformats the code (`mix format`-style printing, aliases resolved); reconciliation must not flicker | Mismatch between the patch and the printed AST: the printer re-lays out lines, resolves aliases, and drops parentheses |

## Decision
A: no echo. The confirmed path already meets the ticket's target with 2.4× headroom. The
user sees the real expansion one frame or less after the keystroke shows in the editor. An
echo would save at most one tick, at the cost of a provisional state that can be wrong.

## Consequences
- The ticket's echo acceptance line ("an echoed keystroke appears in the panel in the next
  frame") does not apply. The confirmed expansion lands, p50, in the frame after the key's
  (19 ms after the key on a 16 ms tick), and within ~21 ms at p95.
- There is no echo metric in `perf/budgets.toml` (ADR 0583).
- The panel's look does not change; the C-18 screenshots stand.

## Revisit when
- `macro.expand` p95 goes over ~35 ms on the fixture with the window uncapped.
- Users edit macros whose modules take a full compile on every key, and that compile
  outgrows ~30 ms. A literal echo would not help there, but a per-function compile might.
- A display slower than 60 Hz becomes a target (a 30 Hz remote desktop doubles the tick
  share).
