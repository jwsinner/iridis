# 0580 — The macro viewer follows every edit: latest wins, one request in flight and one queued, no typing pause

**Status:** accepted
**Date:** 2026-12-19 · **Decided by:** the C-18b agent · **Tickets:** C-18b (supersedes the pause in ADR 0504)

## Context
The founder: "there is a delay between typing a character in a macro definition and seeing
that character show up in the preview. Is there any way we can make that feel real-time?"
C-18 measured key → panel p95 at ~310 ms, of which 200 ms was a fixed typing pause
(`MACRO_PAUSE`, ADR 0504). The pause was chosen when an expansion cost 15–50 ms in the VM
(and 30–48 ms to apply under Xvfb), so that a burst of keys would cost one expansion. C-18b
makes both cheaper (ADRs 0581, 0582); the pause is then most of the delay.

The founder's arithmetic (2026-12-19): 500 keys a minute is one key every ~120 ms. If a
confirmed update takes ≤ 50 ms, the panel keeps up with any realistic typist.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| A. Keep a pause, shorter (50–80 ms) | Fewer VM requests during typing | Still a fixed delay on every key | Lags by the pause plus the work |
| B. Send on every edit; the service's newest-wins cancels the one in flight (C-18's service policy) | A burst cancels request after request: while typing faster than one expansion, nothing arrives | Simple | Panel freezes while typing, then jumps |
| **C. Latest wins with one in flight and one queued** | At most one request in the VM; the queued one is built when sent, so it is always the newest | Small state machine in the workspace | Panel updates once per expansion while typing, and lands on the final text right after the last key |
| D. Send every edit, no gating, let them queue | VM work grows with typing speed; answers arrive late and stale | — | Lags behind more the faster you type |

## Decision
Option C (`crates/ide-ui/src/workspace_macro.rs`):
- An edit, a cursor move or another tab (`Workspace::macro_edited`) sends a request **at the
  end of the current turn of the event loop** (a spawned task), unless one is in flight. Then
  it only sets `queued`. Several keys handled in one turn send once; the keystroke itself
  pays a flag check and at most one task spawn per turn, and only while the panel is open.
- The queued request is a flag, not a stored request: when the answer to the request in
  flight is applied, `macro_fire` reads the buffer as it is then and sends it. So at most one
  request is in flight and at most one is waiting, and the waiting one is always the newest
  text.
- **Stale answers are shown.** An answer for an older version of the buffer is applied (it
  is newer than what the panel shows) and then the queued request goes out. The source marks
  (ADR 0502) are drawn only for an answer made from the current text, as before.
- **Generations** stay as they were: the service generation drops messages of a replaced VM
  or folder, and the request serial drops any answer that is not for the request in flight.
- **Overdue requests.** A request in flight longer than `SUPERSEDE_AFTER` (1 s; normal
  expansions take 2–30 ms, ADR 0582) is superseded by the next edit: the service cancels it
  (the helper kills its worker, ADR 0500). A macro that loops does not hold the panel until
  its 5 s deadline.
- The C-18 key `(path, version, mode, cursor or example)` check is unchanged: a cursor move
  inside one call sends nothing.
- The service's own newest-wins (drain the queue, cancel the one in flight on a newer one)
  stays as a second line of defence; with C, it only acts on overdue requests and on explicit
  actions (another depth, another example, Restart).

## Consequences
- Key → panel loses the 200 ms pause. While typing faster than one expansion, the panel shows
  every finished expansion and then the final one; a 20-key burst costs about one request
  per expansion time, never one per key (the driver checks `superseded == 0`, ADR 0583).
- The VM now works during typing, not only after it. It runs at one request at a time, so it
  costs at most one core of the scratch VM while keys arrive, and nothing when typing stops.
- `MACRO_PAUSE` is gone; the driver reports `key_to_panel` against the confirmed answer.
- The editor's keystroke path is unchanged while the panel is closed (`macro_edited` returns
  at its first line, as in C-18).

## How to overrule
Reintroduce a pause: in `macro_edited`, arm a timer instead of the end-of-turn task (C-18's
code, `MACRO_PAUSE`), keeping the in-flight gate.
