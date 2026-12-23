# 0802 — Phoenix requests group by request_id; Ecto queries fold; the same query three times is an N+1 hint

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for O-01, under spec §13.0 · **Tickets:** O-01 · **Related:** ADR 0791, ADR 0800

## Context
Phoenix logs `GET /path`, `Processing with …`, `Parameters:`, `Sent 200 in 3ms` (with
`request_id` metadata when configured), and an error after "Sent 500". Ecto logs `QUERY OK
source="x" db=1.2ms`, the SQL with params, and a `↳ caller` line. The ticket wants one row
per request (verb, path, status, time) that expands to params, logs and queries; requests
that raised red and opening the error; queries folded to a count and DB time; and an N+1
hint for the same query repeated in one request.

## Decision
- Entries with the same `request_id` join the request's group (512 open groups kept);
  without request ids nothing is grouped. The request row shows verb, path, status (tone
  by class) and duration; queries are summed ("6 queries · 12.3 ms DB") into one foldable
  row, the error entry is linked (`RequestInfo::error`) and the row is red; clicking a
  request that raised opens it and its error.
- A query's key is a hash of its SQL text without the bound parameters (Ecto prints values
  as `$1` placeholders followed by a `[…]` list, which is dropped). The same key 3 times (`N_PLUS_ONE`) in one request gives the `N+1` badge
  and a hint row naming the table and the first caller
  ("Possible N+1: the same query on reviews ran 5 times … Preload the association").
- `Parameters:` is a term field (ADR 0793), masked.

## Alternatives considered
- **Group by time proximity without request ids.** Rejected: concurrent requests
  interleave; a wrong group is worse than none.
- **N+1 at 2 repeats.** Rejected: a list and a detail query of one table are common and
  fine; the corpus's preload case has 2 queries and must not be flagged.

## Why
Matches what Phoenix and Ecto print on both recorded versions; no hint on the preload
case, a hint on the N+1 case (6 queries, 5 repeated).
