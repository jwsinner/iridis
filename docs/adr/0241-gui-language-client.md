# 0241 — GUI language client: one shared client per window, a waker-driven drain, document sync from the ide-doc change log (incremental, throttled to 40 ms, requests flush first), providers that call back after the keystroke

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-04, under spec §13.0 (lead agent reviews) · **Tickets:** C-04 (parts 1, 3–5, 7)

## Context
C-04 connects the GUI (`ide-ui`) to Expert through `ide-lsp`'s session (ADRs 0080–0082):
document sync from the ide-doc store (ADR 0121 step 5), and the requests behind hover,
definition, references and completion. The keystroke path must not get slower
(`edit.input` p95 within one frame), so the language client must cost microseconds per
keystroke and never wait for Expert. Before C-04 the services polled the session's event
queue every 20 ms (250 ms once ready), a stopgap labelled "until C-04".

## Research
- `ide-lsp`'s API never blocks: calls post to the session thread, results come back as
  `Pending` tickets, events on an mpsc channel, and an optional `Waker` runs on the
  session thread after every delivery. Positions are (line, UTF-8 byte column) and the
  session converts to the server's encoding (Expert picks UTF-16). Versions are the
  caller's; a request at an old version fails `Stale`, and newer definition, hover and
  completion requests supersede older ones.
- ide-doc keeps a bounded change log per document; an `ide_doc::Cursor` (16 bytes) returns
  every edit since its last poll as `(start, old_end, text)` byte edits, each relative to
  the text after the previous ones. That is the order and shape of LSP's incremental
  `contentChanges`, so no diffing is needed. `Version::lsp()` is the LSP version. When the
  log no longer reaches back, the cursor says `Resync` and the full text is sent.
- gpui-base's editor (Apache-2.0) has public hooks: `HoverProvider`, `DefinitionProvider`,
  `CompletionProvider` and a `show_document` handler. It calls a provider **during** the
  key or mouse event, before the `InputEditsEvent` subscribers (where the document store
  adopts the edit) run, so a provider cannot read a current store synchronously.
- Expert works on changed documents, not only on saves: on the library fixture a warning
  for unsaved text (`Money.` typed into a function) appeared without a save. A
  `didChange` per keystroke would make Expert do that work per key. 40 ms is shorter
  than the gap between keys for most typists, and below what a person notices for
  completion.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Edits accumulate in the ide-doc log; one `didChange` with all of them at most every 40 ms (throttle: one timer per window), and every request flushes first** | Per keystroke: a flag check and at most one timer; per flush, reading the log and one channel send | One sync path for every tab; versions are ide-doc's | Expert sees text within 40 ms; requests are never stale because of the throttle | — |
| B. One `didChange` per keystroke | One allocation and send per key | Simple | Same | Expert re-parses per key: more CPU taken from the build |
| C. Debounce (send after typing stops) | Same as A | Same | A steady typist's edits reach Expert late (completion and diagnostics lag) | — |
| D. Full text each time | Copies the file per flush (10k lines: ~400 KB) | Simple | Same | Allocation on the edit path |

For results: **waker-driven** (the session's waker posts to a bounded(1) channel and the UI
thread drains events and delivers results when woken; wakes coalesce) versus keeping the
20/250 ms poll. The poll costs wakeups while idle and adds up to 250 ms of latency to every
answer.

## Decision
- **`crate::lsp::Client`** (one per window, `Rc<RefCell>`, UI thread only), shared by
  `ProjectServices` (session lifecycle, events, Expert state) and `Editors` (documents,
  requests). It holds the session and its generation (bumped on open, trust and revoke, so
  tabs reopen in a new session), the last version sent per document, the capabilities,
  and `track(Pending) → async_channel::Receiver`, which turns a ticket into something a
  gpui task can await. Dropping the receiver cancels the request. `poll_waiters()` runs on
  every wake.
- **Waker-driven drain** replaces the poll: no timers, except a one-shot timer for probe
  retries and a 1 s tick while a crash countdown is shown.
- **Document sync** (`editor/lsp_sync.rs`): Elixir files (`ex`, `exs`, `heex`, `eex`,
  `leex`) inside the project root, not read-only, are opened with their ide-doc version
  and text (`didOpen`). Edits call `lsp_note_edit`, which starts the 40 ms flush timer if
  it is not running. The flush polls each tab's `Cursor` and sends `TextChange::replace`
  per edit (or the full text on `Resync`). Hover, definition, references and completion
  flush that tab first, so they are always at the current version. Save flushes, then
  sends `didSave` after the file is written. Reload from disk flushes the reload edit.
  A paired rename closes and reopens under the new path. Closing a tab sends `didClose`.
  Elixir files that changed on disk while not open go out as
  `workspace/didChangeWatchedFiles` (`Session::files_changed`, added to ide-lsp).
- **Providers** (`lsp/providers.rs`, one `TabLsp` per served tab) return a task that first
  calls back into `Editors` (after the event, store in step) to flush and request, then
  awaits the channel. Answers at an old version are dropped by ide-lsp (`Stale`) and by
  the editor itself (it checks revision and cursor).
- **Errors are quiet**: when Expert is not ready, hover and completion show nothing.
  Ctrl+hover definition is silent too, because it fires for every word under the mouse.
  Find References says why in the status bar.

## Consequences
- Measured per-keystroke cost and flush cost: `docs/perf/c-04-language.md`
  (`lsp_keystroke_us`, `lsp_flush_us` from the in-app driver with `IRIDIS_PERF_EDIT_DIR`).
- **Deviation:** the 20/250 ms poll of ADR 0110's services is removed (it was declared a
  stopgap until C-04). The `ttw.s3` probe is unchanged, except that it asks at the
  document's current version.
- Licences: only public traits of gpui-base/gpui-component (Apache-2.0) and lsp-types
  (MIT). Zed's GPL `lsp`/`language`/`editor`/`project` crates were not read.
