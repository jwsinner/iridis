# 0345 — Runtime → source: one `source` request per navigation, linked against dirty buffers, toolchain files opened read-only

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for the Phase E GUI, under spec §13.0 · **Tickets:** E-04 GUI (checklist step 6)

## Context
The core's `RuntimeClient::source(module, function)` returns where the VM loaded a
module from and its compile info. `source::link` decides which file to open, comparing the
VM's view, the disk and the editor's dirty buffers (`BufferState`). `refine_module_line`
finds the `defmodule` line when the VM gives no line. `describe()` explains a mismatch
("compiled source: …"). Toolchain files (Elixir or OTP sources, `Origin::Toolchain`) must
not be edited from the IDE.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. One `source` request per click (process current function, an inspector struct or module row, Open Source), waited on a worker; the link computed there with the dirty buffer list taken on the UI thread; the editor opens the file at the line; toolchain files open read-only** | One round trip per navigation; no cache to keep valid across recompiles | `Editors::open_read_only` reuses the existing read-only tab flag | A status-bar note says "Toolchain source (read-only) · compiled source: …" | — |
| B. Cache module → file per session | Saves a round trip on repeat clicks | Invalidation on hot reload / recompile | — | Stale links after `recompile` |
| C. Resolve through the language index only | No VM call | Works without a run | — | Wrong file when the VM runs other code than the disk |

## Decision
Option A. `RuntimeService::open_source` emits `RuntimeEvent::Open`, and the workspace
opens the file with `Editors::open` or `Editors::open_read_only` (the read-only flag is
also used for lossy files). Module-only links read the file on the worker to find the
`defmodule` line. Errors (module not loaded, no source) appear as a status-bar notice.

## Consequences
- Selecting `OtpLab.Vault` in the tree and pressing Open Source opens
  `lib/otp_lab/vault.ex` at its `defmodule` line (docs/demo/img/runtime-open-source.png).
  `OtpLab.Machine` was checked the same way.
- A toolchain file opens read-only and says so in the status bar.
