# 0110 — Time-to-work stages: definitions, marker placement, always-on markers in the GUI

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** lead agent (Claude) under spec §13.0 · **Tickets:** A-13 (uses A-02, A-04, A-09, A-11)

## Context
tickets.md §3.2 defines four time-to-work stages (`ttw.s1`–`s4`) measured from the user's
intent ("open project") cold and warm; A-13 asks for markers at process start, first frame,
workspace restored, file visible, syntactic index ready, Expert ready and first runnable in
the spike shell (`ide-ui`). The shell had its own interim markers (`ide-ui/src/perf.rs`:
window opened, first frame, project visible, outline ready, first file visible, measured
from `main()` and shown in About/Performance). `ide-perf` (ADR 0041) offers `mark(Phase)`,
a lock-free ring and a Chrome trace; a marker costs 0 instructions compiled out, 3 compiled
in but idle, ~110 recording (`instr_markers_enabled`).

The shell had no session restore (only the last folder), no trust flow (C-01), no language
client and no test runner wired in; each stage needs something to mark.

## Research
- **What each stage can honestly mean in the current shell.** Read `workspace.rs`,
  `editor.rs`, gpui-component's highlighter (`highlighter/input_adapter.rs`: files under
  `SYNC_PARSE_MAX_BYTES` are parsed synchronously in the first layout, so the first frame
  after a tab is inserted shows highlighted text), `ide-lsp` (`Event::SemanticReady` and
  `Phase::ExpertReady` are emitted on the first *non-empty* definition answer; Expert
  answers `null` until its engine has built the project, A-09), and `ide-exunit`
  (`ExUnitRunner::prepare` compiles the formatter per toolchain; `start` needs it).
- **Cost of always-on markers.** ~20 marks per launch × ~110 instructions ≈ 2,200
  instructions ≈ 1 µs. Static ring, no allocation (ADR 0041). `first_marks()` for the dialog
  allocates once per dialog open.
- **Exit at "the last wanted stage".** s3 and s4 finish in either order (s4 needs a
  formatter compile, s3 an Expert build), so a single exit phase cannot express "quit when
  s1–s4 are all reached". Scanning the ring for reached phases only inside `finish_if` (only
  for exit phases) keeps `record` unchanged, so the instruction-count gate on
  `instr_markers_enabled` is unaffected.
- **Where frame marks must be registered.** GPUI's `window.on_next_frame` callbacks run at
  the *start* of the next frame tick, before it draws. Registered from an entity update
  (e.g. "walk applied"), the callback fires before the change is on screen, which
  understated s1 by a frame in a first version. Registered during `render`, it fires after
  that frame was drawn; the marks are registered there (the workspace for the tree, the
  editor pane for the restored tab).
- **What sits on the UI thread before the first useful frame** (release, Xvfb/llvmpipe):
  session read 0.1 ms, walk + outline of the library fixture 1.3 ms, window and GPU
  surface creation ~75–80 ms, the first workspace frame ~110–120 ms, of which ~90 ms is
  gpui-component's `SyntaxHighlighter::new("elixir")` compiling the tree-sitter highlight
  queries (no cache; once per Elixir tab). The same window with a Markdown file reaches s1
  in ~85 ms, i.e. the floor. Finding handed to B-02 (cache the compiled query per language,
  or build it off the UI thread).
- **Ordering.** Starting the walk, the active file's read and (trusted) toolchain resolve
  in `main()`, before GPUI initialises (~90 ms of window creation), means all of them are
  done when the workspace is built: tree, file and outline are applied synchronously and the
  first frame already shows the restored workspace (s1 = first frame). Without the prefetch
  the tree and file arrived one to two frames later (s1 +60–70 ms).

## Alternatives

**Markers in the GUI.**

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. `ide-perf` feature `trace` always on in `ide-ui`; record in memory always, write a file only with `IRIDIS_TRACE` | ~1 µs per launch | Any build (the Windows demo zip included) can be measured with `perf-e2e --exe`; one marker API; About dialog and traces agree | Dialog keeps working | Per-keystroke markers later would cost ~110 instr each: decide per marker then |
| B. Feature on only in a perf build profile | 0 in normal builds | Second GUI build (disk: ~3 GB per profile here), demo build can't be measured, dialog needs its own markers again | Dialog loses data or duplicates code | Two binaries to keep in sync |
| C. Keep the interim `ide-ui` markers next to `ide-perf` | Same as A | Two sources of truth | — | Drift |

**`ttw.s1` end marker.**

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. First frame after **both** the project tree and the restored active file (focused) were drawn | Honest: the spec's s1 includes "workspace restored" | One marker per stage | — | — |
| B. Frame after the file only | Can beat the tree, overstating readiness | — | — | — |
| C. When the editor state exists (no frame) | Understates by up to a frame | — | — | — |

**`ttw.s3`/`ttw.s4` without a trust flow.**

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Perf-harness-only env switch `IRIDIS_TRUST_FOR_PERF=1`; otherwise nothing runs | Measures the real path | One env var in `perf/e2e.toml` | — | Must never be on by default (documented, logged as a warning, shown in About) |
| B. Build C-01 now | — | Large scope creep | — | Delays A-13 |
| C. Treat every project as trusted | — | — | — | Violates spec §9.2 |

## Decision
Option A in each table.

**Stage definitions** (all from `launch`, the harness's spawn time, ADR 0041):

| Phase (trace name) | Where it is marked | Ends |
|---|---|---|
| `process.start` | `main()` first line (`ide_perf::init`) | — |
| `workspace.session_read` | `main()`, after the session file is read | — |
| `ui.app_init` | first line of GPUI's `run` callback | — |
| `ui.window_opened` | the window's root-view builder | — |
| `ui.first_frame` | next frame after the workspace's first render | `launch.cold` |
| `workspace.walked` | walk result applied | — |
| `workspace.restored` | next frame after the project tree was set | — |
| `editor.file_visible` | the first frame where the tree **and** the restored active file (in its tab, focused, highlighted) were drawn; with no file to restore, the tree frame | `ttw.s1` |
| `index.syntactic_ready` | outline built and applied; symbol search reads it | `ttw.s2` |
| `lsp.expert_spawned` / `lsp.expert_initialized` | `ide-lsp`, before the spawn / on `initialize` result | — |
| `lsp.expert_ready` | `ide-lsp`, first non-empty definition answer | `ttw.s3` |
| `toolchain.resolve.start/end` | around `ide_mix::resolve` (trusted) | — |
| `exunit.formatter.start/end` | around `ExUnitRunner::prepare` | — |
| `run.first_runnable` | formatter ready for the resolved toolchain: `mix test` can start | `ttw.s4` |

- **Prefetch (`ide-ui/src/prefetch.rs`):** `main()` reads the session, then starts the
  project walk + outline, the active file's read and, when trusted, the toolchain pipeline
  (resolve → formatter prepare and Expert start in parallel, `services.rs`) on background
  threads before GPUI starts. The workspace takes their results with `try_recv` (applied in
  the first frame when ready) and falls back to background tasks otherwise.
- **Session restore (interim, B-06 replaces it):** `session.txt` in the app-data directory
  (folder, tabs, active tab; written off the UI thread on every tab change), read once in
  `main()`; falls back to the demo's `last-folder.txt`. The active file is read and shown
  first; other tabs are read in one background task. Command line: `iridis [FOLDER]
  [FILE…]`; files given there replace the session's tabs (the cold scenario uses this).
- **s3 probe:** when Expert is initialized, the GUI asks for the definition of the first
  call to a project module in the restored file (the outline names the modules), else of its
  first `defmodule`, every 100 ms until an answer is non-empty. Until C-04 the session's
  events are polled every 20 ms (250 ms after s3).
- **s2 scope:** workspace sources only (the walker skips `deps/`); deps indexing comes with
  the index integration (C-02/C-04). The marker moves then and numbers before and after are
  not comparable; the change is called out in `docs/perf/a-13-ttw.md`.
- `ide-perf`: `TraceConfig.output` is optional (in-memory recording), `exit_after` is a
  `PhaseSet` (`IRIDIS_TRACE_EXIT_AFTER=a,b,c`: quit once all were reached); appended phases
  11–21; trace format version 2 adds toolchain spans as `"ph":"X"` events (ADR 0111).
- The About/Performance dialog reads `ide_perf::trace::first_marks()`; when a harness passed
  its launch time it also shows launch → `main()`.

## Reasoning
Performance first: the markers cost about a microsecond per launch and never allocate, and
measuring the real binary (including the shipped demo) beats a special perf build whose
numbers might not transfer. s1 waits for the tree and the file because the spec's stage is
"workspace restored, last file visible and editable"; marking either alone would flatter it.
s3 uses the first useful answer, not `initialize`, because a server that answers `null` is
not semantic navigation. s4 waits for the formatter because a run started before it would
first compile it. Developer experience: one API, one env var to trace, one to quit; any
build works with `perf-e2e --exe`.

## Consequences
- Interim `ide-ui` markers are gone; `perf.rs` is a thin layer over `ide-perf`.
- `ide-ui` depends on `ide-lsp`, `ide-exunit`, `ide-proc` (used only when trusted).
- C-01 replaces `IRIDIS_TRUST_FOR_PERF` with the trust store (the harness then trusts the
  fixture through it); C-04 replaces the definition probe and polling with the real client
  integration; B-06 replaces `session.txt`.
- Per-keystroke markers (`edit.input`) need their own cost decision (ADR 0041 numbers).

## How to overrule
For a perf-only build: make `trace` an `ide-ui` feature again, restore an interim dialog
source and build the perf profile in `perf/e2e.toml` (`features = ["trace"]`). To move a
stage boundary, change where its phase is marked; old results are then not comparable.
