# 0080 — LSP client core: lsp-types, a session thread, envelope-first JSON, caller versions

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for A-09, under spec §13.0 (lead agent reviews) · **Tickets:** A-09 (used by C-04, C-07, C-08, B-01/B-02)

## Context
A-09 needs a UI-independent LSP client (`ide-lsp`) that the GUI can call without ever
blocking its thread (tickets §0 hard rule), with position-encoding negotiation, document
versions from the host (spec §8.3), stale-request cancellation, stale-response discard,
work-done progress as events, and crash restart. Five choices: protocol types, threading
model, JSON handling, where document text and versions come from while `ide-doc` does not
exist (ADR 0031), and the position type of the API.

## Research
- **lsp-types 0.97.0** (MIT) is already in the lock file: gpui-component and gpui-base
  depend on it, so the shipped binary contains it either way; using the same version adds
  no code. gpui-base's editor providers (`CompletionProvider`, `HoverProvider`,
  `DefinitionProvider`, in `gpui-base-1.0.0/src/input/editor/lsp/`) take a byte offset into
  the editor's rope and return `lsp_types` values. Their `RopeExt::position_to_offset`
  reads `Position.character` as a **char** count, not UTF-16 or UTF-8, so C-04 must convert
  anyway; its `point_to_offset` takes (row, byte column).
- **Expert 0.2.6 `initialize` result** (captured from the real server): no
  `positionEncoding` (so UTF-16), `textDocumentSync {change: 2 (incremental), openClose,
  save: true}`, definition/hover/completion/formatting/references/signatureHelp/codeAction/
  documentSymbol advertised, no rename. `publishDiagnostics` carries no `version`
  (`apps/expert/lib/expert/project/diagnostics.ex`). Progress tokens are integers.
  Requests made before the engine is up are answered with `null`, not an error.
- Message volume during a cold start of the library fixture: ~150 notifications in 20 s
  (mostly `$/progress` "compiling: …" and `window/logMessage`); completion lists up to a few
  hundred items. Nothing here needs more than one core.
- `std::sync::mpsc` (unbounded, `Send` senders) is enough to merge commands from the API
  and frames from the reader into one inbox; `recv_timeout` gives request deadlines and
  restart timers without a runtime. `ide-proc` is synchronous (ADR 0011).
- `serde_json` with `raw_value` lets the reader parse only the envelope (`id`, `method`,
  `error`) and keep `params`/`result` as raw slices, parsed once into their final type.

## Alternatives

### D1. Protocol types

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. lsp-types 0.97 internally; own plain types in the public API** | Typed parse straight from raw JSON; zero extra binary size (already linked by the GUI) | Complete protocol coverage for C-04 (references, symbols, code actions) without new type work; public API stays small | Matches the editor component's own types for later adapters | `Uri` wrapper (fluent-uri) is clumsy; we keep our own path ⇄ URI code |
| B. Own minimal serde structs | Same parse cost | Every new request needs hand-written types | — | Subtle protocol shape bugs (unions like `GotoDefinitionResponse`) |
| C. `serde_json::Value` everywhere | Extra allocation per node, two passes | Untyped, error-prone | — | — |

### D2. Threading model

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. One session thread owning all state + reader, writer and stderr threads; std mpsc** | No locks on documents or requests; one hop per message (µs); writer thread means a server that stops reading never stalls the session | Plain synchronous code; testable with in-process pipes | API never blocks: results as `Pending` tickets polled on a waker, events on a channel | 4 threads per server (one server per workspace) |
| B. async runtime (tokio/smol) tasks | Similar | Brings a runtime into a sync codebase (ide-proc is sync); GPUI has its own executor | Same | Two executors in one process |
| C. Callbacks run on the reader thread | Fewest hops | Shared state needs locks; callbacks into the UI from foreign threads | — | Deadlock-prone |

### D3. JSON

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. serde_json, envelope first (`RawValue`), typed parse of the payload on the session thread** | One full parse of each payload, into its final type; reader thread does only framing plus a shallow scan | Standard crate already in the tree | — | — |
| B. Parse to `Value`, then `from_value` | Two passes, a heap node per JSON value | Simple | — | — |
| C. simd-json | Faster on huge payloads | Needs mutable buffers, less common | — | Gains are invisible at LSP message sizes |

### D4. Document text and versions while `ide-doc` does not exist

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Caller supplies versions and edits; the session keeps a shadow copy of each open document's text (the text the server has)** | One `String` copy per open document; an edit is an O(n) splice plus an O(n) line-index rebuild (≈ 40 µs for a 400 KB file), on the session thread | The editor (now) and `ide-doc` (later) just forward edits with their version; positions in results are translated against exactly the text the server answered for | Stale answers are discarded by version without UI bookkeeping | Memory: one extra copy of open files (a few MB) |
| B. Session asks the caller for text snapshots | No copy | Callback into the UI to read text; versions and text can disagree | — | Cross-thread access to the editor buffer |
| C. Session owns versions (counter) | — | Caller cannot relate results to its own edits | — | Two version spaces (violates "versions from the host") |

### D5. API positions

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `TextPos { line, col: UTF-8 bytes }` everywhere; `LineIndex` helpers for byte offsets** | Translation only where the server's encoding differs, only on the affected line; ASCII lines are a length check | Maps 1:1 to the editor's (row, byte column) `Point`; never exposes UTF-16 | — | Results in files that are not open need the file's text (read from disk on the session thread, UTF-16 only) |
| B. Raw LSP positions | None | Every caller must know the negotiated encoding and convert | — | The GUI's editor reads LSP columns as chars: wrong on non-BMP text |
| C. Absolute byte offsets | Same | Needs whole-text line tables in every result consumer | — | — |

## Decision
D1 A, D2 A, D3 A, D4 A, D5 A. Details:

- The client offers `general.positionEncodings: ["utf-8", "utf-16"]` and uses UTF-8 when the
  server chooses it, else UTF-16 (Expert 0.2.6: UTF-16). Line breaks are `\n`, `\r\n` and
  `\r`; out-of-range columns clamp to the line end; offsets inside a character move to its
  start. Property tests cover round trips with 2-, 3- and 4-byte characters and all break
  kinds.
- Versions: each `change` must carry a version greater than the document's; requests carry
  the version they were made at. A request at an older version fails `Stale` before it is
  sent. A change fails every in-flight request on that document at an older version as
  `Stale` at once and sends `$/cancelRequest` (the answer would be for text that no longer
  exists; cancelling saves Expert's work). An answer that still arrives for a finished
  request is dropped. A newer definition/hover/completion on the same document supersedes
  the older one (`Cancelled` + `$/cancelRequest`). Dropping a `Pending` ticket cancels too.
- Diagnostics: a set tagged with a version older than the open document's is discarded
  (LS-03); Expert sends no version, so each set carries the document version current when it
  arrived (`doc_version`) for the UI's freshness display.
- Server-to-client requests are answered (`workDoneProgress/create`, `registerCapability`,
  `workspace/configuration` from the session's settings, `workspaceFolders`,
  `showMessageRequest` → no action, `applyEdit` → not applied, others → MethodNotFound).

## Reasoning
Performance: the session thread owns everything, so the only synchronization is the
channel; the reader does framing and an envelope scan, and each payload is parsed once into
its final type. Translation costs nothing on ASCII lines. Cancelling stale work at the
server on every change keeps Expert from computing answers nobody will read.
Developer experience: lsp-types gives C-04 the whole protocol; the public API uses plain
types in the editor's own coordinate system, so the GUI never deals with UTF-16. Caller
versions mean the editor today and `ide-doc` tomorrow plug in the same way. UI polish:
results that would be wrong (stale) never reach the UI; progress arrives with its title so
the status bar can say "Expert: Building sample_bank".

## Consequences
- C-04 builds `lsp_types` values for gpui-base's providers from `TextPos` results, with
  **char** columns (gpui-base's convention), via the editor rope.
- B-01 (`ide-doc`): forward each edit batch with its new version to `Session::change`; the
  shadow copy can become a rope snapshot then (no API change).
- Results carry `PathBuf`s normalized like `uri::uri_to_path` (Windows: uppercase drive
  letter); callers compare paths through `ide_lsp::uri::normalize`.

## How to overrule
Switching to own protocol types or an async runtime is internal to `ide-lsp` (`actor.rs`,
`convert.rs`); the public API would not change. Exposing raw LSP positions would change
every result type and C-04's adapter.
