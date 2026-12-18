# 0326 — Hex in the GUI: one lazily built client, a PACKAGES navigator with debounced search, a recorded-responses switch for debug builds

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for the Phase C GUI, under spec §13.0 · **Tickets:** C-11/C-12 GUI (`crates/ide-hex/README.md` checklist steps 1–4, 9–10)

## Context
`ide-hex` provides a blocking `HexClient` (ureq, response cache, ADRs 0230–0231). The GUI
needs search, provenance, installed status and the installed list, without touching the
startup path and without more than one request per typing pause (hex.pm allows 100/min).

## Research
- Building the client sets up the HTTP agent and TLS configuration; nothing needs it before
  the user opens PACKAGES.
- The search panel (ADR 0161) debounces by replacing a timer task (dropping cancels).
- Recorded responses (`crates/ide-hex/tests/data/hex`, personal data removed) are served by
  `RecordedTransport::from_dir`; screenshots and offline demos need hex.pm answers without
  the network.
- Spec §9.2: hex.pm search and docs are allowed in untrusted folders.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `OnceLock<Arc<HexClient>>` built on the first background call; 250 ms debounce by timer replacement plus a request id (older answers dropped); list built when the page arrives** | Zero startup cost; ≤ 1 request per pause | One client, all calls on the background executor | Rows `name · version · description` + status, sort menu, More results, provenance and stale warning, Retry | — |
| B. Client in `main()` | Startup cost for every launch | — | — | Budgets |
| C. Search per keystroke | Request per key | — | Flicker | Rate limit |

## Decision
Option A. `hex_ui::client()`; debug builds read `IRIDIS_HEX_RECORDED=<dir>` to use the
recorded transport with no cache (release builds always use hex.pm). `ProjectDeps::load`
runs off-thread on each project model and on `mix.exs`/`mix.lock` changes or saves;
rows show "Installed x", "Locked (dependency) x", "Declared (not fetched)" or "Add". With
an empty query the panel lists installed (declared) dependencies with Open source
(`deps/<app>` revealed in Files) and Docs (HexDocs at the locked version, in the system
browser). The `hex.search` measurement (client IDE time plus building the rows) is logged
per search (`hex.search: … ide X ms, network Y ms`).

## Reasoning
1. **Performance.** No client, thread or file read until used; ide time measured 0.47 ms for
   a 14-package page in a debug build (budget p95 ≤ 2 ms, ADR 0235).
2. **Developer experience.** Same debounce idiom as SEARCH; recorded data for demos.
3. **UI polish.** Provenance under every list and page.

## Consequences
- Installed docs rendered natively (`fetch_installed_docs`, trusted and built) are not wired
  yet: Docs opens HexDocs in the browser, which ADR 0234 specifies as the fallback.
- hex.pm text is shown as plain text only (no webview, no images).

## How to overrule
Create the client in `main()` (B), or drop the debug-only switch.
