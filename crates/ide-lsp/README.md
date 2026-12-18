# ide-lsp

LSP client and Expert provisioning for Iridis (ticket A-09; spec LS-01–LS-04, §8.3).
UI-independent; no async runtime. Decisions:
[ADR 0080](../../docs/adr/0080-lsp-client-core.md) (protocol types, threading, JSON,
versions, positions), [ADR 0081](../../docs/adr/0081-expert-provisioning.md) (download,
TLS, cache), [ADR 0082](../../docs/adr/0082-expert-process-and-restart.md) (spawning Expert,
toolchain selection, restarts).

**The rule for the GUI: nothing here blocks the caller.** Every `Session` method sends a
message to the session's own thread and returns. Results come back as `Pending` tickets,
everything else as `Event`s. The only blocking calls are named so (`Pending::wait`,
`Session::stop_and_wait`, `provision::provision`) and belong on background threads.

## Model

| Thread | Does |
|---|---|
| caller (UI) | `open`/`change`/`save`/`close`, `definition`/`hover`/`completion` → `Pending`, drains events |
| `iridis-lsp` | owns the Expert process, the open documents (text + version as the server has them), in-flight requests; provisioning and downloads |
| `iridis-lsp-read` / `-write` / `-stderr` | framing on the pipes; the writer keeps a stuck server from stalling the session |

Positions in the API are **`TextPos { line, col }` with `col` in UTF-8 bytes** (the
editor's row/byte-column point). The session translates to whatever the server negotiated
(Expert 0.2.6: UTF-16). `LineIndex` converts byte offsets ⇄ `TextPos` ⇄ LSP positions.

## Starting a session for a project

```rust,no_run
use std::sync::Arc;
use ide_lsp::{DownloadConsent, Event, ProvisionOptions, Session, SessionConfig, Status};
use ide_mix::{TrustStore, toolchain::Request};
use ide_proc::Supervisor;

let sup = Supervisor::new(); // the IDE's one supervisor (audit log)
let root = std::path::Path::new("/home/me/sample_bank");

// Trusted projects only (spec §9.2): the token comes from the IDE's trust store
// (crates/ide-mix/README.md). Resolve on a background thread: it runs the toolchain.
let store = TrustStore::open_default()?;
let Some(project) = store.get(root) else { return Ok(()) }; // untrusted: no Expert
let toolchain = ide_mix::resolve(&sup, &Request::trusted(&project));

// Is Expert already here? One `stat`, fine on the UI thread.
let mut expert = ProvisionOptions::default();
if ide_lsp::provision::locate(&expert)?.is_none() {
    // Ask the user first: "Download Expert 0.2.6 (~50 MB) from GitHub?"
    expert.consent = DownloadConsent::Given;
}

let mut cfg = SessionConfig::new(root, toolchain, expert);
// Wake the UI loop whenever something arrives (called on the session thread; keep it cheap).
cfg.waker = Some(Arc::new(|| { /* e.g. post a "drain LSP" message to the UI executor */ }));
let (session, events) = Session::start(&sup, cfg)?; // Err: untrusted / toolchain unusable

// In the UI loop, on wake:
while let Ok(ev) = events.try_recv() {
    match ev {
        Event::Status(Status::Ready(caps)) => { /* "Expert ready"; caps.unavailable_reason(f) */ }
        Event::Status(Status::Failed(f)) => { /* show f.to_string() + Restart action */ }
        _ => {}
    }
}
# Ok::<(), Box<dyn std::error::Error>>(())
```

`Session::start` refuses untrusted projects (`StartError::Untrusted`, nothing is spawned)
and toolchains that are missing or outside the supported window (`StartError::Toolchain`
with the doctor's reason).

## Documents

Versions are the caller's (the GUI uses `ide_doc::Version::lsp()`, and sends the edits an
`ide_doc::Cursor` returns since its last flush): each change must be newer than the last.

```rust,ignore
session.open(&path, 1, text);                                   // on open (saved or not)
session.change(&path, 2, vec![TextChange::replace(14..17, "bar")]); // byte ranges, in order
session.replace(&path, 3, whole_text);                          // or the full text
session.save(&path);                                            // after writing to disk
session.close(&path);
session.files_changed(&[(other_path, FileChange::Changed)]);   // files changed on disk, not open
```

Documents opened before the server is ready (or while it restarts) are sent when it is;
after a crash the new server gets the current unsaved text.

## Requests, without blocking

```rust,ignore
let mut def = session.definition(&path, version, TextPos::new(line, byte_col));
let mut hov = session.hover(&path, version, pos);
let mut cmp = session.completion(&path, version, pos, CompletionTrigger::Character('.'));
let mut refs = session.references(&path, version, pos, true);  // include the declaration

// On wake, poll (never blocks; Some exactly once):
if let Some(r) = def.try_take() {
    match r {
        Ok(locs) => { /* locs[0].path, locs[0].range.start: TextPos */ }
        Err(LspError::Stale | LspError::Cancelled) => { /* drop silently */ }
        Err(LspError::NotReady) => { /* "Expert is starting…" */ }
        Err(e) => { /* show e */ }
    }
}
drop(hov); // the mouse moved away: dropping a ticket cancels the request at the server
```

- A request made at an old version, or whose document changes before the answer arrives,
  fails `Stale` (the answer would be for text that no longer exists). The change cancels it
  at the server at once.
- A newer definition/hover/completion/references request on the same document supersedes
  the older one (`Cancelled`).
- No answer within `SessionConfig::request_timeout` (30 s) → `Timeout`.
- Expert dies mid-request → `ServerCrashed`; the session restarts it.
- `request_raw(method, params)` reaches the rest of the protocol (symbols, formatting, code
  actions) until typed methods exist; params use LSP positions in
  `Capabilities::position_encoding` and URIs from `ide_lsp::uri::path_to_uri`.

gpui-base's editor providers read `lsp_types::Position.character` as a **char** count.
Convert `TextPos` (byte column) through the rope, not by copying the column. The GUI
(`ide-ui/src/lsp`, ADR 0241) does that for completion edits. Its definition links carry byte
columns, because they reach only its own `show_document` hook.

### Formatting (C-07)

`session.format(&path, version, FormatOptions::default())` → `Pending<Option<String>>`:
the **whole formatted text** (Expert's edits spliced into the session's copy, in the
server's position encoding), `None` when Expert answers `null` (a file that does not
parse, or its engine is not up), `Stale` if the document changed. A newer format of the
same document supersedes the older one. Expert 0.2.6 offers no range formatting.
`ide_lsp::apply_formatting(text, index, json, encoding)` is the same splice, public for
the `format.time` measurement (`cargo run --release -p ide-lsp --example format_overhead`,
ADR 0364). The GUI chooses between Expert and the `ide-mix` runner (ADR 0360).

### Formatting (C-07)

`session.format(&path, version, FormatOptions::default())` returns
`Pending<Option<String>>`: the **whole formatted text** (Expert's edits spliced into the
session's copy, in the server's position encoding), `None` when Expert answers `null` (a
file that does not parse, or its engine is not up), `Stale` if the document changed. A
newer format of the same document supersedes the older one. Expert 0.2.6 offers no range
formatting. `ide_lsp::apply_formatting(text, index, json, encoding)` is the same splice,
public for the `format.time` measurement
(`cargo run --release -p ide-lsp --example format_overhead`, ADR 0364). The GUI chooses
between Expert and the `ide-mix` runner (ADR 0360).

## Events

| Event | Meaning |
|---|---|
| `Status(Provisioning)` + `Download { received, total }` | downloading Expert (consent given) |
| `Status(Starting { attempt })` | process spawned, `initialize` in flight |
| `Status(Ready(caps))` | requests accepted; `caps` says what Expert offers (`caps.support(Feature::References)`, `caps.unavailable_reason(..)`, `caps.completion_triggers`) |
| `Status(Crashed { reason, stderr_tail, restart_in })` | Expert exited; restarting in `restart_in` (0.5 s, 1 s, 2 s … max 15 s), or `None` = gave up |
| `Status(Failed(f))` | no server: `Failure::Provision(ConsentRequired{..})` (ask, then `grant_download_consent()`), offline, checksum, spawn, initialize, or gave up after 5 crashes (`restart()`) |
| `Status(Stopped)` | after `stop()` |
| `Diagnostics(FileDiagnostics)` | the full current set for one file (replace; empty clears). Expert sends no version; `doc_version` is the document's version when it arrived. Sets tagged older than the document are dropped. Each diagnostic's `offsets` are byte offsets into the open document's text at `doc_version`, for mapping through later edits (ADR 0242). `received` is when the set reached the session thread. |
| `Progress(Progress)` | work-done progress with its title on every event ("Building sample_bank", "Indexing source code", 0–100 %); `done` ends the token |
| `Message { level, text }` | `window/showMessage`: show it |
| `Log { level, text }` | `window/logMessage`: for an Expert log pane |
| `SemanticReady { since_spawn }` | first non-empty definition of this server process (TTW stage 3; also marks `ide_perf::Phase::ExpertReady`) |

Other controls: `restart()`, `stop()` (shutdown → exit → kill the tree if needed; also on
drop), `server_pid()`, and priority. Don't call `set_priority` by hand: register
`session.priority_handle()` with the IDE's `ide_mix::jobs::JobQueue`
(`queue.add_background(Arc::new(handle))`, `remove_background` when the session ends), which
lowers Expert while the user's compiles and tests run and restores it after, or keeps it
lowered for good on Linux without `CAP_SYS_NICE` (ADR 0171). The priority also covers
Expert's engine node (a `setsid` descendant) and servers started by later restarts.

## Expert provisioning

`provision::locate` (no network) → user binary (setting) or the cached pinned release;
`provision::provision` downloads only with `DownloadConsent::Given`, verifying SHA-256
while streaming, into `<OS cache>/iridis/expert/<version>/<asset>` (Linux
`~/.cache/iridis/expert`, macOS `~/Library/Caches/iridis/expert`, Windows
`%LOCALAPPDATA%\iridis\expert`). A file at that path has passed the check (atomic rename
after verification). The pin is `ide_mix::EXPERT`, the runtime copy of
`capabilities/matrix.toml` `[expert]`.

Expert is started as `expert --stdio` in the project root with the toolchain's environment
(`PATH` from `ide-mix`), `SHELL` removed on Unix so Expert uses that `PATH` instead of
asking the user's login shell (ADR 0082). Expert itself writes `.expert/` into the project
and, by default, runs `mix deps.get` when deps are missing.

## Measured (A-09, Linux x86_64, library fixture)

| Cell | `ttw.s3` first run¹ | `ttw.s3` warm² | diagnostics after save | restart → definition | Expert RSS³ |
|---|---|---|---|---|---|
| elixir-1.20/otp-29 | 22.7 s | 2.0–2.1 s | 0.21–0.23 s | 1.7 s | 173 MiB |
| elixir-1.20/otp-28 | 23.4 s | 2.3 s | 0.24 s | 1.8 s | 168 MiB |
| elixir-1.19/otp-28 | 23.9 s | 2.1 s | 0.26 s | 1.8 s | 172 MiB |
| elixir-1.19/otp-27 | 32.7 s | 2.1 s | 0.27 s | 1.8 s | 165 MiB |

`ttw.s3` toolchain time = Expert spawn → first non-empty definition. ¹ Fresh project copy
and no Expert engine cache for the cell (Expert builds its engine with the project's
Elixir/OTP, then the project; `mix deps.get` included). ² Second session on the same
project. ³ Whole process group after the first definition; Expert's documented OTP 27
memory caveat does not show on this fixture. IDE overhead is not in these numbers (A-13).

## Tests

```sh
cargo test -p ide-lsp                    # unit + fake-server session tests, no Elixir needed

# Against real Expert (downloads it with consent into ~/.cache/iridis-test/expert):
. ~/.local/iridis-toolchains/env.sh      # a supported cell on PATH
IRIDIS_EXPERT_TESTS=1 cargo test -p ide-lsp --test expert -- --nocapture --test-threads=1

IRIDIS_EXPERT_DOWNLOAD_TEST=1 cargo test -p ide-lsp --lib -- --ignored download
```

The Expert test copies `fixtures/library` to a temp dir (`IRIDIS_TEST_TMP`), then checks
definition across files, hover docs/spec, completion, dirty-buffer definition and hover,
diagnostics appearing and clearing, smoke requests for the † capabilities, killing Expert
mid-request (clean error, empty process group, restart, reopened buffer) and stop; it prints
a JSON report (`IRIDIS_EXPERT_REPORT=<file>` writes it). `non_utf8_locale` starts Expert
under `LC_ALL=C` and checks that definitions still answer (ADR 0240).
