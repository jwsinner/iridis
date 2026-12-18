# 0007 — Work order for the first session, and the Windows demo

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** lead agent (Claude) under spec §13.0 · **Tickets:** A-01, A-04, A-07, A-10, A-13

## Context
The founder asked for a working demo to test on a Windows machine after one overnight
session, with at most three agents working in parallel. tickets.md §10 orders Phase A as
A-01 → (A-02, A-07, A-11a) → (A-03, A-08, A-10) → A-04 …, with the GUI spike (A-04) after the
performance harness (A-02) and comparator baselines (A-03). Development happens on Linux; the
machine has no Windows toolchain and no display.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Strict §10 order: harness and comparators before any GUI | Best measurement discipline up front | No runnable app for days | — | No Windows demo by morning (fails the founder's request) |
| B. Demo-first: A-01, then A-07 and A-10 (core crates the GUI needs) in parallel with frontend research, then the A-04 spike shell grown into the demo; A-02/A-03 next | Core hot crates are still built to §3.3/§3.4 (speed-of-light docs, benchmarks, lint rules); end-to-end gating comes a session later | Runnable app early; real use surfaces problems faster | Demo gets attention it wouldn't get in a spike | Spike code is promoted rather than deleted if the frontend wins A-06 |
| C. Throwaway demo outside the ticket structure | — | Fast | Possibly better | Work that doesn't count toward any ticket; violates "spike code that fails is deleted, not kept" in spirit |

## Decision
Option B. Parallel lanes for the first session (≤ 3 agents):
1. Frontend research (inputs to A-04/A-06) → then the A-04 GPUI spike shell, grown into the demo.
2. A-10 structural index, including a highlighting API and the sample project fixture.
3. A-07 owned-process supervision and PTY.
A-02 (harness), A-03 (comparators) and A-08 (toolchain) follow in the next lanes that free up.

The Windows demo is built by a hosted `windows-2025` GitHub Actions job (ADR 0005) and
published as a prerelease asset on the private repository, because this machine can't build
or run Windows GUI binaries.

## Reasoning
Performance stays first: the crates the demo depends on (ide-index, ide-proc) are the hot
crates and are built under the full §3.3/§3.4 rules now; what's deferred is the end-to-end
measurement harness, which needs a GUI shell to measure anyway (A-13 depends on A-04). Developer
experience: a runnable app is the fastest feedback loop for everything after it. The demo's
scope is what A-04 must exercise regardless: window, file tree, editor with Elixir highlighting,
outline from the structural index.

## Consequences
- A-04's spike shell becomes `crates/ide-ui` immediately instead of `spikes/gpui/`, provided the
  research doesn't rule GPUI out. If A-06 later picks Tauri, `ide-ui` is replaced; the core
  crates are unaffected (T9).
- The demo is a spike, not the alpha: it carries no stability promise, and its gaps are listed
  in its release notes.

## How to overrule
Return to the §10 order: the demo is frozen and A-02/A-03 run before any further UI work.
