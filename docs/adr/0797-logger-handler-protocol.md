# 0797 — The helper's Logger handler: methods 0x03E0–0x03E2, capability bit 9, polled reads

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for O-01, under spec §13.0 · **Tickets:** O-01 · **Related:** ADR 0798, ADR 0799, `docs/protocol/runtime-helper.md`

## Context
In an instrumented run the ticket wants structure from a Logger handler the helper
installs. The helper protocol is framed request/response with events; allocations for
O-01 are methods 0x03E0–0x03EF, events 0x04E0–0x04EF and the next free capability bit.

## Decision
- Module `helper/src/iridis_helper_log.erl`, capability **512 (bit 9)**, `CAP_LOG` in
  `ide-runtime` (additive; in `channel_config`'s capabilities).
- **LOG_START 0x03E0** installs handler `iridis_helper_log` with the default handler's
  level, filters and filter_default, and starts the collector
  `iridis_helper_log_collector` (monitors the connection). **LOG_READ 0x03E1**
  `{after, limit ≤ 4096, wait ≤ 10 s}` long-polls the records after a sequence number,
  answering within 20 ms of the first new one. **LOG_STOP 0x03E2** removes both.
  0x03E3–0x03EF are reserved.
- **Events 0x04E0–0x04EF are reserved and not sent**: the host asks for records, so a
  flood costs the host nothing it did not ask for, and the event router is unchanged.
- The handler formats each event with the **default handler's formatter as it is at that
  moment** (one ETS lookup): Elixir's Logger replaces it after the helper loads, and a
  copy taken at LOG_START produced OTP's `=PROGRESS REPORT====` text instead of the
  console's (found by the gated test). Per record: the first line (≤ 4096 bytes), the line
  count, level, `request_id`, `application`, `mfa`'s module, file/line, pid, and for
  reports their kind.
- Backpressure: the handler drops (and counts) when the collector's queue has 5,000
  messages; the collector keeps a ring of 20,000; `nosuspend` sends; every step is
  wrapped so nothing raises into the logging process.
- The host (`readable::feed::HandlerFeed`) starts it on attach, polls 512 per read with a
  2 s wait, and stops on drop. Without the capability or when install fails, the text
  recogniser alone gives the entries.

## Alternatives considered
- **Push events per record.** Rejected: a 50k-line flood would be 50k events through the
  router the runtime view shares; polling batches naturally.
- **A Logger backend / formatter replacement.** Rejected: changes what the console prints;
  the handler only observes.
- **Send the formatted text.** Rejected: doubles the flood over the channel; the first
  line and count are enough to align with the console's text (ADR 0798).

## Why
Lowest cost for the VM and the host, no change to what the user's app prints, and the
existing protocol shape (request/response, capability-gated).
