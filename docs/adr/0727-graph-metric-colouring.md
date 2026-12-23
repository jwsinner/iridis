# 0727 — Colour by metric from the shared process table, on a log scale with a palette ramp

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for E-06, under spec §13.0 · **Tickets:** E-06 · **Related:** ADR 0451, E-02

## Context
"Colour by metric (memory, reductions/s, mailbox) with legend."

## Decision
- **Data.** The values come from the service's process table, the same request as the
  PROCESSES tab (loaded when colouring is turned on, an explicit action). Reductions per
  second are the difference between the last two tables over the time between them; the
  first table gives no rate, and the legend says "a rate needs two samples".
- **Honest gaps.** The table lists 2,000 processes. Nodes without a sample keep their
  neutral card, and the legend counts them ("1,203 without a sample").
- **Scale.** Values are bucketed on a log scale between the lowest and highest sample in
  view, five steps: memory and rates span orders of magnitude, so a linear scale would
  colour everything but one process the same.
- **Ramp.** `design::palette::heat(dark)`: five steps from cool blue to red, tuned per
  theme so the card tint (32 %) and the stripe read on both. The legend shows the ramp,
  the range in units (KB, /s, messages) and the missing count.
- Dot level (zoomed out) colours each dot by its bucket, so hot spots show from afar.

## Alternatives considered
- **A per-node sample request.** 10,000 requests, and spec §8.8.2's no-background
  sampling.
- **Linear scale.** One large process (the code server) would wash out the rest.
- **Viridis or another published ramp.** Fine for plots; on a card it fights the status
  colours (green running, amber restarting). The chosen ramp stays clear of them where
  it matters.
