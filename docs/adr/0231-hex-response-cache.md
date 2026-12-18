# 0231 — Hex response cache: raw bodies per URL on disk, freshness 10 min / 24 h, ETag revalidation, stale answers when offline or rate-limited

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-11/C-12, under spec §13.0 (lead agent reviews) · **Tickets:** C-11

## Context
PK-01 needs fetch time with every result; §9.2: offline, everything except Hex and remote
docs works, and the IDE should degrade, not fail, when hex.pm is unreachable. hex.pm limits
unauthenticated clients to 100 requests/minute per IP (ADR 0230); a package panel opened
twice should not cost two requests.

## Research
- hex.pm sends `cache-control: public, max-age=60` (CDN-oriented), `ETag` on lists,
  packages and releases, `Last-Modified` on packages/releases. A 304 has no body.
- Release metadata is immutable except `retirement` and `has_docs`; package metadata
  changes on each publish (new release, downloads update daily).
- Raw-body parse cost: 0.39 ms for a 294 KB search page in a release build (ADR 0235), so
  keeping parsed values in memory would save < 0.4 ms per repeat; not worth a second
  representation.
- Other cache layouts in the workspace: the probe's content-addressed files under the OS
  cache dir (ADR 0133), Expert's per-version directory (ADR 0081).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Memory map (64 entries) over one file per URL (`v1-<xxh3(url)>.cache`: JSON header line + raw body), fresh 10 min (search, package) / 24 h (release), then `If-None-Match`; stale served on failure** | Repeat views: no request, < 0.6 ms; reopening the IDE reads disk | One small module; files are inspectable; header has the URL so collisions are detected | Instant panels; "offline · fetched 3 h ago" instead of an error | Up to 1,000 files (~100 MB worst case at 0.3 MB each; typical entries 5–50 KB) |
| B. Honour `max-age=60` exactly | Re-request after a minute | Same | Panels refetch constantly | Rate-limit pressure |
| C. Memory only | Same while running | Simplest | Nothing offline after restart | — |
| D. SQLite | Indexed | New dependency, C code | Same | — |

## Decision
Option A.

- Directory: `$XDG_CACHE_HOME/iridis/hex` or `~/.cache/iridis/hex` (Linux),
  `~/Library/Caches/Iridis/hex` (macOS), `%LOCALAPPDATA%\Iridis\cache\hex` (Windows),
  matching the probe cache's base (ADR 0133). Writes are temp file + rename; disk errors
  are ignored (the cache is an optimisation). Beyond 1,000 files the oldest 10% plus the
  excess are removed.
- `Freshness { search: 10 min, package: 10 min, release: 24 h }` (overridable). Within it the
  cache answers (`Origin::Cache`) with the **original** fetch time. After it, a conditional
  request: 304 → `Revalidated` (fetch time = now), 200 → `Network`. 404 is cached as well
  (a package that does not exist stays "not found" for the window).
- On transport failure, 429 or 5xx with an entry present: `Origin::Stale { reason }` with
  the entry's fetch time; without one, the error.
- The clock is injectable for tests.

## Reasoning
1. Performance: no request for anything seen in the last 10 minutes; one cheap 304 after
   that; parsing raw bodies costs less than 1 ms. 2. Developer experience: a few dozen lines,
   no database, files readable with `head -1`. 3. UI polish: the panel opens instantly
   on a revisit and still shows something truthful offline, always with its age.

## Consequences
- A release published in the last 10 minutes may not appear until the window passes; the
  GUI offers "Refresh" (call with `Freshness` zero or clear the entry: a follow-up adds
  `HexClient::refresh(url)` if the GUI needs it).
- Cache size is bounded by count, not bytes.

## How to overrule
Change `Freshness::default()` or `DISK_ENTRIES`/`MEM_ENTRIES` in
`crates/ide-hex/src/api/{mod,cache}.rs`; `Cache::new(None)` is memory-only.
