# 0729 — Live graph: restart flashes with the previous PID, exit reasons from the console, opt-in auto-refresh

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for E-06, under spec §13.0 · **Tickets:** E-06 · **Related:** E-02 (restarts, previous PID), ADR 0292

## Context
"Restart flash with count and previous PID; crashed red with exit reason on hover;
refresh manual or interval (off by default, ≤ 1/s, incremental)."

## Decision
- **Restart flash.** When a refresh shows a node (same key) with more restarts than the
  model before it, the card glows amber and a ring grows out of it (1.4 s), and a callout
  above it says "restarted · N× this session · was <0.123.0>" for 5 s. Restart counts
  and previous PIDs come from the tree (E-02); the badge `↻ N` stays on the card.
- **Crashed.** An exited child's card is tinted red with a red status dot. The hover
  card shows its exit reason: the reason Logger printed for it in the run's console
  (`** (stop) …` / `** (RuntimeError) …` after "GenServer X terminating", "Task …
  started from …", state machines and plain processes), matched by registered name or
  PID; "killed from Iridis (:kill)" when the graph killed it; otherwise it says that a
  `:kill` or normal exit prints nothing. The console is scanned only for lines added
  since the last refresh.
- **Refresh.** Manual (the view's Refresh, or the tree's), or Auto-refresh every 1, 2 or
  5 s from the graph's toolbar: off by default, at most once a second, the incremental
  refresh, skipped while one is still running, and only while the graph is on screen.

## Alternatives considered
- **A helper event per exit (monitors on every child).** Precise reasons for `:kill` too,
  but a monitor per process and a new event type; Logger already reports the crashes
  people need explained.
- **Flashing every node whose PID changed.** A DynamicSupervisor's restarted child is a
  new node (ADR 0722) and fades in instead; counting restarts by key matches what the
  tree reports.
- **Auto-refresh on by default.** Spec §8.8.2: nothing is sampled unless asked.
