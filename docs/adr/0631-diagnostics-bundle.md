# 0631 — Export Diagnostics: one previewed zip, built off the UI thread by a new `ide-diag` crate

**Status:** accepted
**Date:** 2026-12-19 · **Decided by:** implementing agent for F-05a, under spec §13.0 · **Tickets:** F-05a · **Related:** ADRs 0632, 0633, 0110 (trace), 0372 (resident memory)

## Context
Alpha testers need one way to send us what a bug report needs: the version and commit, the
OS, the GPU and adapter, the toolchain doctor's report, the recent performance trace, the
logs and the settings. The ticket adds three rules. The user sees exactly what is in the
archive before it is saved. Nothing is uploaded. Redaction is testable and the work stays
off the UI thread.

## Research
- **VS Code, Help → Report Issue:** a form that fills in system info, extensions and
  process data. You review it before it opens a prefilled GitHub issue in the browser.
  Nothing is sent without that step. Logs are a separate command ("Open Logs Folder").
- **JetBrains, Help → Collect Logs and Diagnostic Data:** writes a zip (logs, thread
  dumps, settings snapshot, system info) and reveals it in the file manager. The user
  attaches it. There is no preview and no redaction; the docs warn that logs may hold
  paths.
- **Xcode / macOS `sysdiagnose`:** a large archive that you attach yourself. Values logged
  as private are redacted in `os_log` as `<private>`.
- **Firefox `about:support`:** a page that shows everything first, with "Copy text to
  clipboard" and "Copy raw data". The user decides what to paste.
- Shared pattern: a file the user attaches, shown or explained first, never sent
  automatically. Only Firefox and VS Code show the content before it leaves.

## Decision
1. **A new non-hot crate, `ide-diag`,** with the pure parts: `redact` (ADR 0632), `system`
   (OS name and version, kernel, architecture, logical CPUs, memory, session, desktop,
   locale, display server) and `bundle`.
   - `collect(Inputs) -> Bundle` reads the files, keeps the last 4 MiB of each log
     (starting at a line, with a note of where it was cut), redacts every file and puts
     a generated `README.txt` first.
   - `Bundle::to_zip()` writes exactly `entries`: same names, same bytes, Deflate,
     timestamps from the export time, mode 0644. `save(path)` writes `path.part` and
     renames it.
   - Unit tests seed every input with secrets and check that the zip's file list and
     bytes equal the preview's.
2. **The zip crate already in the tree** (`zip` 9, deflate through `flate2`'s Rust
   backend, both already in `Cargo.lock` through `ide-toolchain`). No new external crate,
   no `deny.toml` change. macOS memory uses `libc` (already a dependency), and Windows uses
   `windows-sys` 0.61 (already in the tree) for the registry and `GlobalMemoryStatusEx`.
3. **Contents.**
   - `about.txt`: About's lines, with the commit and target added after Version. That is
     the version, the build, the startup marks, the project walk, the index, memory, the
     toolchain status, services, trust and the log path. Then the window size and scale,
     the theme, and the GPU from `Window::gpu_specs()` (device, driver, software
     rendering).
   - `system.txt`: `ide_diag::system::facts()`.
   - `toolchain.txt`: `ide_toolchain::doctor::text`, the same text as the doctor's Copy
     button, computed in the background.
   - `trace.json`: `ide_perf::trace::write_json`, the in-memory trace ring (always
     recording, ADR 0110) as Chrome JSON.
   - `logs/iridis.log` and `logs/iridis.previous.log` (release builds log to files), or
     `logs/recent.log`: a new 2,000-line ring in `logging.rs` that keeps stderr lines in
     debug builds.
   - `settings.txt` and `keymap.txt` when they exist.
4. **The commit** is embedded by a new `crates/ide-ui/build.rs` as `IRIDIS_COMMIT`. An
   `IRIDIS_COMMIT` environment variable wins (packaging). Release builds run `git
   rev-parse --short=12 HEAD`, watching HEAD, the branch ref and packed-refs. Debug builds
   say `dev`, and a build without git says `unknown`.
5. **The UI is an editor-area page** (`Aux::Diagnostics`, `diagnostics_ui.rs`).
   - It opens at once with "Collecting diagnostics". The UI thread hands over only what it
     has in memory: About's lines, the window, the GPU and paths.
   - A background task runs the doctor, exports the trace, reads and redacts, and
     computes each file's line starts.
   - The page lists the files on the left, each with its size and what was redacted, and
     a summary card. The right side previews the selected file as a virtual list
     (`uniform_list`), so a 4 MiB log scrolls like a short one.
   - Save Archive… asks for a path in `~/Downloads` (or home) with the name
     `iridis-diagnostics-YYYYMMDD-HHMM.zip`, then writes it in the background and offers
     Show in Finder/Folder. Escape closes; Up and Down move through the files.

## Alternatives
| Option | For | Against | Verdict |
|---|---|---|---|
| A. Preview page + zip saved by the user (chosen) | The user reads the exact bytes; matches the ticket; works offline | One more view to maintain | **Chosen** |
| B. JetBrains-style "write zip, reveal it" | Least UI | No preview; the ticket requires one | Rejected |
| C. VS Code-style prefilled browser issue | One click to file | Uploads to a URL the user doesn't control; issue bodies are size-limited, so no logs or trace | Rejected (never upload) |
| D. Tar + gzip with `flate2` only | One crate less in the graph | `zip` is already in the tree; Windows and macOS open zips natively, tar.gz needs a tool on Windows | Rejected |
| E. Redaction inside `ide-ui` | No new crate | Untestable without the GPUI build; the host can't build ide-ui (fontconfig), ide-diag tests run everywhere | Rejected |
| F. Embed the commit from `git` in every build | Exact in debug too | Reruns the build script after every commit and rebuilds ide-ui; hurts the dev loop | Rejected for debug |

## Consequences
- Nothing runs on the open path: the page and the collection exist only after the user
  asks. Startup is unchanged (ADR 0634 measures it).
- `logging.rs` keeps up to 2,000 lines in memory in debug builds, about 200 KB at most.
  Release builds keep nothing extra.
- A new file kind goes into `Inputs` and `collect`, and through the same redactor.
