# 0230 — Hex API client: hex.pm's public JSON API over ureq (ide-lsp's TLS split), a `Transport` seam with recorded responses

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-11/C-12, under spec §13.0 (lead agent reviews) · **Tickets:** C-11 (used by C-12, C-13)

## Context
PK-01 / W12 steps 2–3: search public Hex packages by name and description; show releases,
description, links, licence, downloads, installed status and retirement status, with the
source and fetch time. Spec §9.2 allows Hex search and docs browsing in **untrusted**
projects, so nothing may execute project code or the project's toolchain. Tests must not
depend on the network. No credentials, nothing personal in requests.

## Research
- **hex.pm API** (read from hexpm's own source, `lib/hexpm_web/api_spec.ex` and the API
  controllers, Apache-2.0, at commit `3403e0a` of the `phoenix-with-deps` fixture, ADR 0180;
  and checked live):
  - `GET /api/packages?search=…&sort=…&page=…&per_page=…` (≤ 100 per page; `sort` one of
    `name`, `recent_downloads`, `total_downloads`, `inserted_at`, `updated_at`); search is a
    wildcard on the name plus full text on the description, with `name:`/`description:`/
    `extra:` field syntax. Each item includes **all releases**, downloads, retirements,
    `docs_html_url`, `latest_stable_version` and `configs["mix.exs"]`.
  - `GET /api/packages/:name` adds owners (with e-mail addresses) and advisories;
    `GET /api/packages/:name/releases/:version` adds `meta.app`, requirements, the
    version-specific `docs_html_url`, retirement and the publisher (e-mail address).
  - A `User-Agent` with name and version is **required** (400 without). Unauthenticated
    limit: **100 requests/minute per IP**; `X-RateLimit-Limit/Remaining/Reset` on every
    answer, `Retry-After` on 429. `ETag` on lists and packages; `If-None-Match` gives 304
    (hexpm's own TODO says 304s still count against the limit). `cache-control: public,
    max-age=60`.
  - Measured (Linux, this machine, 2026-12-18): "http client" page of 30 = 294 KB, of 100 =
    773 KB, served uncompressed even with `Accept-Encoding: gzip`; 0.37–0.6 s per request.
- **Clients already in `Cargo.lock`:** ureq 3.6 in ide-lsp (ADR 0081: native-tls on
  Windows/macOS, rustls + ring + OS roots on Linux; no aws-lc, no CDLA webpki-roots);
  reqwest 0.12 only through the GUI's asset loader (async, tokio).
- **Alternatives to the JSON API:** `mix hex.search` runs the project's toolchain (needs
  trust, so it cannot serve untrusted projects; spec keeps it for documentation search †);
  the registry (`repo.hex.pm/names`, `/packages/:name`, signed protobuf) has names and
  versions but no descriptions, links, licences or downloads.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. hex.pm JSON API with ureq (ide-lsp's exact feature set), a `Transport` trait, a `RecordedTransport` for tests** | Network-bound; one agent reuses connections; nothing new to compile | Same TLS code as ide-lsp; tests replay recorded answers; a local fixture server works through `base_url` | All PK-01 fields in one or two requests | Dependent on hex.pm's API shape (fields optional, unknown ignored) |
| B. reqwest | Same on the wire | Pulls tokio/hyper into a sync core crate and its tests | Same | — |
| C. `mix hex.search` / Hex in the project | +VM boot (~0.3 s) per query | Needs trust | Not available untrusted (violates §9.2) | Runs project toolchain |
| D. Registry protobuf | Offline name search | Protobuf + signature verification | No descriptions/downloads/links | — |

## Decision
Option A.

- `HexClient` (`Send + Sync`, blocking; one per IDE): `search(query, page, sort)`,
  `package(name)`, `release(name, version)`. Names are checked against
  `^[a-z][a-z0-9_]*$` and versions parsed before any URL is built; query text is
  percent-encoded. `base_url` swaps hex.pm for a fixture server.
- Every answer is `Fetched<T> { value, provenance }`; `Provenance { url, fetched_at,
  origin: Network | Revalidated | Cache | Stale { reason }, timing { network, ide } }`.
- Types deserialize only what the IDE shows; every field optional or defaulted (missing
  metadata stays missing); owners, publishers and maintainers are not deserialized
  (personal data).
- `User-Agent: iridis/<crate version>`; `Accept: application/json`. Timeouts: resolve 10 s,
  connect 10 s, first byte 15 s, idle read 15 s; body ≤ 16 MiB; statuses returned as data.
- Rate limit: when `X-RateLimit-Remaining` reaches 0 no request is sent before
  `X-RateLimit-Reset`; a 429 blocks for `Retry-After` (default 60 s). Meanwhile cached
  answers are served as `Stale`, otherwise `ApiError::RateLimited { retry_after }`.
- Search: `per_page=30`, default sort `recent_downloads`; then a stable re-rank in tiers
  (exact name, name prefix, name contains, rest), skipped for field syntax (`name:x*`).
- Tests: `crates/ide-hex/tests/data/hex/` holds responses recorded once from hex.pm with
  `owners`, `publisher`, `maintainers`, e-mail and username fields removed; live checks are
  `#[ignore]`.

## Reasoning
1. Performance: the client adds ~0.5 ms over the network for a 30-package page (ADR 0235);
   30 rather than hex.pm's 100 cuts the transfer from 773 KB to 294 KB and the parse from
   1.4 to 0.5 ms while a screenful of results is ~10 rows. 2. Developer experience: one
   HTTP stack for the workspace, deterministic tests, and no process or toolchain means it
   works in untrusted projects and in headless tests. 3. UI polish: provenance on every
   result lets the GUI label "hex.pm · fetched 2 min ago" or "offline · cached 3 h ago";
   exact-name-first ranking puts `jason` first when the user types `jason`.

## Consequences
- Downloads drive the default order, which the spec says are not a quality signal: the GUI
  shows the sort ("by recent downloads") and offers the other sorts.
- If hex.pm changes field names, values go missing (labelled), they don't fail decoding.
- The GUI debounces typing (checklist in `crates/ide-hex/README.md`) to stay far below
  100 requests/minute.

## How to overrule
Swap the transport (`HexClient::with(Box<dyn Transport>, Cache)`); `PER_PAGE` and the
rank tiers are constants in `crates/ide-hex/src/api/mod.rs`.
