# 0798 — Records align with the console's text by first line and line count; the text keeps the order

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for O-01, under spec §13.0 · **Tickets:** O-01 · **Related:** ADR 0797, ADR 0791

## Context
The console's text arrives through the pipe; handler records through LOG_READ. Either can
be first. The ticket says structure comes from the handler, and the text recogniser must
give the same entries for the recorded cases.

## Decision
- The text is the source of entries in both cases; a record **refines** the entry whose
  first line equals the record's first line (ANSI-cleaned): source `Handler`, its level,
  `request_id` (regrouping the request), and handler facts (application, module,
  file/line, pid, state and last message terms).
- **Record first:** it waits in `pending` (4,096 kept); a Logger header that matches one of
  the next 64 pending records takes it, and its line count *forces* the entry's length
  (a message whose body looks like a new entry stays one). Records before the match were
  never printed (a level, the default handler's drop mode) and are dropped and counted.
- **Record late:** it looks forward from the entry after the last match, through 512
  entries, for a text entry with that first line, and refines it in place; if that entry
  is still open and shorter, it is extended by the difference. A line-count mismatch on a
  closed entry is counted, never replayed.
- Stats (`records_first`, `records_late`, `records_mismatched`, `records_dropped`) are
  kept for the tests and logs.

## Alternatives considered
- **Entries from records, text attached.** Rejected: entries would move when records
  arrive late, and plain runs would behave differently from instrumented ones.
- **Sequence numbers in the console text.** Rejected: changes what the app prints.
- **Match the newest entry with the same first line.** Rejected after the offline test: a
  flood of identical lines matched out of order; records come in order, so the search
  goes forward from the last match.

## Why
Same entries with or without the helper (the gated test checks this on 1.19.7 and 1.20.5,
records first and late), and no flicker: a late record never reshapes the list.
