# Progress log

Running log of ticket work, decisions and deviations, newest first.

## 2026-12-18

- **U-01 + B-07** visual design pass, themes, fonts and keys (ADRs 0450–0455,
  `docs/design/README.md`, `docs/perf/u-01-design.md`, screenshots `docs/demo/img/u01-*.png`):
  - Research ADR (IntelliJ New UI / Int UI, Xcode / HIG, Fluent 2, Nova, Zed): 4 px grid,
    13 px system UI text, a 40 px unified toolbar, flat panels with hairlines, one accent,
    inset rounded selections, Lucide icons; no bundled fonts, blur or Mica.
  - `crates/ide-ui/src/design/`: tokens (space, size, radius, icon, opacity), a type scale
    with explicit line heights, light and dark palettes that fill every gpui-kit theme
    colour, shared chrome (panel header, icon button, sticky footer, banner, kbd, badge,
    empty state). Tests: WCAG AA for both palettes (text 4.5:1 on every surface and
    composite, focus and controls 3:1) and a token lint with a shrink-only allowlist
    (27 files / 86 uses left; the Hex views are clean).
  - Fonts per OS, probed not bundled (SF / SF Mono / Menlo; Segoe UI Variable / Cascadia
    Mono / Consolas; Linux unchanged). Settings `ui.theme system|light|dark`,
    `ui.font_family`, `ui.font_size`, `editor.font_family`, `editor.font_size`, applied on
    save; Theme: Light / Dark / Follow System, Zoom In / Out / Reset (Ctrl/Cmd = - 0), Open
    Settings File (Ctrl/Cmd ,); the window follows the OS appearance.
  - Keys: `keymap.txt` (`<keys> <action> [context]`, `none` unbinds) over the defaults at
    startup; palette shortcut chips from the live keymap; tests that every `iridis::`
    action is reachable by keyboard and that palette shortcuts are the default bindings.
  - Restyled: unified toolbar (macOS title bar with traffic lights; native caption on
    Windows/Linux), navigator header and icon tabs, file and test trees, editor tabs, bottom
    dock, status bar, toolchain doctor and installer, palette and quick open, banners,
    welcome and empty states, runtime header; phase 2: Hex package, remove and fetch views.
    Primary actions sit in sticky footers, the primary button trailing: toolchain install,
    Replace in Project, Hex add/remove, fetch panel (Cancel, Compile).
  - Founder decision: the trust prompt is a modal dialog (ADR 0455), opened after the first
    frame, focus on Open in Restricted Mode, Escape = restricted; the status item and every
    action that needs trust reopen it; no dialog under perf drivers.
  - Perf (paired, 50 pairs per renderer, load 4–9): first-frame work +0.5 ms on both
    renderers; `launch.cold`/`ttw.s1` median +0.9 ms (llvmpipe) / +1.6 ms (Intel) with equal
    p25s; `edit.input` unchanged. Stripped binary +260 KB (+0.37 %). Nothing proposed for
    protected files.
  - Not done: screenshots of the Hex add/remove/fetch footers and of the replace footer
    (the driver could not reach them), macOS shots (founder), Mica/vibrancy (rejected).

- **C-15** remove a dependency, core and GUI (ADRs 0440–0445, `docs/perf/c-15-remove-dep.md`;
  founder request "being able to remove dependencies from that panel would be helpful"):
  - Planner (`ide_hex::plan_remove`): deletes the one `deps` element with exactly one
    separator, chosen by layout. Own lines go whole, with the previous comma when it was
    last. Shared lines lose the element and one comma. A lone element leaves `[]`.
    Whole-line comments stay. The result is re-parsed (literal, n − 1 entries, no new
    errors) or refused. Non-literal `deps`, duplicates and helper-built entries get "Go to
    the declaration" and no edit. Same `EditPlan` as adding, so preview equals applied text
    and one undo reverts it. Covered by 10 tests over every `fixtures/packages` shape plus
    the new `multiline_tuple/`, synthetic layouts and a proptest (any element; add then
    remove round-trips). A gated test checks that 16 removals from formatted fixtures stay
    `mix format`ted. 1.5 ms p50 on phoenix-with-deps (ADR 0440).
  - Usage check (`ide_hex::usage`): the dependency's modules come from the workspace index
    (or `defmodule` lines, `.erl` names, or a camelized guess when `deps/` is missing). The
    project files in scope come from the index. One lexer pass skips comments, strings,
    sigils and char literals and reads alias chains and `:erl` calls. 17 ms p50 over 1,110
    files of phoenix-with-deps, against 85–820 ms with tree-sitter, same counts. The view
    shows the count, the files and the first 5 sites, and the button becomes Remove Anyway
    (ADR 0441).
  - Lock: `ProjectDeps::removal_effect` predicts "still required by" (reachability over
    non-optional lock edges), "declared elsewhere" and the entries that leave. Applying runs
    `mix deps.unlock --unused` as the `DepTransaction` job through the queue. The fetch
    panel shows the lock diff, and Restore on failure follows ADR 0313. `mix deps.clean
    <app>` runs only when ticked, and is offered only when nothing else needs the folder
    (ADR 0442).
  - Gated real-Mix tests with the local Hex repository:
    - a dependency another one needs stays locked, byte-identical lock;
    - the unneeded one and its own dependencies leave;
    - `deps.clean` runs through the queue;
    - a failed unlock restores `mix.exs` and `mix.lock` byte-identical.
  - GUI:
    - Remove (`package-minus`) button and context menu (Open Package, Open Source, Docs,
      Remove Dependency…) on PACKAGES rows;
    - Remove… in a declared package's view;
    - a remove view in the editor area (From, CHANGE TO MIX.EXS, USE IN PROJECT CODE,
      MIX.LOCK, the clean checkbox), then the fetch panel. Trusted only (ADR 0443).
  - The founder's hidden Add Dependency: Preview Change, Add Dependency and Cancel now sit
    in a footer that does not scroll, and so does the remove view's action (ADR 0444, part
    of U-01).
  - `package-minus` was added to the embedded icons: it is not in gpui-kit's default set.
  - **Proposed** for the lead: add "multi-line tuple" to the `packages` description in
    `fixtures/manifest.toml` (ADR 0445, exact line).
  - Screenshots: `docs/demo/img/hex-remove-*.png`, `hex-removed.png`,
    `hex-package-remove.png`, `hex-add-footer.png`.
  - No regression (paired main/branch, both renderers, load 17–40):
    - `edit.input` work p95 6.95 / 6.95 ms (main 6.91 / 6.80);
    - Intel `ttw.s1` p50 52.9 ms (main 52.5, paired −0.16 ms);
    - `launch.cold` rounds disagree in sign, and the branch is slower in 17–23 of 40 pairs;
    - the only new work before the first frame is one key binding.

- **P-08** large-file work on the UI thread (ADRs 0430–0435, `docs/perf/p-08-large-file.md`):
  - Measured first, in 14 interleaved rounds per renderer (main + instrumentation vs
    P-08, lavapipe and Intel, load 0.8–38). The in-app driver now splits `edit.open`
    into queue, read, copy, first-screen parse, hop, insert, wait for the frame tick, and
    draw. It also records the tick's period and a two-line-file floor. Bulk edits get a
    1 ms UI-thread heartbeat, with each stall split into our work and the rest, plus an
    idle control.
  - `edit.open`: the open's work p95 is ~10 ms on both renderers (worst round 14.1;
    main 12.8–14.0). The miss is GPUI's 16 ms X11 frame tick: there is no public draw-now,
    and a two-line file's open has p95 14.4–17.2 ms. The first-screen parse went from 400
    to 160 lines (load p50 4.4 → 2.1 ms). Request-to-paint p95 is 20.5 / 20.6 ms (main
    25.7 / 23.9). **Proposed** for the lead: budget the open's work and report the wait
    beside it (ADR 0430, exact `perf/budgets.toml` text; threshold unchanged).
  - Bulk edits (reformat 2,863 hunks, its undo and redo, project replace 387 hunks and
    its undo, on 10k lines):
    - The UI-thread handler went from 46–149 ms to 3.3–11.6 ms (ADRs 0431, 0432).
    - The old tree moves with the edits, exactly near the view and with one small edit
      per run outside it (0.44–0.68 ms for 2,976 edits).
    - The reparse, symbols, folds and outline run on a worker, installed by a pointer
      swap. Retired trees are dropped off-thread.
    - Undo, redo and replace find their regions in a ring of recent bulk edits and their
      inverses.
    - The edit's own work in any stall is ≤ 15.5 ms on Intel. The stalls over 16.7 ms
      that remain are GPUI's present (sw WSI copy-back, lavapipe raster). The idle
      control has as many of them (ADR 0434).
  - gpui-kit has the batched edit we want (`replace_text_in_ranges`: one transaction,
    `update_batch`, batched undo replay), but it is `pub(crate)`. We keep the shim and
    recommend making it public upstream, no fork (ADR 0433).
  - No regression:
    - `edit.input` work p95 6.0 / 5.6 ms (main 6.3 / 5.3);
    - `launch.cold`, `ttw.s1.cold`, `ttw.s2.cold` p50s equal within 0.6 ms;
    - ide-index Ir within ±0.01% except `depcache::open_cached` +1.28%. That one is
      codegen only (std's `sort_by_key` in unchanged code, per-function Callgrind diff);
      a waiver is **proposed** (ADR 0435, exact `perf/waivers.toml` text).

- **C-06** run dock, IEx and terminal (ADRs 0410–0416):
  - New crate `ide-term` on `alacritty_terminal` =0.26.0 (Apache-2.0; ide-proc keeps the
    PTY): screen with reflow, bounded scrollback (10,000 lines) with a dropped-lines count,
    selection, synchronized updates, OSC 52 copy-only, damage-driven snapshots; sessions on
    reader/writer threads under a fair lock; xterm keys, paste, mouse and focus encoding;
    the user's shell; stack-frame links. Parse 92–129 MB/s (vt100 52–107).
  - TERMINAL tab: tabs, login shell on macOS, project root, toolchain PATH in trusted
    folders; selection, copy/paste, wheel and Shift+PageUp history, a badge with "older
    output dropped"; Ctrl+` / Ctrl+Shift+`. The CONSOLE's Run in IEx uses the same terminal
    (vt100 and `runtime_ui::term` removed).
  - Links (`lib/x.ex:12`, `(app vsn) lib/x.ex:3: M.f/2`, deps, Elixir and OTP sources) in
    the RUN dock, the CONSOLE and terminals; workspace files editable, the rest read-only.
  - Run configurations (Mix task / IEx / program, env, directory), per project in app
    data; secret variables never written, asked once per session; Stop and Restart; through
    trust and the job queue.
  - Untrusted folders: no terminal starts by itself; a started one is the user's shell
    without toolchain PATH, marked untrusted; run configurations disabled.
  - GUI flood (50 MB): UI timer p99 ≤ 24 ms late, prepaint ~0.5 ms per frame;
    `ttw.s1` and `edit.input` unchanged in paired A/B on both renderers.
    Report: `docs/perf/c-06-terminal.md`. Proposed (ADR 0416, exact TOML): `ide-term` in
    `perf/hot-crates.toml`, budget `terminal.flood.ui_lateness` p99 ≤ 33 ms.
- **P-07** runtime refresh tail (ADRs 0390–0395):
  - Measured, not assumed (ADR 0391's per-part log lines and frame timeline). The UI-thread
    wait was real but ours: the "Waiting for :otp_lab" redraw right before `Ready` put a
    frame in 12 of 44 full refreshes on llvmpipe (2–7 ms, Intel up to 15 ms). The hand-off
    without a frame is 0.01–0.1 ms, the apply ≤ 0.04 ms. The rest of the tail was the
    worker waiting for the VM under load, and the incremental tree re-listing supervisors
    that the process table's read had touched.
  - Fixes: quiet redraws while a refresh is in flight, the workers build the `Arc`s
    (ADR 0390); PROCESSES by `erlang:processes_iterator/0` and up to 4 row readers
    (ADR 0394); CHILDREN `if_unchanged` ignores the helper's own reads (ADR 0395); git
    status sets the status bar with its view, one redraw per update (ADR 0393; the index
    and test results already had one step).
  - GPUI (ADR 0392): main-thread dispatch is its own event source on X11, Wayland, Windows
    and macOS, so nothing waits for a frame that is not already in flight. A software frame
    is ~1.5 ms of layout and paint and 3.3 ms median (up to 32 ms) of raster and present.
    Xvfb paces frames at 48 ms. Three upstream recommendations, no fork.
  - `runtime-otp-lab-10k`, 7 interleaved rounds against main, medians of p95: software full
    22.6 → 12.6 ms, incremental 9.0 → 5.5 ms; Intel 30.7 → 18.1 and 8.0 → 6.3 ms (budgets
    25 / 10), at load 3–30. Within both budgets in 5 of 7 rounds per renderer (main: 4 and
    1). The misses are the VM's time when other lanes load the machine. `edit.input`,
    `launch.cold` and `ttw.s1` are unchanged within noise.
  - Proposed for the lead: four informational metrics in `perf/e2e.toml` (ADR 0391, exact
    TOML). Report: `docs/perf/p-07-refresh-tail.md`.

- **C-14** toolchain doctor and installer, core and GUI (ADRs 0380–0387; founder request):
  - New crate `ide-toolchain`. Installs prebuilt Erlang/OTP and Elixir per user into the
    official installer's layout (`~/.elixir-install/installs/…`), never a source build:
    builds.hex.pm on Linux (Ubuntu build line chosen by glibc, so Debian, Fedora and RHEL
    work too), erlef/otp_builds on macOS, the erlang/otp zip on Windows, elixir-lang
    releases for Elixir. Every archive is SHA-256 checked before extraction (27 digests
    pinned for the window's tested pairs, the publisher's list otherwise; no digest, no
    install). Staged in `tmp/`, committed by rename, checked by starting `erl` and
    `elixir`, then Hex and Rebar; any failure or cancel removes everything that run made.
  - Resolution falls back to an installed pair only when nothing usable is found
    otherwise (`Method::Installed`), so asdf, mise, Homebrew and `PATH` setups are used as
    they are, and every process the IDE starts gets the installed toolchain's `PATH`.
  - GUI: "Set Up Elixir…" banner when Elixir or OTP is missing, a clickable status-bar
    toolchain item and **Elixir Toolchain…** in the palette open the doctor in the editor
    area: what was found and from where, the project's request and mismatches, window
    and Expert support, the plan with every URL before **Download and Install**,
    progress, Cancel. **Add to my shell profile…** shows the exact lines per shell, then
    writes a marked block with a backup (Windows: the user `Path`).
  - Linux clean account (scratch HOME, bare `PATH`): install 5.1–8.3 s (85 MB, Hex
    included; 19 s once on a slow download), then `mix test` on the library fixture passes (22 tests) through the
    trusted fallback; also on Debian 13. Detection 0.12–0.39 ms p95, no process, off the
    UI thread; ADR 0384 proposes a `toolchain.detect` budget (exact TOML).
  - Fixed on the way: the services now store the toolchain before announcing it; the
    install lock tolerates a fork briefly holding it.
  - For the founder: macOS and Windows clean-account checks (lists in
    `docs/demo/README-macos.md` and `README-windows.md`).
- **C-08 and C-13 GUI** (ADRs 0400–0403):
  - **Warm-up on open.** It is opt-in through the palette's **Warm-Up on Open…** dialog:
    on/off, also compile `test`, fetch missing dependencies, and a per-folder
    "always/never". It is stored in `settings.txt` (`warm.*`).
    - **When it runs:** once per open of a trusted folder, after the toolchain is usable and
      the probe answered, on a worker. Opening another folder, revoking trust or quitting
      cancels it.
    - **Visibility:**
      - The status bar shows "Warming up: compiling (dev)…" / "Warm-up paused for your
        build" / "Warmed up (dev) in 22.7 s". A failure stays as a warning.
      - Warm jobs are muted RUN dock rows with **Cancel warm-up**. A user run queued behind
        one says "the warm-up finishes or makes way for it", and the warm row says "Paused
        for your build" when it yields (ADR 0310).
    - **Perf driver:** `IRIDIS_PERF_WARM=1|off` with new markers `run.first_run_start` /
      `run.first_run_done` (phases 33/34). `warm.first_run` in the GUI is p50 455 / p95
      905 ms (budget 1500), against 12.7 s for the same first run with the warm-up off.
      The `warm-phoenix` scenario for `perf/e2e.toml` is proposed in ADR 0403 (protected
      path).
    - **Core change:** `ide_mix::warm::WarmRun::jobs()`.
  - **Dependency fetch.** **Add Dependency** now takes the snapshot before the write. An open
    `mix.exs` is saved first, the edit is applied as one undo step and saved in the next
    effect cycle, then `edited(stamp)` is called. It then runs `mix deps.get` through the
    queue.
    - A fetch panel in the editor area shows progress ("Queued", "Waiting for Mix",
      "Running …"), the output and Cancel.
    - **Success:** mix.lock rows ("+ ex_doc 0.40.5") and the diff, installed packages with
      Open source / Docs, and **Compile** as a separate step. Re-probe, Expert
      `didChangeWatchedFiles` and PACKAGES reload follow.
    - **Failure or cancel:** a per-file **Restore**. A file changed elsewhere shows as a
      conflict with its diff and is left alone; the watcher refreshes the offer. Downloads
      are listed and kept.
    - Escape hides the panel, and **Show Dependency Fetch** brings it back.
  - **Verified in the GUI** (Xvfb, offline Hex mirror, recorded Hex API). Warm-up on
    phoenix: fetch, compile, a user run during it, the hand-over. Fetch: add `ex_doc`
    (resolved), add `mint` (failed; restore, and a conflict after an external edit).
    Screenshots: `docs/demo/img/warm-*.png`, `docs/demo/img/fetch-*.png`. Report:
    `docs/perf/c-08-c-13-gui.md`.

- **C-07** formatting, core and GUI (ADRs 0360–0364):
  - Route: Expert first, when it is ready and has the buffer's version. Otherwise, or on
    `null`/error, or if Expert hasn't answered after 1 s, Iridis runs its own `mix format`
    runner (`ide-mix` `format`). The first answer wins. The runner resolves the formatter
    as `mix format --stdin-filename` does but never compiles; it returns typed errors
    (syntax line/column, missing dependency, plugin not compiled) as JSON. Gated tests
    cover umbrella subdirectories, `import_deps`, a plugin from a path dependency and the
    error cases on 1.19.7 and 1.20.5 (OTP 27/28/29). They also check that Expert and the
    runner agree.
  - Applying: one minimal, undoable, version-checked edit planned off the UI thread
    (`ide_doc::Reformat`). Cursors follow the code, the view keeps its line, CRLF is kept.
    Format Selection applies the hunks on the selected lines. The highlighter reparses
    only the changed regions: on a 10k-line file with 5 lines formatted, the UI-thread step
    went from ~100 ms to ~5 ms.
  - Format on save: off by default. It formats, then saves once (one stale-test run); on
    failure the file is saved as typed, with a notice. Save All doesn't format.
  - Keys and palette: Shift+Alt+F, Ctrl+K Ctrl+F, Toggle Format on Save, Show Formatter
    Output.
  - `format.time` (IDE overhead) p95 5.3–5.4 ms on `large-file-10k` with a third of the
    lines changed. The budget (p95 ≤ 16 ms) is proposed in ADR 0364 with the exact TOML.
  - Report: `docs/perf/c-07-format.md`. Screenshots: `docs/demo/img/c07-*.png`.

- **macOS test build prep** (ADRs 0370–0374; no Mac here, so nothing has run yet):
  - `cargo xtask check-macos` type-checks and runs clippy `-D warnings` for
    aarch64- and x86_64-apple-darwin on Linux, with no Apple SDK (stub `cc`/`ar`, empty
    Metal placeholders). The whole workspace with all targets is clean on both, as is ide-ui
    with `macos-runtime-shaders`. No macOS compile error existed.
  - `cargo xtask demo macos [--smoke]` runs on the Mac. It checks the prerequisites (CLT, SDK,
    Rust target, a Metal compiler probe), release-builds for the host arch (arm64 default;
    x86_64/universal optional), and assembles `Iridis.app` (min macOS 12.0, notices,
    sample project beside it). It then signs ad hoc, zips with ditto and optionally runs a
    trace smoke start. The plist and layout are unit-tested on Linux. Metal shaders are
    compiled at build time; `--runtime-shaders` is the opt-in without Xcode (ADR 0371).
  - Fixes from reading the macOS paths:
    - Finder launches get the missing `path_helper`/Homebrew/MacPorts/Nix/`~/.local/bin`
      PATH entries and a UTF-8 `LC_CTYPE`, from files at startup (`ide_mix::launch_env`,
      ADR 0370; C-14 extends it).
    - macOS application and Edit menus; Quit asks about unsaved files.
    - ⌘K ⌘I, and ⌘⌫ deletes in Files.
    - Palette shortcuts shown as Mac glyphs.
    - Resident memory on macOS.
    - `sample_project` is found beside `Iridis.app` (ADRs 0372, 0374).
    - The notices name the Metal shaders for darwin targets.
  - Docs: docs/demo/README-macos.md (the founder's steps) and build-macos-locally.md (first-build
    troubleshooting, and what only a Mac can verify).

- **A-10** structural index (`ide-index`): tree-sitter 0.27 + tree-sitter-elixir 0.3.5 +
  tree-sitter-heex 0.8.1 (ADR 0008). `ParsedFile` with incremental edits, syntactic extraction
  (modules, functions with clauses and arity ranges, typespec names, ExUnit blocks, `~H`
  regions, `deps` literal), visible-range highlighter with a HEEx layer (ADR 0009), interned
  `SymbolTable` and parallel cold index (ADR 0010), interim percentile harness (ADR 0012).
  `index.reparse` p95 0.74 ms (budget 2 ms); cold index ≈ 240× warm floor, so A-10b is
  unblocked. Fixtures `fixtures/library` (sample_bank OTP app, also the demo sample) and
  `fixtures/parse`. Details: `docs/perf/a-10-index.md`.

- **A-01** repository skeleton: Cargo workspace with the §4 crates, pinned toolchain,
  `justfile`, `deny.toml`, hot-crate clippy rules (ADR 0006), CODEOWNERS, capability matrix
  skeleton rendered by `cargo xtask matrix`, CI (ADR 0005). spec and tickets moved to `docs/spec/`.

- **Frontend research** (docs/research/frontend-gpui-windows.md) → ADR 0003 (GPUI + gpui-kit,
  provisional), ADR 0020 (Rust 1.100.1), ADR 0021 (license additions).
- **A-07** merged: `ide-proc` with own PTY layer (openpty/ConPTY), process groups/sessions and
  Job Objects, graceful→forced stop, leak checks sparing epmd, priority control, job records,
  bounded output ring (ADR 0011). Linux: 14 integration + Elixir tests (real epmd, iex BREAK
  menu) pass. Windows/macOS: compile- and clippy-clean; tests run in cross-os CI.
  Open: Linux can't restore priority without RLIMIT_NICE (C-05 to handle); Unix trees survive an
  IDE crash; Phoenix-watcher acceptance test waits for the A-03 fixture.
- **A-10** merged: `ide-index` (tree-sitter 0.27), outline/symbols, range-limited highlighting,
  incremental and deferred edits, workspace table, `fixtures/library` (`sample_bank`) and
  `fixtures/parse`. `index.reparse` p95 0.74 ms (budget 2 ms). Cold index ≈ 240× floor, which
  triggers A-10b per the ticket. Keystroke path 49× floor: incremental extraction is the first
  follow-up. Lead check: `sample_bank` compiles warning-free and `mix test` passes (22 passed,
  1 skipped) on Elixir 1.20.5 / OTP 29.2. ADR renumbered 0011 → 0012 (collided with A-07's).
- **A-02** merged: `ide-perf` markers (zero-cost when the `trace` feature is off, verified by
  Callgrind), 4096-slot ring, Chrome trace JSON, per-thread counting allocator with
  `assert_allocs!`; gungraun instruction benches and criterion wall benches compared base vs
  head through `cargo xtask bench`; budgets/waivers checks; ratchet; perf-e2e scaffold; CI
  `bench-instr` job on PRs (ADRs 0040–0042). Self-hosted runner steps in `perf/machines.md`.
  Finding: highlighting a warm 60-line window costs 8.1M instructions, more than whole-file
  extraction (6.9M): an A-10 follow-up.
- **A-07 fixes** merged; cross-os CI green on Windows and macOS (run 50204280651). Root causes:
  exited PIDs still listed in a Job Object; a wrong test baseline for inherited priority class;
  `cmd /c` quoting in a test; macOS `getpriority(PRIO_DARWIN_PROCESS)` reading the caller's
  state (now `proc_pidinfo`). ADR 0011 revised.
- **A-04** merged (spike shell grown into the demo, ADRs 0030–0034): `crates/ide-ui` (binary
  `iridis`) on GPUI + gpui-kit. Opens a folder (CLI arg → `sample_project` next to the exe →
  last folder → dialog); virtualized file tree; tabbed editor with Elixir/HEEx/`~H`
  highlighting, save, dirty markers, close prompt and save-conflict prompt; Ctrl+P quick-open;
  Ctrl+Shift+P palette with aliases; Application view (modules → functions/arity → clauses,
  syntactic) from `ide-index`; Go to Symbol; status bar with Elixir toolchain probe;
  About/Performance with launch markers. Verified on Linux under Xvfb (screenshots in
  `docs/demo/img/`). Linux debug, software rendering: first frame 110 ms, project visible
  318 ms, RSS 196 MiB (above the 150 MiB budget; release on real GPUs to be measured).
- **Windows demo published:** prerelease `demo-latest` on jwsinner/iridis,
  `Iridis-demo-windows-x86_64.zip` (11.6 MB: `iridis.exe`, README, `sample_project`), built by
  the hosted windows-2025 runner from a05ff26.
- **A-08** merged (ADRs 0050, 0051): toolchain resolution in `ide-mix` (explicit, PATH with
  PATHEXT/`.bat`, mise, asdf; static `.tool-versions`/`mise.toml` parsing when untrusted),
  doctor problems with copyable diagnostics. Window: Elixir 1.20 on OTP 29/28, Elixir 1.19 on
  OTP 28/27; Hex 2.8.0; Expert pinned v0.2.6. Mix locks concurrent compiles in every cell
  (since 1.18) → MX-05 shows "waiting for Mix". `JSON` available in every cell. CI: one job per
  cell + out-of-window + one Windows cell. Open: no resolution cache; asdf only tested with
  fakes; GUI status bar still uses the compatibility `probe_elixir`.
- **A-11a** merged (ADRs 0060–0063): `ide_runtime::channel`. Blocking threads; `{packet,4}`
  framing with a 16-byte header; binary handshake; 32-byte single-use tokens compared in
  constant time; Block or DropNewest backpressure; reconnects invalidated by generation;
  `TestClient` stand-in. Wire format in `docs/protocol/framed-channel.md`. Within 1–3.9× of
  measured floors; zero steady-state allocations. `ide-runtime` added to the hot crates.
- **A-09** merged (ADRs 0080–0082): `ide-lsp` — Expert v0.2.6 provisioning (explicit consent,
  SHA-256, per-version cache, override path, offline), non-blocking LSP session (UTF-16
  position translation, host-supplied versions, cancellation, stale-response discard,
  progress events, crash → `ServerCrashed` → restart with backoff). Integration tests pass on
  all four cells locally and on CI Linux + Windows: cross-file definition, hover, completion,
  diagnostics appear/clear, definition/hover on an unsaved buffer, kill mid-request → restart.
  ttw.s3: cold 23–33 s locally (Expert builds its engine), warm 2.0–2.3 s. Expert advertises
  references, signature help, code actions, document symbols; no rename; HEEx untested.
- **A-11** merged (ADRs 0090–0094): `formatter/` (`Iridis.ExUnitFormatter`, compiled lazily
  per Elixir minor/OTP major into the IDE cache, loaded via `ERL_AFLAGS` + boot hook because
  Mix's code-path pruning defeats `ELIXIR_ERL_OPTIONS -pa`) and `crates/ide-exunit` (runs,
  event model, cancel, both TE-04 rerun commands plus rerun-failed). Payload: ETF (1.6 µs vs
  23.5 µs for JSON per event in the VM). All four cells pass locally; Linux and Windows on CI.
  Overhead 5–12 µs/test; event→host p95 ≤ 3.1 ms (budget 250 ms end to end).
  `fixtures/umbrella` added. Lead: merged its CI jobs with A-09's into one `changes` filter.
  Known flake routed to A-12: `ide-runtime` crash test sees ConnectionReset (decision: reset
  = peer closed).
- **A-10b** merged (ADRs 0070–0072): single-pass `Scanner` for the cold workspace index
  (tree-sitter stays for open buffers). Phoenix + LiveView + Ecto: 3.09 ms vs tree-sitter
  92.8 ms, **2.8× floor** (budget `index.cold` ≤ 3× met); full corpus 2.7×; stdlib alone 3.6×
  (not a budgeted fixture; SIMD string/comment skipping is the next step). Differential test:
  0 differences on 1,102 corpus files and 5,000 generated programs; 0 allocations per file warm.
- **A-12** merged (ADRs 0100–0106): Erlang `helper/` (compiled with OTP 27, committed beams
  verified against sources by `cargo xtask helper --check`) and `ide_runtime::helper`
  (applications, supervision children, process rows, bounded `sys:get_state` term trees with
  masking, node list without ever connecting). ETF confirmed for payloads (2,000 process rows:
  0.40 ms encode vs 7.6 ms JSON). Full refresh of ~578 processes: p50 3.3–3.6 ms. All 13 gated
  tests pass on all four cells; CI Linux (OTP 27, 29) and Windows green. Also fixed the
  ConnectionReset flake (reset = PeerClosed). Open: macOS runs, node-list tests on Windows.
- **Phase A status:** A-01, A-02, A-04, A-07, A-08, A-09, A-10, A-10b, A-11a, A-11, A-12 done.
  A-13 in progress. A-03 (comparators) not started. A-05 not needed unless A-06 reverses.
- **B-01** merged (ADRs 0120–0124): `ide-doc` canonical store on ropey 2.0.0-beta.1 — the
  exact rope gpui-component's editor uses, so the store adopts the editor's rope after each
  change without copying (editor = view; its undo is authoritative while attached). Zero
  allocations per keystroke; `edit.open` core share 0.22 ms; recovery snapshots off the input
  path; byte-identical LF/CRLF/mixed/BOM round trips. **Design review (lead):** delete
  (12.1×), GUI sync (10.1×) and 1 MiB paste (11.4×) sit at the 10× trigger; accepted, because
  the cost is inside ropey and a second rope type (crop is ~1.5–4× cheaper per op) would add
  a second edit or conversion to every keystroke. Revisit if gpui-component changes rope.
  B-02 integration steps are in ADR 0121.
- **A-13** merged (ADRs 0110–0112): always-on ide-perf markers in the GUI (s1 = first frame
  with tree + restored active file highlighted; s2 = workspace outline applied; s3 = Expert's
  first definition; s4 = toolchain resolved + formatter ready), IDE vs toolchain split,
  `cargo xtask perf-e2e` GUI scenarios (cold/warm via `IRIDIS_DATA_DIR`), session restore.
  Linux (Xvfb, software rendering) p50: s1 207 ms (2.44× its 85 ms floor), s2 100 ms,
  s3 3.3 s cold / 2.3 s warm (≈ all toolchain), `launch.cold` 86 ms. **Windows runner:**
  `launch.cold` 189 ms, s1 369 ms (1.5× floor), s2 202 ms. Findings: ~90 ms of s1 is
  gpui-component compiling tree-sitter queries on the UI thread (B-02 fix); Expert fails
  under a non-UTF-8 locale (C-04: set the child's locale); toolchain resolve (192 ms) gates s3/s4.
- **A-14 Gate A** (ADR 0004): passed with tracked gaps. Frontend GPUI confirmed (ADR 0003).
  §9 answered: comparators unchanged; `launch.cold` ≤ 500 ms stays hard; T6 adopted as TE-05;
  licensing and contributor policy stay deferred. Phase B tickets are `ready`. Carried gaps:
  A-03 comparators, real-GPU memory/latency, IME/screen readers, macOS GUI and Elixir runs.
- **C-01/C-02 core** merged (ADRs 0130–0135): `TrustStore` is the only issuer of
  `TrustedProject` tokens; executing APIs need one (G9 by construction: an untrusted hostile
  umbrella → 0 spawns, empty audit, no tripwires). Probe schema v1 via a shipped `.ex`
  (`probe.time` ~300 ms warm, 1.07× a bare `in_project`); file-model fallback; re-probe
  triggers and debouncer. All four cells pass; Windows CI too. Lead fixed the GUI's perf-only
  trust switch to mint a token from a throwaway store. **Open P0:** the GUI status bar still
  runs `elixir --version` on open for untrusted projects (violates §9.2/G9); fixing it is the
  first item of the C-01 GUI lane. ide-exunit/ide-runtime should also require the token.
- **B-03/B-06 core, held back from merge:** the lane delivered ide-fs (getdents walk at
  1.48–1.60× floor, stable entry IDs, notify watcher with storm bounds, conflict-decision
  API, session file, file ops; ADRs 0140–0147). Its ignore matcher was a line-by-line port of
  git's `wildmatch.c`/`dir.c` (GPL-2.0), which is a derivative work and breaks T8. The lead
  rejected it, so the lane is replacing the matcher with `gix-ignore`/`gix-glob`
  (MIT OR Apache-2.0), with `ignore` as the fallback, and keeping the black-box parity tests
  that run git. tickets.md T8 now says ports and translations are banned too. Nothing else
  on main says it is a port.
- **B-03/B-06 core** squash-merged (ADRs 0140–0147), so the GPL-derived matcher never
  reaches main's history. Ignore matching now uses `gix-ignore`/`gix-glob`: 714
  instructions per path, against 888 for the rejected port and 1,136 for `ignore`; the
  whole walk uses 4.8% fewer instructions. `fs.walk` is 1.62× floor on phoenix-660 and
  1.48× on umbrella. Parity with `git check-ignore`: the curated repo agrees fully. Across
  30k random rounds the only mismatches come from one documented form, `a**/b`, where gix
  follows gitignore(5) and git doesn't; it is pinned by `known_differences_from_git`.
  Lead accepted ADR 0145: ide-fs is a hot crate, and `fs.walk` must stay ≤ 3× floor. The
  GUI uses interim walk options (deps/_build hidden, ignored files dropped) until the B-03
  GUI work. Flake seen under load: `ide-proc` `epmd_named_process_in_tree_is_spared`. It
  checks two process snapshots separately and both must match within 10 s; it passed on
  rerun and is queued for a fix.

- **B-04/B-05 core** merged (ADRs 0160–0162). Quick-open uses our own fzf-v2-style
  scorer (written from fzf's MIT documentation; nucleo MPL-2.0 and frizbee were benchmarked
  only): p95 3.3 ms on 50k candidates against the 16 ms budget, 0 allocations per keystroke.
  frizbee was faster but ranked files worst. Project search keeps one `regex-automata`
  cache per worker (the shared cache was 6× slower), at 0.94–1.00× ripgrep on 1.6 GB and
  memory-bandwidth bound. Replace plans files that changed since the search as conflicts;
  open files apply as one undo group. The GUI is unchanged; `picker.rs` should move to
  `Candidates`/`QuickOpen`/`CommandPalette` (ide-search README). Gaps: there is no
  `phoenix-with-deps` fixture yet (benches ran on a synthetic or scratch corpus), deps/_build
  are excluded only as the first path component, and initials queries need ranking work.
- **B-02 editor integration** merged (ADRs 0150–0153). The editor is bound to ide-doc:
  undoing back to the saved text clears dirty, saves run in the background with the
  conflict prompt, 1 s snapshots, and lossy files open read-only. One ide-index parse per
  Elixir tab drives highlighting, folds, brackets, auto-pair, the Application view and
  breadcrumbs, with queries compiled off the UI thread. `ttw.s1` p50 went from 178 to 95 ms
  cold (1.12× floor). `edit.open` 10k is 14.6 ms p95 against the 16 ms budget; `edit.input` is 13.6 ms p95 at
  10k and 13.5 at 50k (llvmpipe). A 50k-line file opens highlighted in about 12 ms, with the
  full parse in the background. Recovery after kill -9 is tested (Restore / Discard / Decide
  Later). No soft wrap, because it cost 30 ms on first draw. Gaps: the HEEx query still
  compiles on the UI thread; `end` doesn't dedent; Enter inserts LF in CRLF files; LSP
  didChange is left to C-04; recovery is all-or-nothing; perf-e2e has no edit scenarios.
  Infra: cargo fingerprints don't depend on the path, so a target dir shared between
  worktrees mounted at the same `/w` can serve stale artifacts. The lead's GUI check now
  runs `cargo clean -p <workspace crates>` first.

- **A-03 fixture half** (ADRs 0180–0184; comparator half not started). `fixtures/manifest.toml`
  lists every fixture with source, pin, licence, size and the budgets that use it.
  `cargo xtask fixtures fetch` pins hexpm (`phoenix-with-deps`, Apache-2.0, 156 deps,
  138 MB) and elixir-ls (`umbrella-with-deps`, Apache-2.0, 16 deps, 53 MB) by commit,
  `mix.lock` SHA-256 and a deps digest, with the pinned toolchain and isolated Mix/Hex homes,
  into `<target>/fixtures`. A seeded generator writes `parse-3k`, `large-file-10k`,
  `large-file` (50k) and `large-file-200k`; tree-sitter-elixir parses all of them cleanly.
  New committed fixtures: DB-free Phoenix app, generated path/platform tree, distributed,
  package shapes, fault inputs. Re-measured (docs/perf/a-03-fixtures.md): `fs.walk` 2.1×,
  `index.cold` 1.8×, quick-open p95 3.2 ms, project search 0.2–0.75× rg, all met.
  **`index.reparse` fails on parse-3k: p95 ≈ 6.6 ms against 2 ms.** tree-sitter-elixir
  reparses are superlinear in stab-clause blocks; real files take 4–20 ms. This is for the
  ide-index owner. Also found a scanner bug: `not in?(…)` lexes as the `not in` operator.
  CI fetching is proposed in ADR 0184 (protected workflows).
- **C-05 job runner** merged (ADRs 0170–0172). `ide-mix::jobs` has one queue per build root
  with visible Queued/WaitingForMix states (Mix's lock detected from stderr), §8.4 records
  (env var names only) and coalescing. It requires a `TrustedProject` token, so untrusted
  projects get 0 spawns. While a user compile or test runs, Expert is lowered through a
  `Background` trait in ide-mix and `ide_lsp::PriorityHandle`. Acceptance, 7 interleaved
  trials on 4 CPUs: the test ran at 1.10× its solo time with Low, against 1.20× with no
  control. Two Linux bugs found and fixed in ide-proc: nice is per thread, so it is now
  applied to every `/proc/<pid>/task` entry; and BEAM's `erl_child_setup` calls `setsid`,
  so descendants are now followed by parent PID. Open for A-07: on Unix, stop and leak
  checks share that setsid blind spot. `compile.redundant` = 0 on perf-e2e; it is only
  meaningful once the GUI routes its Mix work through the queue (ide-mix README, 9 steps).
  Fixed the epmd flake: ETXTBSY from a concurrently forked child, 6 in 240 failures before, 0 after.
- **CI red on 5cd3cca, lead fix:** the B-03 git-parity tests had never run in CI. The runners'
  newer git now follows gitignore(5) for `a**/b`, so the test pinning the known differences
  accepts either git verdict but still fails if gix's verdict changes. The parity tests are
  now Unix-only: their random names are illegal on Windows, and `core.ignorecase=false`
  doesn't hold on NTFS.
- **GitHub Actions blocked (2026-12-18, from the d90efca run on):** jobs don't start
  ("recent account payments have failed or your spending limit needs to be increased").
  **The founder needs to act on the billing.** `demo-latest` is still the 5cd3cca build,
  which includes B-02. Until Actions is back, merges are verified locally: workspace checks,
  the GUI in Docker, and xwin compile checks. Windows and macOS tests and new demo builds
  wait. Once it's back, re-run CI on main's head and check the cost of the macOS jobs (macOS
  minutes are billed at about 10×).
- **A-07 setsid / crash cleanup** merged (ADRs 0210–0212). On Unix, owned trees now include
  `setsid` descendants by parent-PID ancestry. Escapees are recorded by (pid, start time)
  and signalled through pidfds; epmd and finished daemons are spared. A lazily started
  `iridis-reaper` (the same binary, entered from a pre-main constructor) cleans up owned
  trees when the IDE is killed with -9: all 6 owned processes were gone in about 1.03 s over 5
  runs, and a real BEAM with a stubborn port in 1.07 s. This closes the ADR 0004 gap
  "Unix trees surviving an IDE crash". Instruction counts went down: spawn −9.5%, stop
  −40%, `live_processes` −35%. The first spawn now costs 366 µs against 162 µs because it
  starts the reaper, which uses 1.9 MB RSS. Behaviour change: stopping a tree whose port
  programs ignore EOF reports Forced instead of a falsely Graceful stop that leaked them.
  macOS is compile-checked only. ADR 0212's CI text (real-BEAM proc tests, plus a
  `proc-macos` job) stays proposed until GitHub Actions billing is back.
- **index.reparse fixed** (ADRs 0200–0202): p95 on parse-3k went from 6.6 ms to 0.10 ms (budget 2 ms).
  Root cause: tree-sitter-elixir 0.3.5 has no `word` rule, so in stab clauses a GLR
  "phantom" version lexes `end` as an identifier and survives to EOF. That makes every node
  fragile, so incremental reparse reuses nothing. Fix: a load-time reserved-`end` lexer
  wrapper on a copy of the ABI-14 `TSLanguage`; it is guarded and falls back, `patch_is_applied`
  fails if it stops applying, and the grammar is now pinned `=0.3.5`. Trees are identical on
  all 4,525 corpus files. Plus an edit-local symbol refresh that matched a full extraction in
  all 84,105 corpus cases, with 0 allocations. Per-keystroke `edit`: 10k 32 → 0.25 ms, 50k
  236 → about 2 ms; Callgrind −97 to −99.8%. Cold parse 10k: 60 → about 48 ms. Scanner
  `not in?` fixed; scan_diff is 0 differing on 4,525 files. The lead applied ADR 0202: the
  CI fixtures job gates on scan_diff, reserved_end and incremental again. Left: about 1 µs
  per sibling at 200k lines (12–40 ms keystroke), `outline_into` takes about 22 ms at 200k, and an
  upstream report is drafted in docs/upstream/ but not filed. The lane's download of the
  tree-sitter CLI was refused by the permission classifier, and it did not work around that.
- **C-01 GUI lane** merged (ADRs 0190–0195). **P0 closed:** an untrusted folder spawns nothing;
  the g9 test with tripwires, the audit log and the process table passes. Trust banner with
  the §9.2 wording, restricted mode, trusted-folders list, revoke (calls `queue.revoke`
  first). ide-exunit and ide-runtime now require the token. Provisional → probed
  Application view. ide-fs in the GUI: dimmed ignored/deps/build entries, lazy `deps/`,
  file ops with a delete confirmation, changed-on-disk prompt. The interim
  `tree_walk_options` is gone. Quick-open and palette run on ide-search (p95 3.4 ms on 50k,
  0 allocations per keystroke) with aliases; disabled commands show their reason. Project
  search panel (Ctrl+Shift+F) with a replace preview: per-edit toggles, conflicts, one undo
  per open file. Perf: `ttw.s1.cold` 113 → 102 ms (1.16× floor), launch about 91 ms. A perf-only
  trust store fsync regression was found and fixed. `edit.open` 10k reads 18–20 ms p95 under
  Xvfb for base and new alike: the work is ≤ 3.5 ms each phase and the rest is frame pacing,
  so it needs a real-GPU/CI check. Left: SessionStore restore, the compare view, a Files
  context menu, search niceties, and C-05 GUI steps 3–5, 8 and 9. Requests: a cancel handle
  for `probe::run` (ide-mix), stop-by-run-id (ide-proc). Windows native tests and demo
  wait for Actions.
- **GitHub Actions disabled at the founder's request** (2026-12-18). They didn't want CI
  running on the private repo because of cost. `ci`, `demo` and `perf-nightly` were turned off
  with `gh workflow disable`; the workflow files stay in the repo, and `gh workflow enable`
  reverses this. From now on every merge is verified locally (workspace checks, GUI in
  Docker, xwin compile checks), and Windows demo builds happen without Actions. ADRs 0184,
  0202 and 0212 describe CI jobs that won't run while Actions is off.
- **C-11/C-12 Hex core** merged (ADRs 0230–0235).
  - `ide-hex`: hex.pm client (ureq, User-Agent `iridis/<version>`, rate limits and 429 honoured, ETag cache with 10 min / 24 h TTLs, provenance with fetch time and the network vs IDE split).
  - `mix.lock` is read as text; version and requirement handling matches Elixir.
  - The default requirement equals hex.pm's `mix.exs` snippet for every recorded and live package; pre-releases and retired releases are excluded.
  - Installed docs via `Code.fetch_docs` need the trust token. Docs output is sanitized Markdown data.
  - The edit planner covers all §11.1 package fixtures: style-matching insertion, routing to an existing declaration, copy-only for non-literal deps, and the umbrella target. The preview is byte-identical to the edit, and one undo reverts it.
  - The lead applied the ADR 0235 budget `hex.search` p95 ≤ 2 ms (measured 0.57 ms) and added its manifest entry. The lead also removed `oidc_claims` (publisher accounts) from the recorded responses.
  - GUI checklist in the ide-hex README. Left: GUI, C-13.
- **Infra (lead):** an agent had been building into main's `target/`. Because cargo fingerprints don't depend on the path, main's `cargo xtask` binary and possibly its test binaries came from that agent's worktree, so the lead's local checks could have tested the wrong tree. That agent was told to stop, and the lead now verifies in a lead-only `CARGO_TARGET_DIR`. Main at the hex merge was re-verified from clean, and all checks pass.
- **C-09 git core** merged (ADRs 0220–0225).
  - `ide-git` is built on gix 0.91 plus imara-diff. git2 was rejected: libgit2 is GPL-2.0 with a linking exception.
  - Status vs `git status --porcelain=v2`, by repo:

    | Repo | ide-git | git |
    |---|---:|---:|
    | phoenix-with-deps, stat-dirty | 11.5 ms | 69 ms |
    | phoenix-with-deps, clean | 2.2 ms | 3.0 ms |
    | 100k files | 63–67 ms | 51.5 ms |

    At 100k files gix's untracked walk dominates; using the ide-fs walk is a follow-up in ADR 0220.
  - Scoped refreshes take 0.015–8 ms. An external `git add` shows up about 51 ms later.
  - Line markers: about 4k instructions and 0.47 µs median per keystroke, 0 allocations.
  - No-write proof: a test repo where plain `git status` would rewrite the index shows unchanged mtimes and contents and no watcher events. Filter drivers are disabled.
  - Lead applied ADR 0225, making ide-git a hot crate, and fixed a non-Linux-only clippy lint in ide-fs `sys::Buf` (`default_constructed_unit_structs`). That lint only fires for Windows and macOS targets, so local Linux checks missed it.
  - GUI checklist (12 steps) is in the ide-git README.
- **Queued P-01–P-04 (tickets.md §7.7)** at the founder's request: remove the remaining full
  re-checks. P-01 is the dependency index cache keyed by `mix.lock`; P-02 is git status from
  ide-fs's tree and watcher events; P-03 is state persisted across opens (FSEvents or USN
  journal replay, re-stat on Linux); P-04 is tree snapshots that share structure. They are
  queued and must not add agents: each starts only when an existing lane frees up, P-01 and
  P-02 first.
- **C-04 language features** merged (ADRs 0240–0245).
  - Expert client in the GUI:
    - incremental `didChange` batched every 40 ms on ide-doc versions
    - diagnostics: squiggles, gutter, one Problems list (Ctrl+Shift+M), mapped through edits
    - F12 / Ctrl+click definition into `deps/`, Navigate Back, Shift+F12 references
    - hover, and completion (Ctrl+Space, snippets, filtered on the client with ide-search); docs sanitized via ide-hex (ADR 0234)
    - Expert status with a crash countdown and Restart; recovered 0.8 s after a kill -9
  - Locale fix: Expert gets a UTF-8 locale plus `+fnu`. The test passes in 2.9 s; the negative control hangs 60 s.
  - LSP cost per keystroke: p50 1.1–1.4 µs, or about 250 µs p95 with 129 diagnostics, because gpui-base clears its set on each edit.
  - `s2f.diag` about 250–275 ms, almost all Expert; the IDE's share is 0.3–15 ms. No startup regression.
  - Left: HEEx completion test, snippet tab stops, rename and code actions, the Problems column counts bytes, an `s2f.diag` perf-e2e scenario. Windows is compile-checked only.
- **Phase D ExUnit core** merged (ADRs 0250–0256). tickets.md §7.4: the epics are now tickets D-01 to D-04, each with core and GUI parts.
  - D-01: static discovery plus a `Catalog` with stable test identities, reconciled with runtime events.
  - D-02: `Target`s with their exact commands; `TestJob` goes through the C-05 queue, and a cancel is never a pass.
  - D-03: `FailureView` with a bounded diff, classified frames, truncated output and a reproduction line.
  - D-04: `StaleScheduler`, off by default, 150 ms debounce, deferring to user runs, never untrusted.
  - Real Elixir: all 72 node and failed-only targets on library/umbrella select exactly their tests, and the 15 gated tests pass.
  - 5,000-test stream: about 1.4 µs per event, 0 allocations per known test. Discovery: hexpm's 5,857 tests in 16.6 ms, 0.31 ms when unchanged.
  - Lead applied the ADR 0256 budget `s2f.test.ide` p95 ≤ 200 ms on `library`, plus its manifest entry.
  - Lead also stopped two `mix run` nodes an earlier lane had leaked; they had been orphaned for 4.5 h in `scratchpad/dist`.
  - Left: all D GUI work (9-step checklist in the ide-exunit README).
- **Founder confirmed the working mode (2026-12-18):** keep working through tickets autonomously with up to 3 agents, using the same decision process as the overnight run (research, ADR, priorities perf > devx > polish). Lead decision: build the Windows demo locally by cross-compiling, with shader bytecode extracted from the known-good published exe (`GPUI_SHADERS_DIR`); lane started, ADR 0280+. Running lanes: P-01/P-02, D GUI, demo cross-build.
- **Windows demo builds locally** (ADR 0280). `cargo xtask demo shaders|windows|check`
  extracts the fxc-compiled DXBC shaders from the known-good published exe (15 blobs, 16
  names; mapping verified by stage, RDEF, signatures and blob order) and cross-builds with
  `cargo xwin` in Docker using `GPUI_SHADERS_DIR`. It packages the zip as demo.yml did. Checks
  against the CI exe: same 36 DLLs, byte-identical shaders, same manifest, 1.08× the size. It
  has not been run on Windows; no Wine here. Published as the pre-release `demo-local`
  (product code = 32f35b9). Gap: the zip has no third-party licence notices (also true of
  the CI zip), which must be fixed before any public build (F-02).
- **P-01/P-02 incremental work** merged (ADRs 0260–0263).
  - P-01: a dependency index cache in the user cache directory, keyed by each `mix.lock`
    entry plus the scanner/grammar revision. It lives in the new leaf crate `ide-mixlock`
    (ADR 0261). Path, git and override deps are stat-validated, and corrupt files are
    discarded. Warm open of `phoenix-with-deps`: 5.96 ms against 12.8 ms cold, with
    results identical to a fresh scan. Lead applied the ADR 0262 budget
    `index.open_cached` (p95 ≤ 10 ms on `phoenix-with-deps`) and its manifest entry.
  - Merge fix: D's `Scanner::exunit_decls_into` changed the scanner's output, so the
    lead bumped `FACTS_REVISION` to 2 and updated the source-hash guard. That guard
    exists to catch exactly this.
  - P-02: untracked files come from the ide-fs `ProjectTree`, with a scoped gix walk
    only for directories the tree did not load. First status on the 100k synthetic repo:
    37 ms against 50 ms for git (was 64 ms). Identical to git in a randomized
    oracle test; still no repository writes. Case-insensitive filesystems fall back to
    the full walk.
  - Found: gix 0.91 collapses untracked directories differently from git in one
    case (ADR 0263 lists it); it can be reported upstream.
  - Windows clippy passes for ide-fs, ide-index, ide-git and ide-mixlock (cargo xwin).
- **P-03/P-04 lane started** (ADRs 0300–0309): tree snapshots that share structure, then session state persisted across opens. Running lanes: D GUI, Phase E runtime core, P-03/P-04.
- **F-02 notices, the generated half** (ADR 0281). `cargo xtask notices` builds
  `THIRD-PARTY-NOTICES.txt` from ide-ui's normal-dependency graph on the target: 485 crates,
  276 distinct texts, 860 KB. The 19 crates whose package has no licence file get the
  vendored MIT or Apache-2.0 text under their Cargo.toml authors. `demo windows` puts the
  file in the zip. Still the founder's: the licence for Iridis itself and the trademark
  check. Before a public release, check the 19 fallback crates against their repositories.
  - `demo-local` republished from 3a83ce5 with the notices and the P-01/P-02 work (zip sha256 203654f3…). It passes the same checks as before against the CI exe and is still untested on Windows.
- **Phase E BEAM workspace core** merged (ADRs 0290–0297). tickets.md §7.5: the epics are now tickets E-01 to E-05, each with core and GUI parts.
  - E-01: `RuntimeRun` (instrumented or plain, pipes or PTY), RT-01 header, states that say why the helper is absent; a missing helper is never injected (it would abort the boot); detach leaves no helper process or cache, stop leaves nothing.
  - E-02: persistent `SupervisionTree` and `ProcessTable` with restart detection and an incremental refresh: reduction stamps as dirty bits in the helper (helper 0.2.0, capability bits 3–5). 10,000 processes, release: tree refresh p50 2.4–2.8 ms → 0.22–0.25 ms; 2,000-row process refresh 6.1–8.7 ms → 1.5–1.6 ms with ~1 row on the wire. Helper idle: one process, ~18 KB, ~1 reduction per 2 s.
  - E-03: lazy `TermView` with fetch by path and page, masking along paths, `Inspector` states; Big snapshot → view p50 1.35 ms.
  - E-04: SOURCE request and `source::link` with "compiled source" differences (VM runs older code, source changed, unsaved edits) and toolchain remapping.
  - E-05: the header follows distribution started by the app; reconnect generation tested.
  - 8 gated tests in `crates/ide-runtime/tests/phase_e.rs`; instruction benches in `benches/instr_runtime_models.rs`; `docs/perf/e-runtime.md`.
  - Budget proposal for the lead: ADR 0297 (exact TOML). Left: all E GUI work (8-step checklist in the ide-runtime README).
  - Lead applied the ADR 0297 budgets (`runtime.refresh.incremental` p95 ≤ 10 ms and `runtime.refresh.full` p95 ≤ 25 ms on `otp-lab-10k`; `runtime.state` p95 ≤ 10 ms on `otp-lab`), adding both as harness fixtures in the manifest. 17 budgets. Lead re-ran the 21 gated ide-runtime tests, `helper --check` with OTP 27, the GUI check and Windows clippy.
- **C-08/C-13 core lane started** (ADRs 0310–0319): warm on open, and fetch with rollback for dependency edits. GUI parts wait for the D GUI lane to finish in ide-ui. Running lanes: D GUI, P-03/P-04, C-08/C-13. Disk is the constraint (~13 GB free); lanes build with `CARGO_INCREMENTAL=0` and line-tables-only debug info.
- **Phase D GUI** on `ticket/d-gui` (ADRs 0270–0275, docs/perf/d-gui.md), with C-05 GUI steps 3, 5 and 9.
  - TESTS navigator (from source before trust and before any run, then live), gutter markers that run their line, palette and context-menu run actions, disabled with the reason when untrusted.
  - RUN dock for test runs and Mix jobs: exact command, Queued / Waiting for Mix (held by process N), Stop/Cancel, records, bounded output. Palette Mix: Compile / Get Dependencies / Run Task… through the queue.
  - TEST RESULTS (W2): left/right with diff highlights, clickable frames, reruns with seed, Copy reproduction, Rerun All Failed. Stale on save: off by default, persisted in `settings.txt`.
  - 5,018-test run: event → frame p95 7.8–11.4 ms. `s2f.test.ide` p50 161.5 / p95 179.4 ms in the proposed perf-e2e scenario (TOML in ADR 0275); perf-e2e now judges budgets on `.ide` parts. No startup or edit.input regression.
  - Left: C-05 step 8 (needs C-08); the gutter has no tooltip; no keybindings for test commands.
- **Phase D GUI and C-05 GUI steps** merged (ADRs 0270–0275); D-01 to D-04 are done.
  - The TESTS navigator, gutter run markers, the RUN dock (queue states, "Waiting for Mix",
    the exact command), the W2 failure panel, stale-on-save, and the Mix commands through the
    job queue.
  - perf-e2e now checks budgets on split parts. Before this, the `s2f.test.ide` budget was
    never actually checked.
  - Lead applied the ADR 0275 scenario `s2f-library` to perf/e2e.toml. It measured
    `s2f.test.ide` at p95 179 ms against a 200 ms budget.
  - Streaming 5,018 tests: event to drawn frame p95 ≤ 11.4 ms.
  - No startup regression, though `ttw.s1` p95 on hexpm went from 97 to 106 ms; watch it.
  - Lead re-ran: GUI check (40 passed), the 15 gated ExUnit tests, and Windows clippy for
    ide-ui, ide-mix and ide-exunit.
  - Left for C-08: C-05 step 8 (jobs with `Origin::WarmOnOpen` appear in the dock as is).
- **Phase C GUI lane started** (ADRs 0320–0329): the C-09 git GUI, the C-11/C-12 Hex GUI, and the B-06 leftovers (session restore, compare view, Files context menu). Running lanes: P-03/P-04, C-08/C-13 core, Phase C GUI.
- **P-03/P-04** merged (ADRs 0300–0304).
  - P-04: tree snapshots share copy-on-write chunks. A one-file refresh on a 100k-entry tree
    went from 3.1–4.3 ms to 19–38 µs, and publishing now costs nothing. The walk sort uses a
    key built once per entry: `walk_phoenix` −19% instructions.
  - P-03: the tree, git stat data and project index are saved and re-validated by re-stat on
    open. Warm tree open on phoenix-with-deps: 0.31 ms against 1.63 ms. Repeat git status:
    11.8 → 2.6 ms.
  - The macOS FSEvents and Windows USN backends are deferred (the trait exists; re-stat runs
    everywhere).
  - Not yet used by ide-ui: `Persist` for `FsWorkspace::open_with`, the git `stat_cache` and
    the index project cache are all opt-in.
  - Lead applied the ADR 0304 budget `open.warm` (p95 ≤ 1.0 ms, phoenix-with-deps). 18 budgets.
  - Lead fixed a race in the ide-runtime test `drop_policy_discards_and_marks`: the last event
    was sent after the request whose reply the test waits on.
- **Founder questioned the startup numbers (2026-12-18):** about 100 ms to open a file is about 300 M cycles.
  - Lead measured the same release binary on this laptop's Intel iGPU (ANV under Xvfb with
    `MESA_VK_WSI_DEBUG=sw`, warm driver shader cache). The window is ready at ~50 ms instead
    of ~94 ms on lavapipe, but the file still shows at ~103–113 ms.
  - The gap is tree-sitter's `Query::new` for the 4 KB, 38-pattern Elixir `highlights.scm`:
    82–99 ms (~250–300 M cycles). Software rendering hid it behind the window, and the old
    floor included it.
  - New ticket P-05 (tickets.md §7.7), lane started (ADRs 0330–0339): no run-time query
    compile, a GPU mode for perf-e2e, a stricter floor, and a GPUI init/window breakdown.
- **Phase C GUI** on `ticket/c-gui` (ADRs 0320–0328, docs/perf/c-gui.md). This covers C-09
  GUI, C-11/C-12 GUI and the B-06 leftovers.
  - Git (all 12 checklist steps in the ide-git README). The repository is discovered off the
    UI thread, and the status service is fed the first tree and the P-03 stat cache.
  - Files shows coloured names, letters and folder dots. The status bar has the branch with
    "n changed". The CHANGES navigator lists every changed path.
  - Open files have change bars in the gutter and marks in the scrollbar, and they follow
    typing. Alt+F5 / Shift+Alt+F5 jump between changes.
  - A diff view shows the index against the buffer (or `HEAD` against the index), side by
    side or unified, with Copy as Patch. Filter drivers follow trust.
  - Hex (ide-hex README steps 1–8 and 10). The PACKAGES navigator has debounced search,
    sort, More results and Retry, the declared dependencies with Open source and Docs, and
    provenance on every list.
  - The package view chooses release, requirement (checked live), `only:`, Runtime and the
    target `mix.exs`. It previews the whole-file diff.
  - Add Dependency is trusted only. It makes one undoable editor edit, or an atomic write
    when `mix.exs` is not open, then opens `mix.exs` at the new line. The work stops there:
    `Workspace::dependency_added` is the C-13 hook.
  - Not done: native rendering of installed docs. Docs opens HexDocs at the locked version
    instead.
  - B-06: the session (files, cursors, selections, scroll, active tab, navigator, bottom
    panel, expanded folders) goes through `SessionStore`, and the legacy files still load.
  - B-06: Compare for a file changed on disk, with Reload from Disk and Keep Mine.
  - B-06: a Files context menu with Reveal, Copy Path, Copy Relative Path and Open Changes.
    The navigator tabs are icons with tooltips.
  - No startup or `edit.input` regression (6 interleaved rounds). With a `.git`, `ttw.s1`
    p50 was 113.5 ms against 117.6 ms on main (20 alternating launches each).
  - On `big100k` the badges and rows build in 0.7–1.1 ms off the UI thread.
  - Stripped binary +6.97 MB (gix and the new UI).
  - Proposed for the lead: ADR 0328's `ttw-library-git` scenario (exact TOML). The harness
    support (`git`, `git_modify`) is already in xtask.
- **Phase C GUI merged** (C-09, C-11/C-12 GUI, B-06 leftovers; ADRs 0320–0328). The lead
  applied ADR 0328's `ttw-library-git` scenario to perf/e2e.toml (no budget yet: `ttw.s1`
  has none) and marked 0328 accepted. Open: native rendering of installed docs (C-11), a
  `hex.search` perf span, the C-13 GUI at the `dependency_added` hook. Watch the binary:
  +6.97 MB stripped from gix and the new UI. Phase E GUI lane started (ADRs 0340–0349).
- **P-05** startup critical path on a real GPU (branch `ticket/p-05-startup`, ADRs 0330–0333,
  `docs/perf/p-05-startup.md`):
  - Highlighting compiles no query (ADR 0330). `highlights.scm` is written as Rust rules over
    the tree, and the query engine is a test-only oracle. Spans are identical on 115 fixtures
    and 2,868 phoenix-with-deps files. Preparation went from 82–180 ms to ~25 µs. The
    first-screen instruction count went from 1,139 M to 0.65 M; per window it is −76%.
  - perf-e2e `--gpu software|intel|system` and `--shader-cache warm|cold`. The app records
    its adapter and the harness checks it. GPU runs are kept out of budget proposals (ADR 0331).
  - `--perf-floor` is the platform only: exec, GPUI init, one window, one frame (ADR 0332).
    The proposed `perf/e2e.toml` is in the ADR, for the lead to apply.
  - GPU floor breakdown (ADR 0333), ~43 ms in all:
    - `vkCreateDevice` 13 ms;
    - naga translating GPUI's WGSL twice, 7 ms;
    - pipelines 7 ms;
    - Vulkan instance 5 ms;
    - GPUI init ~6 ms.

    The harness's Xvfb now runs `-noreset`: a resetting server cost every back-to-back GUI
    run 7–8 ms. Upstream recommendations for GPUI are in the ADR.
  - Intel warm, interleaved, n=60: `ttw.s1.cold` went from 115.7 to 57.1 ms p50; the floor
    is 46.7 ms (ttw.s1 − floor ≈ 10 ms). Software: 105.9 → 93.5 ms, floor 84.2 ms.
- **P-05 merged** (ADRs 0330–0333). Highlighting no longer compiles tree-sitter queries:
  the 48 Elixir/HEEx patterns are Rust rules, identical to the query engine on 22,617
  comparisons (fixtures and phoenix-with-deps); startup preparation 82–180 ms → 22–26 µs.
  Intel GPU, warm shader cache, n=60 interleaved: `ttw.s1` p50 115.7 → 57.1 ms (floor
  46.7, so 10.4 ms of our own work remains); software renderer 105.9 → 93.5 ms. perf-e2e
  gains `--gpu` and `--shader-cache`, and its Xvfb runs `-noreset` (a 7–8 ms harness
  artifact). The lead applied ADR 0332's floor redefinition to perf/e2e.toml. GPUI's own
  startup costs and upstream recommendations are in ADR 0333 (not filed yet). New ticket
  P-06: put the P-01/P-03 caches on the app's open path.
- **C-08 / C-13 core** ready on `ticket/c-08-c-13` (ADRs 0310–0314; no GUI).
  - C-08 `ide-mix::warm`: opt-in, trusted-only warm-up (`deps.get` only when files show a
    missing or outdated dependency, then a dev compile; `"test"` opt-in), one step at a
    time through the C-05 queue as `Origin::WarmOnOpen` at nice 10. User jobs overtake
    queued warm compiles; a running one is promoted where priority can be restored, else
    requeued at once (< 3 s old) or after up to 3× its run time (`WarmYield::bounded`,
    chosen over wait and requeue on 3 interleaved rounds). A warm `deps.get` is never
    stopped.
  - Time to first run on `phoenix` (click → `mix run` done, click 15 s after open): 8.19 →
    0.45 s; with an Expert stand-in 10.05 → 0.58 s; without `deps/` 10.69 → 0.49 s.
    Details: `docs/perf/c-08-c-13.md`. Proposed budgets (ADR 0314): `warm.first_run` p95 ≤
    1.5 s and `warm.yield.handover` p95 ≤ 500 ms on `phoenix`, plus a GUI scenario
    `warm-phoenix` with two new markers.
  - C-13 `ide-hex::fetch`: `DepTransaction` snapshots mix.exs and mix.lock (bytes and
    hash) and lists `deps/` and `_build`, applies the C-12 plan, runs `deps.get` through
    the queue with a start hook stamping both files, and returns the lock diff, installed
    deps and a `Rollback`. A file is restorable only while it is exactly what this operation
    left; anything else is a conflict and is never written. G14 and G15 pass with real
    `mix` against a local signed Hex repository (gated tests in `crates/ide-hex/tests/fetch.rs`).
  - GUI checklists: end of `crates/ide-mix/README.md` and `crates/ide-hex/README.md`.
- **C-08/C-13 core merged** (ADRs 0310–0314). Warm-on-open (opt-in, trusted only): first
  `mix run` clicked 15 s after opening `phoenix` 8.19 s → 0.45 s (10.05 → 0.58 s with an
  Expert stand-in compiling). User jobs overtake queued warm compiles; a running warm
  compile is promoted where priority can be restored, else `WarmYield::Bounded` (requeue
  if it started < 3 s ago, else allow up to 3× its run time). Hand-over p95 0.34 s under
  load. C-13: dependency fetch as one transaction with rollback; G14 and G15 pass against a
  local signed Hex repository (nothing sent to hex.pm). The lead applied ADR 0314's budgets
  (`warm.first_run` p95 ≤ 1500 ms, `warm.yield.handover` p95 ≤ 500 ms on `phoenix`) and the
  manifest entry. Open: the C-08/C-13 GUI halves, the `warm-phoenix` perf-e2e scenario and
  its markers, a starvation detector (ADR 0310 option E), macOS/Windows measurements.
- **Phase E GUI** on `ticket/e-gui` (ADRs 0340–0346, docs/perf/e-gui.md). This covers the
  `crates/ide-runtime` README GUI checklist, steps 1–7, and step 8 as a proposal.
  - Run, Run Plain and Run in IEx work in trusted folders. In untrusted ones they are
    disabled with the trust prompt.
  - One run per window. Changing folders or revoking trust stops the run, and so does
    quitting (300 ms grace).
  - The helper is installed on the first Run, off the UI thread. The VM's boot compile
    holds the build root through the job queue (`compile.redundant` stays 0).
  - IEx runs in a minimal terminal (vt100 0.18, MIT) in the new CONSOLE tab, instead of
    waiting for C-06 (ADR 0341). Pipe runs write to a 4 MiB line buffer.
  - The RUNTIME view is an editor-area aux view (ADR 0343):
    - the RT-01 header and banners, including "uninstrumented, because …", Detach, and
      what is left after Stop;
    - the supervision tree: it waits for the project's application, then is virtualized,
      with markers for refused, "… N more", restarting, not running and exited children,
      restart badges with the previous PID, and changed rows tinted;
    - the 2,000-row process table, with search, loaded only on demand;
    - nodes;
    - the state inspector on a worker: Loading after 100 ms, Snapshot anyway, masked
      values with Reveal on click, nothing logged;
    - source links, with toolchain files opened read-only.
  - Core additions:
    - `InspectError::from_runtime` and `TermView::row_module`;
    - `refine_module_line` now handles OTP's `-moduledoc`;
    - ide-perf phases 25–31;
    - `perf-e2e --scenarios-file`.
  - No regression in `launch.cold`, `ttw.s1`/`ttw.s2` (llvmpipe and Intel) or
    `edit.input`.
  - `runtime-otp-lab-10k` from the GUI:
    - `runtime.refresh.full` p50 13–15 ms (budget 25);
    - `runtime.refresh.incremental` p50 5–6 ms (budget 10);
    - p95 within both budgets on Intel; over them on llvmpipe at load average 20+.
  - Stripped binary +1.26 MB.
  - Proposed for the lead:
    - ADR 0346's perf/e2e.toml scenario;
    - the budgets comment;
    - the `otp-lab-10k` manifest line.
- **Phase E GUI merged** (ADRs 0340–0346). Run / Run Plain / Run in IEx (minimal vt100
  terminal in CONSOLE; the general terminal stays with C-06), the RUNTIME view (RT-01
  header, supervision tree, process table, nodes, state inspector with masking, source
  links including read-only toolchain sources). Refresh only on request. No startup or
  `edit.input` regression; binary +1.26 MB. The lead applied ADR 0346's
  `runtime-otp-lab-10k` scenario and made it the source of the `runtime.refresh.*` budgets.
  Intel GPU: full p95 20.7 ms, incremental 8.5 ms (budgets 25 / 10). Software renderer:
  26.5 / 24.1 ms, both over; new ticket P-07 rather than a looser budget.
- **C-14 queued** (founder request): a toolchain doctor and installer that detects Elixir/OTP
  (project version files, asdf, mise, Homebrew, the official installer's directory, the
  login-shell PATH), installs prebuilt OTP and Elixir per user with consent, and sets PATH
  for every process the IDE starts without touching shell files unless asked. Starts in
  the next free agent slot.
- **P-06** caches on the app's open path (branch `ticket/p-06-caches`, ADRs 0350–0354,
  `docs/perf/p-06-caches.md`):
  - Folders open from the saved tree (`open_with(…, Persist)`, re-stat, ADR 0350). The
    tree is saved on close and on quit. Tree and index caches follow `IRIDIS_DATA_DIR`.
  - The Linux warm open published only after one inotify watch per directory, which cost
    4.4 ms against 0.9 ms of validation. Now it publishes the validated tree, then watches
    and re-stats (ADR 0354). Fresh-process warm open on phoenix-with-deps: 6.5 → 0.7–2.1 ms
    (a cold walk is 5.3–6.6 ms). With 100 k generated files on the Intel GPU, `ttw.s1` is
    46.8 ms warm against 144.2 ms cold.
  - Workspace index in the GUI (ADR 0351): one worker per folder, started after `ttw.s1`,
    ≤ 4 threads, one app-wide `DepCache` with the project entry. It rebuilds on
    `mix.lock`, `mix deps.*` jobs and sources, and is published by one pointer swap; new
    phase `index.workspace_ready`. Warm reopen: 153 locked + 3 stat dependency hits, 1,110
    project hits, 0 files scanned, 12–14 ms (bench 6–8 ms). Ready 36 ms after `ttw.s1` on
    Intel.
  - Ctrl+T searches project + deps symbols, and go to definition falls back to a syntactic
    match labelled as such when Expert is not ready or finds nothing (ADR 0352).
  - Intel, 6 interleaved rounds, quiet rounds: `launch.cold` −0.3, `ttw.s1.cold` −1.0,
    `ttw.s1.warm` −3.4 ms against main. Software: 0 to +3 ms. `edit.input` work p95 is
    0.38–0.41 frames with or without a continuously rebuilding index.
  - perf-e2e gains `fixture_project` and a 2.1 s racy wait for warm scenarios.
    Proposed for the lead: `ttw-phoenix-cold`/`ttw-phoenix-warm` (exact TOML in ADR 0353).
    No budget change.
  - `Phase::WorkspaceIndexReady` is discriminant 32. It was renumbered from 25 when
    merging main, after Phase E's runtime phases.
- **P-06 merged** (ADRs 0350–0354). Folders open from the saved tree (validated by
  re-stat; the Linux warm open now publishes before adding inotify watches: phoenix-with-deps
  6.5 → 0.7–2.1 ms, 101k entries 18.6–39.9 → 6.8–11.6 ms). The GUI builds a workspace
  index after `ttw.s1` from the dependency and project caches (warm reopen: 156/156 deps and
  1,110/1,110 project files from cache, 12–14 ms on 4 threads), with Ctrl+T symbol search
  and syntactic go-to-definition when Expert is not ready. Intel GPU `ttw.s1.warm` on
  phoenix-with-deps 51.2 → 47.2 ms; with 100k extra files 46.8 ms warm against 144.2 cold.
  No `edit.input` regression. The lead applied ADR 0353's `ttw-phoenix-cold`/`-warm`
  scenarios.
- **`demo-local` republished from 8305518** (cross-built with `cargo xtask demo windows`):
  zip 17,979,228 bytes, sha256 2fafc9823edd2ebe551f93dc78f0e0be80e3369800e8f9824faab741c34551b3.
  Same 36 DLL imports, shaders and manifest as the `demo-latest` exe; exe 1.41× its size.
  Adds P-05 startup, P-06 caches, the ExUnit cockpit, git and Hex GUIs, session restore
  and the runtime workspace. Still untested on Windows.
- **C-07 merged** (ADRs 0360–0364). Expert formats when ready; otherwise, or after 1 s,
  Iridis's own runner (`Mix.Tasks.Format.formatter_for_file`, never compiles) does, so
  umbrella subdirectories, `import_deps` and plugins resolve as `mix format` does. The
  result is one version-checked, undoable minimal edit planned off the UI thread; format on
  save is opt-in and saves once. A split reparse hint cut the UI-thread step for a 5-line
  format in a 10k-line file from ~100 ms to ~5 ms. The lead applied ADR 0364's `format.time`
  budget (p95 ≤ 16 ms on large-file-10k; measured 5.3–5.4 ms). Open: a whole-file reformat
  still costs 65–73 ms on the UI thread, and that step has no budget yet.
- **C-14 merged** (ADRs 0380–0387, new crate `ide-toolchain`). If Elixir or OTP is missing,
  a banner opens the toolchain doctor (found/requested versions, sources, mismatches,
  Expert support). Install is two clicks: prebuilt OTP and Elixir per user into
  `~/.elixir-install` (the official installer's layout), each archive SHA-256-checked
  (27 pinned digests, else the publisher's list, else refused), cancellable with full
  rollback. Everything Iridis starts gets the installed toolchain's PATH; shell profiles
  change only through a separate opt-in that shows the exact lines. Linux clean-account
  install 5.1–8.3 s, then `mix test` passes; detection p95 < 0.6 ms off the UI thread, no
  `ttw.s1` change. The lead applied ADR 0384's `toolchain.detect` budget (p95 ≤ 5 ms).
  Founder checks on macOS and Windows are listed in both demo READMEs.
- Two `ide-git` `no_writes` tests failed once at load average ~23 during the C-14 merge checks and passed on the full re-run and 5 repeat runs; ticket Q-01 makes them deterministic.
- **C-08/C-13 GUI merged** (ADRs 0400–0403). Warm-up on open is a palette dialog setting
  (off by default, per-folder override) with a status-bar item and muted RUN-dock rows that
  show when a user job goes first. Add Dependency now runs the fetch in an editor-area
  panel: progress, lock diff, installed packages, Compile, and Restore on failure (with a
  conflict view if `mix.exs` changed meanwhile). GUI `warm.first_run` p95 904.5 ms against
  1,500 (12.7 s p50 without the warm-up). No startup or `edit.input` regression. The lead
  resolved merge conflicts with C-14 (status bar, aux views, demo READMEs) and applied ADR
  0403's `warm-phoenix` scenario.
- **P-07 merged** (ADRs 0390–0395). The runtime refresh tail was our own redraw in flight
  ("Waiting for :otp_lab" right before the full refresh) plus VM answer time under load;
  GPUI does not make results wait for a frame. Fixes: quiet redraws during a refresh,
  workers build the `Arc`s (apply = pointer swap), git status and its status-bar item set
  together, the helper lists PIDs with `erlang:processes_iterator/0` and reads rows with up
  to 4 readers, and incremental CHILDREN ignore the helper's own reads. Medians of 7
  interleaved rounds' p95, full / incremental: llvmpipe 22.6 / 9.0 → 12.6 / 5.5 ms, Intel
  30.7 / 8.0 → 18.1 / 6.3 ms (budgets 25 / 10). The lead applied ADR 0391's informational
  worker/hand-off metrics. `ide-git` `stat_cache` flaked again under load (Q-01, in progress).
- **First macOS build (founder, Apple Silicon):** the link failed in `ide-proc`'s reaper.
  `start()` kept the pre-main constructor linked by reading `INIT`, the static in
  `__DATA,__mod_init_func`; Apple's linker moves that section's entries into
  `__init_offsets` and removes the section, so `INIT` had no address. Per the founder's
  diagnosis, `start()` now refers to the constructor function `init` (ordinary code, same
  object; `#[used]` keeps `INIT`). The `CTOR_RAN` check is unchanged. Linux debug and
  release reaper tests pass, so the constructor is still linked there. `check-macos` cannot
  catch this (it does not link); only the Mac build can.
- **Founder's first macOS run** (Apple Silicon, after b2ca4dc): the build succeeded; the
  window renders; ⌘Q asks about unsaved files and the other ⌘ shortcuts work; started
  from Finder, the right Elixir is found; the C-14 install worked and "felt snappy"; test
  runs are "VERY fast" with the gutter icons. Smoke: `ui.first_frame` = `editor.file_visible`
  at 500.9 ms on the first run after the build and 177.1 ms on the second (a trace is
  requested; Linux Intel GPU is ~57 ms). UI feedback: "a bit utilitarian and Linux looking
  rather than something more polished like IntelliJ or Xcode", including the install flow.
  New ticket U-01, a visual design pass, to run together with B-07.
- **Founder report: Add Dependency "button was disabled"** (macOS, sample_project). In the
  package view only two controls can be disabled: the **Add to** target picker, disabled by
  design when there is one `mix.exs` (so a single-app project showed a greyed-out button),
  and **Preview Change**, which needs a release, a valid requirement, a target and the
  project model. The view also kept the model it was opened with, so a model that arrived
  late or changed never reached it. Fixed: one target is plain text, Preview Change says
  why it is unavailable, and new project models are pushed into an open package view.
  Correction (founder): the button was not disabled, it was not seen: Add Dependency only
  appears after Preview Change, below the diff. The fixes above stay (the stale model was
  a real latent bug); making the action visible is part of U-01.
- **C-15 queued** (founder request): remove a dependency from PACKAGES or the package view, with preview, usage warning from the workspace index, `mix deps.unlock --unused` in a `DepTransaction`, and Restore.

- **Q-01 done.** The `ide-git` `no_writes` and `stat_cache` tests built "racy" repositories
  whose state depended on all writes landing in one clock second (git and gix compare index
  times in whole seconds); a second boundary under load broke them. They now set every
  timestamp that matters explicitly. Alongside a looping `cargo test --workspace` at load
  8–23: 200 of 200 runs pass (the old tests failed 3 of the 150 runs at load 16–23). Also found:
  PTY children inherit an ignored SIGINT from the IDE process, so Ctrl+C does nothing in a
  PTY then (handed to C-06).
- **C-03 done** (ADRs 0420–0424, `docs/perf/c-03-app-browser.md`). The Application view
  now comes from the workspace index and the application model: apps (umbrella `apps/*`)
  → Modules / Tests → modules → `function/arity` with clause counts → clause heads, a
  filter (`acc.dep` finds `SampleBank.Account.deposit/2`) and keyboard navigation. The
  model is built off the UI thread (~3 ms on phoenix-with-deps, 1,262 modules and 6,818
  functions) and swapped in by pointer. In a trusted folder, macro-made entries appear
  with a *macro* tag once Expert has built (one empty `workspace/symbol` query). The
  prefetch outline is gone; `ttw.s2` now means the view shows the index (with `deps/`):
  phoenix-with-deps cold 903 → 139 ms, library cold 83 → 118 ms (the index starts after
  `ttw.s1`). `launch.cold`, `ttw.s1` and `edit.input` unchanged (paired runs, both
  renderers). Screenshots `docs/demo/img/c03-*.png`.
- **Q-01 and C-03 merged** (ADRs 0420–0424). Q-01: the `ide-git` tests set timestamps
  explicitly (git compares index times in whole seconds), 200/200 runs alongside a looping
  workspace test at load 8–23. C-03: the Application view is built from the workspace index
  and the app model (app → module → function/arity → clauses), virtualized, with filter and
  keyboard, clauses parsed on a module's first open, and macro-generated entries from
  Expert's `workspace/symbol` in italics. `ttw.s2` now waits for the view: phoenix-with-deps
  cold 903 → 139 ms, umbrella 471 → 107 ms, but library 82.7 → 118.4 ms (the index starts
  after `ttw.s1`). The lead applied ADR 0424: `app.browser.*` metrics and the
  `app.browser.cold` budget (p95 ≤ 250 ms on phoenix-with-deps).
- **C-06 merged** (ADRs 0410–0416; 0341 superseded). New hot crate `ide-term` on
  alacritty_terminal 0.26 (`Term` and the vte parser only; ide-proc owns the PTY). TERMINAL
  tabs in the bottom dock (Ctrl+`), IEx on the same terminal, stack-frame links in TERMINAL,
  RUN and CONSOLE (dependency and OTP sources read-only), run configurations whose secret
  values are prompted at run time and never written. Untrusted folders open the user's own
  shell only after a click, without the toolchain PATH. PTY children now reset inherited
  signal dispositions (an IDE started with SIGINT ignored made Ctrl+C dead in the
  terminal); pipe-mode spawns still inherit it (ADR 0411). 50 MB `cat` flood: 43–52 MB/s,
  UI timer lateness p99 8.6–23.6 ms. The lead applied ADR 0416: `ide-term` in
  hot-crates.toml and the `terminal.flood.ui_lateness` budget (p99 ≤ 33 ms on library).
- **P-08 merged** (ADRs 0430–0435, `docs/perf/p-08-large-file.md`). Bulk edits (reformat,
  undo and redo, project replace) on 10k lines no longer reparse on the UI thread. The text
  and tree move in one pass on the UI thread, a worker reparses incrementally, and the result
  is swapped in with interim edits replayed. UI-thread handler: reformat 73 → 5.4 ms
  (software) and 60 → 6.5 ms (Intel); undo, redo and replace are in the same range. Undo and
  redo now send regions, and so does project replace. The first-screen parse is 160 lines
  instead of 400. The lead accepted ADR 0430: `edit.open` is budgeted as the open's work
  (p95 ~10 ms) and the frame-tick wait is reported as `open_wait_ms`. The lead also accepted
  ADR 0435, a 30-day waiver for a +1.28% codegen-only shift in `depcache::open_cached`.
  `edit.input` and startup are unchanged.
- **C-16 and C-17 queued** (founder idea): a New Project wizard modelled on Spring Initializr (mix/phx/igniter templates, Hex packages, preview, toolchain and trust), and generator preview as a diff before writing. Further ideas recorded for later: evaluate in the running app, call tracing, routes and migrations panels, dependency health, coverage gutter.
- **C-15 merged** (ADRs 0440–0445, `docs/perf/c-15-remove-dep.md`). Dependencies can be
  removed from PACKAGES (Remove button and context menu) or from a package's view. The
  remove view shows a preview equal to the applied edit, uses left in the code (from the
  workspace index, ~20 ms on phoenix-with-deps), and whether another dependency still needs
  the package. Applying runs `mix deps.unlock --unused` in a `DepTransaction`, and optionally
  `deps.clean`, with Restore on failure. The founder's hidden Add Dependency is fixed: the
  preview and add buttons sit in a footer that never scrolls. The lead applied ADR 0445: the
  `packages` fixture description now lists the multi-line tuple shape.
- **Debugger made an alpha must-have** (founder, 2026-12-18: "state of the art ... if we have to build our own, I'm okay with that"). Epic DBG-00 and spike DBG-01 queued next, ahead of C-17. OTP 28+ `erl_debugger` (native breakpoints, no interpretation) and WhatsApp's Apache-2.0 `edb` are the leads to evaluate against `:int`.
- **C-18 queued** (founder idea): a live macro expansion viewer. Call-site expansion step by step; authoring mode re-expands a `defmacro` from the unsaved buffer against a chosen call; `unquote` ↔ output highlighting; hygiene shown; runs in a scratch VM, trusted folders only.
- **U-01 and B-07 merged** (ADRs 0450–0455, `docs/design/README.md`, `docs/perf/u-01-design.md`).
  - **Design system** (`crates/ide-ui/src/design/`): tokens, light and dark palettes that pass a WCAG AA contrast test, OS fonts, and Lucide icons. A token lint backs it with an allowlist that can only shrink.
  - **Restyle:** a 40 px main toolbar that becomes the unified title bar on macOS. Title Case panels, a palette with key chips, and primary actions in footers that never scroll.
  - **Trust:** a modal dialog replaces the banner (founder decision, ADR 0455). Focus starts on Restricted Mode, and any action that needs trust reopens the dialog.
  - **B-07:** themes (light, dark, follow system), UI zoom, settings.txt applied live, a user keymap, and per-OS default bindings.
  - **Cost:** first frame +0.9 / +1.6 ms paired median (llvmpipe / Intel, 50 pairs each), `edit.input` unchanged, binary +0.37 %.
  - **Awaiting:** the founder's macOS judgement.
- **C-16 New Project wizard** (ADRs 0480–0487, `docs/perf/c-16-new-project.md`): an Initializr for Elixir.
  - **Where:** File → New Project… (macOS menu), the welcome screen's New Project… button, and the palette. One page in the editor area, built on the U-01 design system (token lint clean with no allowlist entry; Cancel then Create in a footer that never scrolls; Enter in a field creates).
  - **Templates:** Phoenix (`mix phx.new`: database or none, HTML, LiveView, Tailwind, esbuild, mailer, dashboard, gettext, binary IDs, AGENTS.md, Cowboy, umbrella) and Elixir (`mix new`, `--sup`, `--umbrella`). Flags are kept only if the installed generator's `mix help` lists them, so new generator releases need no code.
  - **Packages:** Hex search plus a curated catalog. A package whose release requires `igniter` gets an "Igniter installer" badge and goes through `mix igniter.new --install`; others are added to `mix.exs` by the dependency planner. Dev and test tools get `only` and `runtime: false`.
  - **Preview:** the exact command (the one that runs), the steps, and the predicted file tree, which gated tests check against real `mix new` and five `mix phx.new` option sets.
  - **Prerequisites:** Hex, Rebar3 and the `phx_new` / `igniter_new` archives as Required rows with the exact command, installed only on click; missing Elixir opens the C-14 doctor.
  - **Safety:** the project is built in a hidden staging folder beside the target and renamed into place; Cancel or a failure leaves nothing. Create is the consent: the new folder is trusted, then opened, so the trust modal (ADR 0455) does not appear; `mix deps.get` runs as a job.
  - **Verified:** Phoenix + PostgreSQL + Oban through the page (58 s with network; Oban's installer added config, supervision child and migration) passes `mix test` (5 passed, PostgreSQL 17 in a throwaway container); `mix new --sup` generates, opens trusted and passes `mix test`. Wizard opens in 50–82 ms to its first frame (debug build, llvmpipe).
  - Screenshots: `docs/demo/img/c16-*.png`. Nothing on the open path; no budgets added; `perf check-budgets` valid.
- **C-16 merged** (ADRs 0480–0487, `docs/perf/c-16-new-project.md`). File → New Project, the
  welcome screen and the palette open a wizard modelled on Spring Initializr.
  - **Templates:** Phoenix (`mix phx.new`) and Elixir (`mix new`). Options come from the installed generator's `mix help`.
  - **Packages:** Hex search and a curated catalog, through Igniter installers where they exist and the dependency planner otherwise.
  - **Preview:** the exact argv and the predicted file tree.
  - **Prerequisites:** Hex, Rebar3 and the generator archives install after a click.
  - **Generation:** runs in a staging folder that is renamed into place. Cancel or failure leaves nothing behind.
  - **Opening:** the new project opens trusted, without the trust dialog.
  - **Verified:** Phoenix + Postgres + Oban passes `mix test`.
- **C-10 ready to merge** (ADRs 0470–0474, `docs/perf/c-10-iteration.md`). Saving never
  restarts a VM. The IDE learns that the running app loaded a change from Mix's own compile
  pub/sub: a loopback listener in `ide-runtime::mix_events`, started with the first session
  and matched to it by the VM's OS pid. Console output is the fallback for compile errors,
  `:noop` and Elixir before 1.18. Nothing runs in the user's VM. "Recompile in IEx" types
  `recompile` only at an empty `iex(N)>` prompt, in trusted folders. Phoenix reloads on the
  next request as before. The console header and terminal tab show the state: *saved ·
  Recompile*, *reloaded · 0.16 s*, *compile error* or *compiled elsewhere*. `s2f.app` on
  phoenix (save → the frame showing *reloaded*): the IDE's share is p95 70 ms on software
  and 71 ms on Intel at load 7–25. The rest is the Phoenix compile in the VM, 120–135 ms
  at low load, so the total p50 is 164–187 ms. The perf driver makes its request once the
  edit is on disk, as a browser's live reload would. The new
  suite counter `vm.restart` is 0. For the lead: the `s2f-app-phoenix` scenario,
  `s2f.app.ide` p95 ≤ 100 ms on phoenix, `vm.restart` = 0 on e2e-suite, the manifest
  entries (ADRs 0472–0473), and a `ctrl-alt-r` Recompile binding for U-01 (ADR 0471).
- **C-10 merged** (ADRs 0470–0474, `docs/perf/c-10-iteration.md`).
  - **Saving never restarts a VM.** Reloaded state comes from Mix's own compile broadcast
    (Elixir 1.18+), counted only from the session's own VM, with console output as the
    fallback.
  - **IEx:** "Recompile in IEx" (Ctrl/Cmd+Alt+R, binding applied by the lead) sends
    `recompile` at an idle prompt, in trusted folders only.
  - **Phoenix** relies on its code reloader. A badge in the run header shows saved, next
    request, then reloaded.
  - **`s2f.app` IDE share:** p95 70 ms on software and 71 ms on Intel, with toolchain
    compile p50 147 and 245 ms. `vm.restart` was 0 in 44 runs.
  - **Lead applied** ADRs 0472/0473: the `s2f-app-phoenix` scenario, the `s2f.app.ide`
    budget (p95 ≤ 100 ms on phoenix), the `vm.restart` budget (0 on e2e-suite), and the
    manifest entries.
  - **Follow-ups:** a rare badge race under heavy load (fixed in hardening batch C,
    ADR 0982), and a per-file "not loaded yet" marker.
- **DBG-01 done** (ADRs 0490–0495, `docs/perf/dbg-01-spike.md`, prototype in
  `spikes/dbg-01/`).
  - **Decision:** our own non-stop debugger agent on OTP's `erl_debugger`, for OTP 29+.
    - Only the process that hits a breakpoint pauses; the rest of the app keeps serving.
    - A module is recompiled with debug info only while it holds a breakpoint, then
      restored.
    - Variables show under their Elixir names.
    - The protocol is our framed channel, not DAP.
  - **Prototype** on the Phoenix fixture: a breakpoint in a controller, hit by a real
    request, shows the stack and `conn`/`products`. Step into, out and over work.
    20 concurrent requests are served while the process is paused. A breakpoint inside a
    one-line fn stops the catalog Agent, and its blocked callers and queued calls are
    listed.
  - **Numbers:**
    - Hit to client: p50 0.2 ms. Step: p50 0.9 ms.
    - `+D` costs nothing measurable.
    - Arming a breakpoint takes 5.8 ms median.
  - **Findings:**
    - OTP 28.5 aborts loading some debug-compiled Elixir under `+D`, so the debugger needs
      OTP 29 (one click via C-14).
    - WhatsApp's `edb` 1.0 freezes the whole node and has no Elixir mapping, so it is a
      reference only.
  - **The epic is now DBG-02…DBG-12:** agent core, protocol and session, stepping,
    variables and eval, Elixir line fidelity (pipelines), BEAM-only features (mailboxes,
    callers about to time out, break on raise and crash, call history), debug a test,
    debug the running app, UI, remote nodes, and `:int` (later).
  - **For the lead to apply:** the proposed `debug.*` budgets, as exact TOML in ADR 0494.
- **DBG-01 merged** (ADRs 0490–0495, `docs/perf/dbg-01-spike.md`, `spikes/dbg-01/`).
  - **Engine:** our own, built on OTP's native `erl_debugger`, for OTP 29+. `edb` pauses the whole node at every stop and is kept as a reference only. The `:int` fallback is deferred to DBG-12.
  - **Prototype, on the Phoenix fixture:** a real request stops in a controller action, with the stack and Elixir-named variables; step into, over and out and continue all work. Twenty concurrent requests are served while that process is paused.
  - **Latency:** break-to-client p95 0.31–0.39 ms; step p95 ≤ 2.1 ms.
  - **Overhead:** `+D` alone shows no measurable cost. Modules are instrumented on demand only while they hold a breakpoint (median 5.8 ms to arm).
  - **OTP 28:** under `+D` it aborts the VM on some debug-compiled Elixir modules (reproducer in the spike), so debugging needs OTP 29.
  - **Lead applied** ADR 0494: the `debug.break`, `debug.step`, `debug.instrument` and `debug.idle_overhead` budgets on `phoenix`.
  - **Next:** DBG-02 → DBG-11 refined in tickets.md.
  - **Not yet reported upstream** (outward-facing): the OTP 28 crash.
- **OTP 28 crash write-up** (`docs/upstream/otp-28-beam-debug-info-literal-abort.md`): a standalone reproducer with no Elixir needed (`spikes/dbg-01/repro/otp28_dbg_literal_abort.escript`). It aborts on OTP 28.5.0.10 under `+D`, and loads without `+D` and on OTP 29.2. Related to erlang/otp#10557, which was closed and fixed for OTP 29 only, so the draft is written as a comment there. The founder files it.
- **Debugger stays Iridis-only for now** (founder decision): no DAP adapter or separate package through the alpha. The engine is kept separable, so release can be revisited with the licence decision (F-02).
- **DBG-02** debug agent core (ADRs 0520–0526, `docs/debug-protocol.md`,
  `docs/perf/dbg-02-agent.md`, gated test `crates/ide-runtime/tests/debug_elixir.rs`):
  - **Engine** in `helper/src/` (`iridis_dbg`, `_guard`, `_compile`, `_table`, `_vars`),
    OTP-only and separable from Iridis (ADR 0526): a plain-message API, schema version 1.
    One adapter, `iridis_dbg_channel`, maps it to the helper's channel (DEBUG requests
    0x0301–0x0309, events 0x0401–0x0405, capability bit 6 only on OTP 29+ with `+D`).
  - **Never paused without an IDE:** a guard process is the node's `erl_debugger` and the
    only holder of resume funs; detach, a lost connection or an agent crash resumes
    everyone and frees the slot. **Never purges:** soft purge only; old code in use gives
    INSTRUMENT_PENDING and a 1 s retry. **Never runs user code in the agent:** frames and
    `inspect` previews are read in short-lived readers with a deadline and a pure fallback.
  - **Breakpoints:** set/clear/list by module and line, resolved to verified, moved or
    unverified (with the reason), scoped to a pid or a registered name; modules instrumented
    on demand and restored to their exact disk bytes; re-instrumented after a reload.
  - **Acceptance on `phoenix` (OTP 29.2):** the spike's scenario (`_params`, `conn`, then
    `products`; 20 concurrent requests served while paused; continue → 200), the one-line fun
    in the catalog Agent, detach with two paused processes, restore with MD5 equal and a
    pending load that completes once the process moves on, a second debugger told the holder.
  - **`debug.instrument`:** p95 42.6 ms (median of 3 runs, load 14–18; budget 100 ms).
  - **Old OTP:** on OTP 27 and 28 no capability; the helper's gated suites unchanged.
  - **Pending:** the gated test on macOS and Windows (founder steps added).
- **DBG-02 merged** (ADRs 0520–0526, `docs/debug-protocol.md`, `docs/perf/dbg-02-agent.md`).
  - **Debug agent in the helper:** a separable engine that depends only on OTP, plus one channel adapter.
  - **The guard process** holds every resume fun, so no process stays paused without an IDE.
  - **Instrumentation:**
    - on demand, with soft purge only and the exact `.beam` restored by MD5;
    - exact line tables with verified, moved or unverified resolution;
    - Elixir-named variables, read in throwaway reader processes with secrets masked;
    - process-scoped breakpoints.
  - **`debug.instrument`:** p95 42.6 ms (budget 100 ms).
  - **Gated tests:** pass on OTP 29.2. OTP 27 and 28 get no debugger capability, and their existing suites are unchanged.
  - **Pending:** the macOS and Windows runs, with founder steps in the demo READMEs.
- **C-17 Generator preview** (ADRs 0510–0517, `docs/perf/c-17-generator-preview.md`): generators run against a scratch copy first, show a diff, and apply as one undoable step.
  - **Where:** the palette (Generate…, Generate LiveView Resource…, Generate Authentication…, Generate Migration…, Undo Last Generator), Files' **New ▸** submenu on a folder (LiveView Resource…, Migration…, Other Generator…; `lib/shop/catalog` suggests the `Catalog` context), and a wand button in the Application view. One Generate view in the editor area, on the U-01 design system (token lint clean with no allowlist entry; footers never scroll).
  - **Form:** `phx.gen.live/html/json/context/schema/auth`, `ecto.gen.migration` and Igniter tasks (installed `*.install` tasks are listed). Context, schema and table (follows the schema until edited); fields with Phoenix 1.8 types (`references`, `array`, `enum` take their extra part), unique and redact. Options show the flag they set and are offered only if the installed Phoenix accepts them. The command box is the exact argv that runs.
  - **Scratch copy:** a persistent per-project mirror in the cache, updated by stat (0.46 ms up to date on `phoenix`, 12.1 ms on `phoenix-with-deps`); `deps/` and dependency builds symlinked (Windows falls back to a copy); locked per project.
  - **Run:** through the job queue in its own lane, trusted folders only (untrusted spawns nothing; the button says Trust Folder…). Known prompts are avoided by flags; others appear as a Yes / No / answer card. Cancel stops the process tree.
  - **Diff:** the scratch compared with its mirror; every new and edited file with +/− and one diff. Files can be unticked. Phoenix's "add these routes" are added to `router.ex` as part of the change and shown in the diff. Unsaved buffers and files changed on disk are conflicts that stop the apply, with Save All offered.
  - **Apply and undo:** writes the previewed bytes (no re-run, so migration timestamps match), atomically, rolling back on failure. Open clean tabs take the new text as one editor edit and stay clean. Undo restores edited files and deletes created files and folders, and asks before leaving files changed since; Redo writes the same bytes. Next Steps lists migrate, routes and `deps.get` (only `deps.get` runs from the page; database commands are copy-only).
  - **Verified:** the gated real-Mix tests run `phx.gen.live` and `phx.gen.auth` on `fixtures/phoenix`. Applying writes exactly the previewed bytes, and undo leaves the tree byte-identical. In the GUI, `phx.gen.live` ran in 452 ms and applied 10 files in 21 ms; `phx.gen.auth` ran in 934 ms and applied 26 files in 55 ms, with the open `router.ex` adopted. The view opens in 35–53 ms to its first frame.
  - **Checks:** fmt, workspace clippy and tests, check-hot, `perf check-budgets` (30 budgets, valid), `cargo deny`, check-macos, the gated tests, ide-ui clippy and tests in Docker, and `cargo xwin clippy` for ide-mix and ide-ui all pass.
  - **Fixed on the way:** a flaky scratch-lock unit test. `flock` is shared with a child between fork and exec, so `prepare` now retries a held lock for 250 ms (ADR 0510).
  - Screenshots: `docs/demo/img/c17-*.png`. Nothing on the open path; no budgets added; no protected files touched.
  - **Pending:** the founder's macOS and Windows runs (steps in the demo READMEs).
- **Alpha tickets added:** C-19 (safe refactoring: rename module, function and variable with file move; pipe ↔ call; extract function; preview and one undo), C-20 (evaluate selection inline in the running app; bounded call tracing), F-03a (journeys, soak, crash recovery, redaction) and F-05a (diagnostics export, issue template, known limitations). F-01 and F-02 still wait on founder decisions.
- **C-17 merged** (ADRs 0510–0517, `docs/perf/c-17-generator-preview.md`). `phx.gen.*`, `ecto.gen.migration` and Igniter tasks run in a per-project scratch mirror; the changes are shown as a diff. Apply writes the previewed bytes (identical migration timestamps), and routes are added to `router.ex` within the diff. One undo covers all files. Untrusted projects run nothing. `phx.gen.live` takes 0.43 s to run and 20 ms to apply; `phx.gen.auth` 0.89 s and 55 ms.
- **DBG-03** debug protocol and host session (ADRs 0530–0536, `crates/ide-debug`,
  `docs/perf/dbg-03-session.md`, `docs/debug-protocol.md` host side):
  - **`ide-debug`** (new hot crate):
    - typed DEBUG wire;
    - bounded decoding into one text arena per message, fuzzed with proptest;
    - a `DebugSession` per run: a worker owns the model, a waiter decodes answers, and
      the UI reads immutable snapshots through `ArcSwap` with a redraw `notify`;
    - a non-stop paused set (up to 4,096 processes);
    - a breakpoint store keyed by file and line, with the module taken from the workspace
      index and checked against the VM's source link (E-04).
  - **Stops are never dropped or delayed:** events 0x0401–0x04FF use their own lossless
    lane on the host, which bypasses DropNewest and the UI's poll. The helper writes queued
    debug events before any answer of 64 KiB or more.
  - **Links:** each bound connection is a new link. Old handles are stale. Re-arming
    pipelines INFO and every SET, and reports `Same` or `Changed` per breakpoint.
  - **Engine fix:** instrumented code keeps its compile-info source, so the source link
    survives instrumentation.
  - **On `phoenix` (release, median of 3 runs, load 14–21):**
    - `debug.break` p95 1.06 ms (budget 10 ms);
    - `debug.step` p95 3.05 ms (budget 15 ms; CONTINUE proxy until DBG-04);
    - frame-tick wait p50 8.3 ms, p95 14.3 ms (not budgeted);
    - a stop during a 13k-row ~2 MiB PROCESSES answer was always in the model first;
    - after a helper reconnect, four breakpoints were re-armed with the same resolutions.
  - **Proposed:** the `perf/hot-crates.toml` line in ADR 0536 (the lead applies it).
  - **Pending:** the gated test on macOS and Windows.
- **DBG-03 merged** (ADRs 0530–0536, `docs/perf/dbg-03-session.md`).
  - **New hot crate `ide-debug`:** typed protocol, bounded decoding (proptest fuzzing), a non-stop session model swapped by pointer, a breakpoint store keyed by file and line, and generation-checked handles.
  - **Delivery:** the channel gives debug events a lossless priority lane. The helper writes queued debug events ahead of any answer of 64 KiB or more.
  - **Fixed:** instrumented code lost its source path.
  - **Measured on phoenix, release build:** `debug.break` p95 1.06 ms (budget 10); `debug.step` (a stand-in until DBG-04) p95 3.05 ms (budget 15).
  - **Reconnect:** breakpoints are re-armed with the same resolutions in 46–137 ms.
  - **Lead applied** ADR 0536: `ide-debug` in hot-crates.toml.
  - **Flaky test:** the gated budget test failed once under a parallel GUI build and passed 4/4 alone. The race is handed to DBG-04.
- **C-18 done on Linux** (ADRs 0500–0505, `docs/perf/c-18-macro-viewer.md`, screenshots `docs/demo/img/c18-*.png`). A live macro expansion panel (Ctrl+Shift+X / ⇧⌘X).
  - **Call site:** the expansion of the call under the cursor with the module's real `__ENV__`, from a compile tracer over the unsaved text. Levels step by `expand_once`; the default shows the macro's own layers.
  - **Authoring:** inside a `defmacro` or a `__using__` helper, the macro is recompiled from the unsaved buffer against a real call site from the project, or a typed call, 200 ms after typing pauses. Hovering an `unquote` lights up its output and the other way round. Hygiene colours mark macro and caller variables and `var!`; aliases resolve on hover. Errors show as a card and an underline at their location.
  - **Isolation:** a warm scratch VM (`mix run --no-start`, the helper's new scratch methods 0x0501/0x0502, capability bit 7) with a deadline kill switch and automatic reboot, trusted folders only.
  - **Measured:** pause to panel p95 110 ms under Xvfb (service ~15 ms), first expansion ~0.9–1.6 s including the VM boot. `edit.input` is untouched: one `Instant` per edit, and only while the panel is open.
  - **Proposed:** the `macro.expand` budget (p95 ≤ 150 ms on `library`; exact TOML in ADR 0505).
- **C-18 merged** (ADRs 0500–0505, `docs/perf/c-18-macro-viewer.md`). Live macro viewer (Ctrl/⇧⌘+Shift+X). Call-site expansion with the caller's real env, step in and out. Authoring mode re-expands a `defmacro` from the unsaved buffer 200 ms after typing pauses. `unquote` ↔ output hover; hygiene coloured; error cards. Runs in a warm scratch VM with a 5 s kill switch; trusted folders only. Pause to panel p95 110 ms (library) and 111 ms (phoenix). The lead applied ADR 0505: `macro.expand` p95 ≤ 150 ms on `library`. Helper scratch methods moved to 0x0501/0x0502, capability bit 7 (after DBG-02 took 0x03xx/0x04xx and bit 6).
- **DBG-04 done on Linux** (ADRs 0560–0566, `docs/perf/dbg-04-stepping.md`). The debugger steps: over, into, out, run to cursor, and across processes.
  - **Engine:** steps are temporary lines scoped to the stepping process, with a depth check. Only that process resumes; Phoenix keeps serving.
    - Depth is the `<breakpoint>` frame's number. Recursion is skipped by depth, and a raise unwinds into an instrumented caller's handler.
    - Temporary lines are reference-counted and shared with breakpoints.
    - A module stays instrumented while a paused process is in it, then lingers 30 s, so you can clear a breakpoint and keep stepping.
  - **Step into:** targets come from the line's debug-info calls, funs held in variables (`fun_info`), funs passed as arguments, and `GenServer.call` servers. Project modules are instrumented on the way; dependencies only when opted in per package.
  - **Across processes:** a one-shot follow into the GenServer handling the call, the Agent running the fun, or the Task, with a "continued in process X" event (STEP_CONTINUED). Only a process that works for the stepper stops (`'$callers'`, or the caller's `From` on its stack).
  - **Protocol (additive):** STEP 0x030A, RUN_TO 0x030B, STEP_OPTIONS 0x030C; events STEP_CONTINUED 0x0406, STEP_ENDED 0x0407; `reason => step` stops; `kept` on clear.
  - **Host API for DBG-10:** `step_over`, `step_into`, `step_out`, `run_to`, and `set_step_packages` on `DebugSession`; a `stepping` set in the snapshot; `StopReason::Step`.
  - **Acceptance:** a table of 15 stop sequences in a gated test, all passing. It covers recursion, `case`/`cond`/`with` (including `else`), a comprehension, `try`/`rescue`, a dynamic call, run to cursor, pipelines, `GenServer.call`, an Agent fun, and a Task that exits while stepping. Two processes also step at the same time.
  - **Measured on phoenix (release, median of 3 runs, load 6–9):** `debug.step` (a real step over) p50 1.19 ms, p95 1.73 ms (budget 15 ms). Step into p95 0.98 ms, step out 1.20 ms. `debug.break` p95 0.53 ms.
  - **Fixed:** the flaky budget test. It now waits for the redraw request instead of racing it, and its locks are poison-safe. A second stale-stop race was found and fixed in the new step measurement.
  - **Changed:** DBG-02's gated test follows the new rule that a module stays instrumented while a paused process is in it. Its pending-restore case is now deterministic (a request blocked in Catalog's disk code).
  - **Pending:** the gated tests on macOS and Windows (founder steps in `docs/demo/`). DBG-10 adds `step` and `run_to_cursor` to the engine's feature list at merge.
- **DBG-04 merged** (ADRs 0560–0566, `docs/perf/dbg-04-stepping.md`).
  - **Stepping:** over, into, out and run to cursor. Steps use temporary lines scoped to the stepping process, plus a depth check.
  - **Step into** follows debug-info calls, funs in variables and arguments, and `GenServer.call` targets.
  - **Across processes:** a step continues once into the GenServer, Agent or Task doing the work (STEP_CONTINUED). Every other process keeps running.
  - **Module retention:** a module now stays instrumented while it is in use and lingers for 30 s after. The DBG-02 test was updated to match; reviewed and accepted by the lead.
  - **`debug.step`:** a real step over, p95 1.73 ms (budget 15).
  - **Fixed:** the DBG-03 test race.
  - **Tests:** the gated 15-sequence stop table passes.
- **C-19 done on Linux** (ADRs 0540–0548, `docs/perf/c-19-refactor.md`, screenshots `docs/demo/img/c19-*.png`). Safe refactoring with a multi-file preview, applied as one undo.
  - **Engine:** our own, in the new non-hot crate `ide-refactor`, on tree-sitter-elixir with the compiler's lexical rules. Expert 0.2.6 has no rename and only single-file alias code actions (ADR 0540).
    - Aliases and imports that a `use` brings in are followed through quotes, transitively. This is how hexpm's controllers see `Organizations` through `use HexpmWeb, :controller` → `use Hexpm.Shared`.
    - What cannot be proven is listed as "may also be affected" and never edited. Breaking names are refused as conflicts.
  - **Refactorings:**
    - rename a module, with file moves, the test module and nested modules;
    - rename a function: clauses at every arity, specs, captures, `import only:`, `defdelegate` `as:`, `use`-injected imports;
    - rename a variable in its scope;
    - pipe ↔ nested call, extract function, inline variable, extract module attribute, introduce alias, laid out as `mix format` would.
  - **Preview and apply:** the preview is what Apply writes, through C-17's change set; a move is one row. One undo restores every file and moves files back.
    - Unsaved buffers are planned on. Apply saves them with the change, and Undo gives them their unsaved text back.
    - Moved tabs follow their file. C-17's preview rows and diff building are now shared (`change_preview.rs`), and Generate is unchanged.
  - **Entry points:** Shift+F6 and F2 (editor) rename; Ctrl/⌘+. opens "Refactor This", which lists what applies first and gives reasons for the rest; the editor's context menu has Rename…, Refactor This… and a Refactor ▸ submenu; 9 palette commands.
  - **Gated real-Mix tests:**
    - hexpm (phoenix-with-deps): module rename (62 files, 2 moved, 347 edits) and function rename (23 files, 123 edits), then `compile --force --warnings-as-errors` with no warnings and `mix test` 5,773 passed before and after (Postgres in `c19-pg`). Undo leaves the tree byte-identical.
    - `umbrella`: renames across apps, same test results.
    - `library`: pipe ↔ call round-trips, and extract function stays `mix format`-clean, compiles WAE and passes `mix test`.
  - **Property tests:** rename and back is the identity for functions and modules (with moves), and pipeline → calls → pipeline.
  - **Measured** (request to preview on hexpm, release, median, load ~8): module rename 99.5 ms, function 79.7 ms, variable 5.0 ms, pipe 3.9 ms. Nothing is on the keystroke or open path.
  - **Proposed:** the `refactor.preview` budget, p95 ≤ 250 ms on phoenix-with-deps (exact `perf/budgets.toml` and `fixtures/manifest.toml` text in ADR 0548).
  - **Checks:** fmt; workspace clippy and tests; ide-ui clippy and tests in Docker (110 passed); Windows clippy (xwin) for `ide-refactor` and `ide-ui`; check-hot; check-budgets; deny; check-macos.
  - **Pending:** the founder's macOS and Windows check (README "Refactoring" sections).
- **C-19 merged** (ADRs 0540–0548, `docs/perf/c-19-refactor.md`).
  - **Engine:** new crate `ide-refactor`, our own on tree-sitter with compiler-like lexical resolution; Expert 0.2.6 has no rename. It follows `use`-injected aliases and imports.
  - **Renames:** module (with file moves), function (all arities, specs, captures, `defdelegate`, HEEx components) and variable.
  - **Restructurings:** pipe ↔ call, extract function, inline variable, extract attribute, introduce alias.
  - **Safety:** what can't be proven goes under "May Also Be Affected" and is never edited.
  - **Preview and undo:** preview is shared with C-17 (`change_preview.rs`); one undo covers moves and unsaved buffers.
  - **Keys:** Shift+F6, F2 and Ctrl/Cmd+. ("Refactor This…").
  - **Speed on hexpm:** module rename (62 files, 347 edits) 99.5 ms to preview; function rename 79.7 ms.
  - **Verified on hexpm:** compiles with `--warnings-as-errors` and `mix test` passes 5,773 tests after rename.
  - **Budget:** the lead applied ADR 0548, `refactor.preview` p95 ≤ 250 ms on `phoenix-with-deps`.
- **C-18b queued** (founder feedback: macro preview lags typing). Key → panel was ~310 ms, of which the 200 ms pause is most. Plan: no fixed pause (latest wins), optimistic same-frame echo for literal edits in the `quote` body, a diff-based apply in the output editor, and a cheaper VM step.
- **C-21 done by the lead** (founder feedback; ADR 0590).
  - **Tab inserts the selected completion.** Enter still does by default. `editor.completion_accept both|tab|enter` chooses, set from three "Completion: Accept with …" palette commands.
  - **How:** Tab is caught in the capture phase and routed to the menu through gpui-kit's public `route_overlay_action`. No fork.
  - **Indentation:** multi-line completions take their line's indent, so `end` lines up under the line with the `do`.
  - **Checks:** GUI suite 113 pass (3 new); clippy on Linux, Windows and macOS clean.
  - **Pending:** a Mac and Windows check by the founder.
- **`demo-local` republished from da9f977** (cross-built with `cargo xtask demo windows`):
  - **Zip:** 20,923,833 bytes, sha256 69298c75c79468d4e7d8f20af35933a6a1fb25fd2e3bc044a336c37beba786b0.
  - **Checks:** the same 36 DLL imports, shaders and manifest as the `demo-latest` exe. The exe is 1.66× its size.
  - **Adds since 8305518:** C-03, C-06, C-07, C-08/C-13, C-10, C-14, C-15, C-16, C-17, C-18, C-19, C-21, U-01/B-07, and the P-07/P-08 speed-ups.
  - **Debugger:** the engine is in, but there is no debugger UI yet (DBG-10 is running).
  - **Status:** still untested on Windows.
- **DBG-10 done on Linux** (ADRs 0550–0558, `docs/perf/dbg-10-ui.md`, screenshots `docs/demo/img/dbg10-*.png` in both themes). The debugger UI, built for non-stop, on DBG-02/03/04.
  - **Capabilities:** the engine reports its features in INFO (`features`). The UI enables, greys out or hides each control from that set, never from hard-coded flags, and draws empty states where later tickets' data goes: Pause, Watches, Evaluate and breakpoint conditions (DBG-05); Mailbox and Callers (DBG-07); History.
  - **Gutter:** click (or F9) toggles a breakpoint. Glyphs for verified, moved (and the line it moved to), unverified (reason in the tooltip) and pending, the execution line, and other paused processes. A right-click editor has condition, log message and hit count, disabled until DBG-05 with a note saying so.
  - **Debug start:** a Debug button next to Run, in run configurations and for the Phoenix server, with `+D` on OTP 29+. OTP 27/28 is explained, with Open Toolchain…; a toolchain that cannot run is explained too. Untrusted folders run nothing. Breakpoints set while Mix boots are sent again when the app is up (they used to fail with "no such module").
  - **Debug view** (a bottom-dock tab):
    - **Paused Processes:** non-stop, labelled by registered name or initial call, with the time paused and a step icon for step stops.
    - **Call Stack:** function first, project frames emphasised, dependency and OTP runs folded, generated frames badged.
    - **Variables:** a lazy tree in Elixir syntax (a 10k list does not stall), kept open across stops.
    - **Toolbar:** Continue, Pause, steps, Run to Cursor, Stop, Detach.
  - **Editor:** a translucent execution band and arrow (the cursor line is now translucent so the band shows), inline values at line ends, and frame sources opened on click (dependency and OTP read-only). Toggle Breakpoint and Run to Cursor are in the editor's context menu, after C-19's items.
  - **Stepping (DBG-04 wired):**
    - Over, into, out and run to cursor, enabled from the `step` and `run_to_cursor` features.
    - A stepping process stays selected ("Running Step Over…"). A Step Into that continues in a GenServer selects that process, with a notice and a "from step" badge.
  - **Keys** (ADR 0555): VS Code's on Windows and Linux (F5, F10, F11, Shift+F11, Ctrl+F10, F9); Xcode's on macOS, with Stop on ⇧⌘. because C-19 has ⌘.. IntelliJ's set is in the READMEs as `keymap.txt` lines, parsed by a test.
  - **Notices:** "process paused" in the status bar and the panel when the paused process is not the selected one. Raise and crash have their slots (DBG-07).
  - **Measured (release, llvmpipe under Xvfb):**
    - **Frame timeline:** a storm of 200 concurrent paused requests, then 8 request loops for 10 s (~2,700 stops), load 16–21. Frame gaps p95 16.0 ms, max 16.7 ms, 0 over 33 ms. The UI took p50 76 µs per snapshot.
    - **perf-e2e** (proposed scenarios): `debug.break_shown` (VM hit → frame presented) p50 47.4 / p95 68.7 ms; `debug.step_shown` p50 64.4 / p95 95.4 ms (load 20–29).
    - **`edit.input`:** 6 rounds paired against main. Work p95 median 5.85 vs 6.05 ms, with 0 lost frames.
  - **Proposed:** the `debug-break-phoenix` and `debug-step-phoenix` perf-e2e scenarios (exact `perf/e2e.toml` text in ADR 0557). No new budget.
  - **Checks:** fmt; workspace clippy and tests; ide-ui clippy and tests in Docker (132 passed); Windows clippy (xwin) for ide-ui and ide-debug; check-hot; check-budgets; deny; check-macos; the gated `session_elixir`, `stepping_elixir` and `debug_elixir` tests.
  - **Pending:** the founder's macOS and Windows check (README "Debugger" sections). Breakpoints do not follow edits yet, and frames generated by `use` are not labelled.
- **DBG-10 merged** (squashed, ADRs 0550–0558).
  - **What it is:** the debugger UI. A gutter, a Debug view with paused processes, the stack and variables, inline values, and stepping wired to DBG-04.
  - **Speed:** breakpoint hit → shown p95 68.7 ms; step → shown p95 95.4 ms.
  - **Budgets:** the lead applied ADR 0557's `debug-break-phoenix` and `debug-step-phoenix` perf-e2e scenarios. No new budget.
  - **Why squashed:** the branch history had a stray `erl_crash.dump`, so the merge was squashed to keep it out of main.
  - **Open:**
    - An inline value is lost after a click (gpui-base inlay refresh).
    - No UI for step packages.
    - Breakpoints don't follow edits.
- **C-18b done on Linux** (ADRs 0580–0584, `docs/perf/c-18b-macro-realtime.md`). The macro panel now follows typing: key → confirmed panel p95 ~21 ms on library and phoenix (`use ShopWeb, :controller`), down from ~309 ms.
  - **No pause:** latest wins, with one request in flight and one queued, coalesced at the end of the turn; a request overdue by 1 s is superseded (ADR 0580).
  - **Diff apply:** the output takes one difference with an incremental re-highlight (up to 16 KiB), and the worker skips its whole parse then. The scroll is kept (ADR 0581).
  - **Cheaper VM step:** the edited module stays loaded. Its quotes run as templates, so a quote-body edit compiles nothing. Lighter compile flags otherwise, and the host wakes on the reply (ADR 0582). Library edit 14.6 → 2.4 ms; macro-time edit 12.5 → 6.2 ms.
  - **Fixed:** nested `quote`s in a quote body had their unquotes tagged (found by the new template oracle test).
  - **Bursts:** 20 keys at 8 and 15 keys/s: every key answered, none queued, final panel 10–24 ms after the last key.
  - **No echo:** the confirmed path already meets the 50 ms target, so the optimistic echo was not built (ADR 0584). The panel looks the same.
  - **Unchanged:** `edit.input` (paired runs: p95 work 3.78 vs 3.81 ms, painted 15.33 vs 15.29 ms).
  - **Proposed:** `macro.expand` becomes key → confirmed panel, p95 ≤ 50 ms on `library` (exact TOML in ADR 0583). The driver's window is now uncapped as for `edit.input`.
- **C-18b merged** (ADRs 0580–0584). The macro preview now follows typing.
  - **Speed:** the 200 ms pause is gone (latest wins), the panel applies a difference, and the VM step is cheaper (quotes run as templates, no compile for a quote-body edit). Confirmed key → panel p95 on library 308.6 → 20.5 ms; on phoenix 20.3 ms; at load ~25 it is 42–44 ms.
  - **Echo:** not built, per the founder's ≤ 50 ms rule (ADR 0584).
  - **Budget:** the lead applied ADR 0583, `macro.expand` p95 ≤ 50 ms on library, replacing ADR 0505's 150 ms pause-to-panel budget.
- **DBG-05 done on Linux** (ADRs 0570–0578, `docs/perf/dbg-05-values.md`, screenshots `docs/demo/img/dbg05-*.png` in both themes). Variables, evaluate in frame, watches, conditional, hit-count and log breakpoints, on DBG-03's session and in DBG-10's window.
  - **Evaluation** (ADRs 0570, 0571):
    - Each expression runs in a new short-lived process with the frame's binding and a 5 s timeout, never in the paused process.
    - The stop's frame reader stays alive as the frame's holder, so the paused process's reductions do not change. The gated test checks this around every evaluation and page.
    - The environment is the module's own at that line: `__MODULE__` and the source's `alias`, `import`, `require` and `use`.
    - The engine (`iridis_dbg_eval:eval/3`) uses only OTP and Elixir's public `Code`, `Macro` and `Exception`, so C-20 can reuse it.
  - **Values:**
    - Results and variables page through `TermView<TermPart>` (ADR 0577).
    - Masked fields stay masked in results, pages, watches and log lines. Secret values in the binding are also redacted from previews and error messages, so `raise inspect(account)` shows `*****` (ADR 0572).
  - **Names** (ADR 0575):
    - Rebound variables carry their earlier values.
    - A macro's own (hygienic) variables are found through `elixir_erl` and labelled "from Macro".
    - Functions a macro defined are labelled `generated`, with the macro and its call line.
    - A regression the ide-runtime gated test caught is fixed: a capture's `&1` keeps its name.
  - **Conditions, hit counts, log points** (ADR 0574):
    - Conditions are compiled once per breakpoint and decided per hit, against a cached context.
    - Hit counts: from hit, only hit, or every N, counted after the condition.
    - Log points render `#{}`, never stop, and are capped at 1,000 a second.
    - A condition that fails stops the process and shows the error at the breakpoint; it is never swallowed.
  - **Trust** (G9; ADR 0573): evaluation, watches, conditions and log points run only in a trusted folder.
    - The host turns them on in the engine with a valid grant, and off before anything else when trust is revoked.
    - A running session now follows the folder's trust (`set_trust`).
  - **Host API** (ADR 0576): `evaluate`, `add_watch`/`remove_watch`, `set_breakpoint_with`/`set_breakpoint_options`, `fetch_value`, `set_trust`. Answers live with each stop.
  - **Engine features:** `evaluate`, `watches`, `conditions`, `log_points`, `hit_counts` and `value_pages`.
  - **Window** (ADR 0578), filling DBG-10's empty states:
    - The evaluate line evaluates in the selected frame on Enter, and the new **Console** tab keeps a transcript of results, errors and log messages.
    - The **Watches** tab adds and removes watches and shows their values at each stop.
    - The breakpoint editor's Condition, Log Message and Hit Count are real fields, disabled with a reason when the engine or trust does not allow them.
    - The gutter has conditional, log point and failed-options marks, and the Breakpoints tab shows options, errors and counts.
  - **Measured** (release; medians of 6 runs, load 5–21):
    - Per hit: false condition 37 µs, hit count only 3.6 µs, log point 77 µs.
    - Evaluation round trip about 0.5–1 ms, and 5–15 ms for the first evaluation in a module, which builds its environment.
    - `debug.break` p95 0.52–0.57 ms at load 7 (DBG-04: 0.53 ms at load 6–9), so no regression.
  - **Checks:** see the DBG-05 report.
  - **Not done:**
    - Results and watches are one-line previews with a tooltip; paging into them in the UI (`Children::Remote`) is a follow-up, though the API and engine serve it.
    - The last line of `Vars.large/1` (116, the function's return tuple) is not breakable in OTP 29, so the large-value test stops at 115 and pages the map through an evaluation result.
    - The founder's macOS and Windows checks (README "Debugger" steps 5–11).
- **DBG-05 merged** (ADRs 0570–0578): variables, evaluation, watches, and conditional, hit-count and log breakpoints, wired into DBG-10's Debug view.
  - **Evaluation:**
    - runs in a separate process with the frame's bindings and the module's aliases and imports, with a 5 s timeout;
    - leaves the paused process untouched (its reductions are checked to stay unchanged);
    - is trust-gated, and follows trust changes during a session;
    - masks secrets in results, pages, watches and logs.
  - **UI:** a new Console tab and Watches tab; Condition, Log Message and Hit Count fields; gutter marks for each.
  - **Cost per hit:** a false condition 37 µs, a hit count 3.6 µs, a log point 77 µs. No `debug.break` regression (p95 0.52–0.57 ms).
  - **Open:** opening a result or watch as a tree in the UI (the engine already serves it).
- **DBG-08 done on Linux** (ADRs 0610–0613). "Debug" on a test: it stops in the test body and in the code it calls.
  - **Test modules** (ADR 0610): an Elixir compiler tracer installed by the formatter's boot hook turns `debug_info` on for the run's `.exs` files and hands each module's bytecode to the engine (`on_module`), which instruments from it as from a `.beam` (`helper/src/iridis_dbg_capture.erl`). The parse-transform route was rejected: `@compile {:parse_transform, …}` is deprecated with a warning in Elixir 1.20, and `ERL_COMPILER_OPTIONS` would instrument every module the VM compiles, deps included, and write them to `_build/test`.
  - **Breakpoints before the first test** (ADR 0611): new methods BREAKPOINT_SET_PENDING 0x0340, BREAKPOINT_CLEAR_PENDING 0x0341, TEST_READY 0x0342 (feature `test_modules`; no new events). Breakpoints wait by name (no atoms) and arm when the module is defined; the formatter's `init` waits for TEST_READY and the run's files, then arms project code and re-checks. `DebugSession::bind_test_run`; DBG-05's conditions, log messages and hit counts go through the pending path too.
  - **Run** (ADR 0612): `ide_exunit::DebugRun` in `RunOptions.debug` adds `+D`, the runtime helper (both restore variables keep the user's `ERL_AFLAGS`), `IRIDIS_EXUNIT_DEBUG` and `--trace` (ExUnit timeouts off, tests one at a time). Results reach the Tests view as for Run. Stop detaches, then cancels.
  - **UI** (ADR 0613): gutter test markers get a right-click Run/Debug menu and Alt+click (⌥-click) debugs; Tests view rows get a hover bug button and "Debug …" in the context menu; the Debug view says "Starting the Test with the Debugger" and "The Test Run Ended" with Debug Again; trust, OTP 29 and "one debug session at a time" are explained.
  - **Measured** (gated `ide-debug/tests/test_run_elixir.rs`, phoenix, release, 3 rounds, load 6–10 on 16 threads): plain `mix test file:4` p50 517–578 ms; debug run with two stops resumed at once p50 545–659 ms; start → first stop p50 501–610 ms; cancel while paused → `Finished(Cancelled)` in 44–55 ms with or without detaching, VM gone.
  - **Checks:** fmt, workspace clippy and tests, check-hot, `perf check-budgets`, `cargo deny`, xtask tests, check-macos, `helper --check` (OTP 27), gated `ide-debug` (incl. the 3 new acceptance tests) and `ide-exunit`, ide-ui clippy and tests in Docker, `cargo xwin clippy` for ide-ui, ide-debug and ide-exunit. `ide-exunit` `phase_d::stale_run_after_editing_one_module` is flaky on main too (2 of 4 runs fail there; Mix's `--stale` sees no change when the edit lands within the first run's second).
  - **Not done:** `assert_receive` timeouts still apply while paused; Debug is not offered for the whole suite or an umbrella app (directories); the founder's macOS and Windows checks (README "Debug one test").
- **DBG-08 merged** (ADRs 0610–0613): debug one test.
  - **Where:** in the gutter (right-click → Debug, or Alt/⌥-click) and from the Tests view's bug button or context menu.
  - **How it works:**
    - Test modules compiled in memory get breakable lines through an Elixir compiler tracer that captures bytecode. The parse transform was rejected: it is deprecated in 1.20.
    - Pending breakpoints are armed before the first test.
    - `--trace` turns ExUnit timeouts off while debugging.
  - **Speed:** about 30–80 ms on top of a ~0.5 s `mix test file:line`. Cancel while paused ends the run in 44–55 ms with no VM left.
  - **Open:**
    - While a debug test run is paused, a timeout written in the test (`assert_receive msg, 500`), `refute_receive` and the app's own timeouts (`GenServer.call`, `Task.await`) still run. The default `assert_receive` wait is 5 minutes in debug runs.
    - There is no Debug for the whole suite or an umbrella.
  - **Lead note:** gated ide-exunit `phase_d::stale_run_after_editing_one_module` is flaky on main as well (2 of 4 runs fail; it passes alone). The likely cause is `--stale` mtime resolution when the edit lands in the same second. Q-02 below.
- **DBG-07 done on Linux** (ADRs 0600–0609). The BEAM-only debugger features (mailboxes, waiting callers, message-scoped breakpoints, break on raise, crash events, call history) on DBG-04's non-stop engine and in DBG-10/DBG-05's window.
  - **Engine** (ADR 0600): methods `0x0320`–`0x0326`, events `0x0420`–`0x0422`, and the features `mailbox`, `callers`, `hold_callers`, `message_scope`, `break_on_raise`, `crash_events` and `call_history`.
    - New modules: `iridis_dbg_beam` (glue and pure functions), `iridis_dbg_watch` (callers, holds, the handled message), `iridis_dbg_trace` (the recorder), `iridis_dbg_crash` (the logger handler) and `iridis_dbg_channel_beam`.
    - No atoms from host strings.
  - **Message scope** (ADR 0601): an Elixir pattern subset, parsed by the host and matched by text.
    - The watcher traces the target's callbacks and sends only the message, never the state.
    - It is built on DBG-05's options. A hit outside the scope is not counted (a hit count of `Exactly 1` stops only the first matching message).
  - **Break on raise** (ADR 0602): instrumented modules get breakable raise points, on only while the option is on. The stop has the site's variables and can only continue.
  - **Trace sessions** (ADR 0603): one OTP 27+ session per feature, isolated from the user's `:dbg`. The gated test runs a user `:dbg` throughout and it sees all its events.
    - The recorder is a trace engine with a small API (`start/3`, `history_start/3`, …) that C-20 can reuse.
    - New modules are armed on a 1 s tick over `erlang:loaded/0` (0.4 ms), so a raise in a module loaded less than a second earlier can be missed.
  - **Previews** (ADR 0604): pure and bounded, with no `Inspect` and maps cut without a walk. They are masked with DBG-05's secret predicate.
    - Erlang errors read as Elixir exceptions (`KeyError: key … not found`).
  - **History** (ADR 0605): opt-in per process, a 1,000-event ring of previews, and a low-priority recorder with an overload stop.
    - Overhead per `GenServer.call` at p50: +3.9 to +9.1 µs (load 3–25). The first version was +10–20 µs.
  - **Crash events** (ADR 0606): a logger handler for project processes, merged with the history. 149–158 ms from crash to event.
  - **Callers** (ADR 0607): exact arrival times from a `receive` trace, a 0.6–1.4 ms answer, and Hold. Held callers survived a 5.5 s pause against a 5 s timeout.
  - **Window** (ADR 0608), filling DBG-10's empty states:
    - Mailbox, Callers (live countdown, Hold/Release) and History (record, crash report) tabs.
    - A Break on Raise toolbar toggle, and raise and crash notices that open the report and the source.
    - **Stop In** in the breakpoint editor: Any Process, This Process, Named, or Handling a message.
    - Everything is gated on the engine's features.
  - **Budgets:** `debug.history_overhead` (p50 ≤ 15 µs) and `debug.raise_stop` (p95 ≤ 50 ms) are proposed in ADR 0609 for the lead. No protected file was changed.
  - **Open:** see the DBG-07 report.
    - The raise-notice re-arm gap.
    - Secret strings are masked by key only, not redacted as text in mailbox messages.
    - No screenshot of the crash report or the History tab yet (the fixture has no crashing process); Callers, Mailbox and a raise stop are in `docs/demo/img/dbg07-*.png`.
- **DBG-07 merged** (ADRs 0600–0609): debugger features only the BEAM can offer.
  - **What it adds:**
    - a mailbox, with `$gen_call`/`$gen_cast` decoded;
    - callers about to time out, with a countdown and Hold/Release;
    - scoped breakpoints: a process, a name, or a GenServer handling a message;
    - break on raise;
    - crash events with their history;
    - bounded call history (ring of 1,000), on its own trace session, which a user's `:dbg` still sees alongside.
  - **Cost:** history adds +3.9–9.1 µs per `GenServer.call`. A stop at a raise takes 7–33 ms.
  - **Reuse:** the trace engine `iridis_dbg_trace` is separable for C-20.
  - **Deferred:** ADR 0609's budgets go to P-09, because no driver emits them yet.
  - **Leftovers:** DBG-13.
- **Q-02 done** (ADR 0630). The flaky gated `phase_d::stale_run_after_editing_one_module` was a product bug.
  - **Cause:** Mix's `--stale` compares whole-second mtimes with a strict `>` against its manifest. A file saved in the same second as the previous stale run's manifest looks unchanged, and the run that selects nothing rewrites the manifest, so the edit is lost for good. Reproduced with plain `mix test --stale` in a copy of `fixtures/library`.
  - **Fix (`ide-exunit::stale`):** a follow-up stale run waits until 1.1 s after the previous one finished (`MTIME_SETTLE`). Saves made during a run or within that window are re-stamped (mtime = now) on the job's thread just before `mix test` (`RunOptions.restamp`). The UI's scheduler does the same.
  - **Test:** the gated test gained a third step (an edit to the test file right after a run).
  - **Acceptance:** 20 consecutive runs of the full gated ide-exunit suite passed (51–162 s each, load 6–37).
- **F-05a done on Linux** (ADRs 0631–0635; `docs/alpha/`; screenshots `docs/demo/img/f05a-*.png` in both themes).
  - **Export Diagnostics** (ADRs 0631, 0632): Help → Export Diagnostics… opens a page that lists every file of the archive and previews its exact, redacted text, then saves `iridis-diagnostics-YYYYMMDD-HHMM.zip`. Nothing is uploaded.
    - The new crate `ide-diag` holds redaction, system facts (OS, kernel, CPUs, memory, session, display server) and the zip (the `zip` crate already in the tree). All of it runs off the UI thread.
    - The archive holds about.txt (version, commit, startup marks, window, GPU), system.txt, toolchain.txt (the doctor's report), trace.json, the logs and settings.txt / keymap.txt.
    - Redaction: secrets, e-mail addresses, project and home paths, user and host names. 4 MiB of logs take 35–45 ms.
    - The commit is embedded by `crates/ide-ui/build.rs` in release builds.
  - **Help** (ADR 0633): a macOS Help menu; on Windows and Linux, a "?" toolbar dropdown; palette commands for both new actions.
  - **First-run sheet** (ADR 0634): what's new and the keys worth knowing, read from the live keymap per OS. It shows once per edition, after the first screen, and never in automated runs. Help → What's New and Shortcuts reopens it.
    - **Measured** (release, llvmpipe under Xvfb, 50 interleaved pairs, fresh data folder each, load 8–13): `ttw.s1` p50 94.8 → 93.8 ms, `launch.cold` p50 90.0 → 89.1 ms. The p95s swing ±7 ms both ways between batches.
  - **Docs** (ADR 0635): `cargo xtask known-limitations [--check]` generates `docs/alpha/known-limitations.md` from the tickets and this log; release notes for Elixir developers; `docs/alpha/issue-template.md`. The exact `.github/ISSUE_TEMPLATE/alpha-bug.yml` and `config.yml` text is proposed in ADR 0635.
  - **Pending:** the founder's macOS and Windows check (README "Help, Export Diagnostics and the first-run sheet" sections). The lead's copy of the issue form into `.github/`.
- **Q-02 and F-05a merged** (ADRs 0630–0635).
  - **Q-02:** fixed in the product, not only the test. Mix `--stale` compares whole-second mtimes, so a save in the same second as the previous stale run was lost. The fix waits 1.1 s between stale runs and restamps files saved inside that window. The full gated ide-exunit suite passed 20 runs in a row.
  - **F-05a:**
    - **Export Diagnostics:** a redacted zip from the new crate `ide-diag`, shown file by file before saving and never uploaded.
    - **Help:** a Help menu on macOS and a "?" toolbar menu elsewhere.
    - **First run:** a what's-new and shortcuts sheet, drawn from the live keymap. No change to `ttw.s1`.
    - **Docs:** `cargo xtask known-limitations` writes `docs/alpha/known-limitations.md`. The alpha release notes are in `docs/alpha/release-notes.md`.
    - **Issue form:** the lead copied it into `.github/ISSUE_TEMPLATE/`.
- **Windows window fit (founder report, ADR 0660).** On the founder's Windows machine the first window opened taller than the screen, cut off at the top and the bottom.
  - **Cause:** GPUI sizes the client area on Windows and adds the title bar and borders around it. The 1360 × 860 request, capped at the work area, still overflowed by the frame.
  - **Fix:** `window_fit` keeps 1360 × 860 when it fits. Otherwise it uses the work area minus a margin and, on Windows, the frame. Perf geometry (1440 × 900 Xvfb) is unchanged.
  - **Checks:** GUI suite 151 pass, Windows and macOS clippy clean.
  - **Pending:** the founder's recheck on Windows.
- **Tickets V-01, N-01 and L-01 to L-04 written.**
  - **Alpha, for a Neovim user new to Elixir** (founder, 2026-12-22):
    - V-01: our own Vim mode. Zed's is GPL.
    - N-01: a guided learning project, plain-language errors and a "Neovim user? Start here" page.
  - **Later, post-alpha:**
    - L-01/L-02: Erlang editing, then rebar3.
    - L-03: Gleam editing, build and test.
    - L-04: a Gleam debugging spike.
- **F-03a done on Linux** (ADRs 0620–0628; `docs/testing/journeys-and-soak.md`). End-to-end journeys, crash recovery, redaction canaries and the soak, driving the real debug build through gpui-kit's stdin driver.
  - **Commands:** `cargo xtask journeys`, `cargo xtask crash`, `cargo xtask soak --hours N` (or `--minutes N`).
    - Linux runs everything; Xvfb is started when there is no display.
    - macOS is expected to run all three natively, but was not run here.
    - Windows builds the journeys but skips the reaping checks; crash and soak need Unix signals and `ps`.
    - Each command writes `report.md` and `report.json` with the load average. A failure adds a screenshot.
  - **Journeys:**
    - failure-cockpit;
    - new-project: New Project, add jason from the local Hex, test, Run in IEx, edit, Recompile, Stop, then `git init` and commit in the terminal;
    - big-project on phoenix-with-deps: search, Rename Module with a file move, Apply, Undo, Format;
    - runtime-view;
    - redaction.
    - No hex.pm traffic: recorded answers, a local Hex repository and `HEX_OFFLINE=1`.
  - **Crash cases** kill only pids the test started:
    - mid-edit;
    - kill Expert;
    - kill the app VM that hosts the helper;
    - mid-generate, during `phx.gen.live` in the scratch mirror;
    - mid-fetch, during a tarball the local Hex server stalls.
    - Each checks that every owned process is reaped, that the project is byte-identical or consistent, and that unsaved text and state come back at the next start.
  - **Product bugs fixed:**
    - Keyboard focus was lost after New Project's Create, when one view replaced another, after a palette command, and seconds after Run in IEx (the terminal took it). ADR 0623.
    - TEST RESULTS opened empty when nothing was selected. It now shows the first failure (ADR 0622).
    - Every Run showed "reloaded": the boot compile counted as a reload (`ide-mix`, ADR 0627).
    - Recompile never typed at an idle IEx prompt: `prompt_state` misread the terminal's trimmed row (`ide-mix`, ADR 0627).
    - `git init` in an open folder was not noticed until a reopen (ADR 0628).
    - Stop or Detach pressed during a NODES refresh was dropped with "Busy; try again" (ADR 0626).
    - glibc kept ~16 MiB of free pages per Refresh Project, plus more after test runs. The live heap was flat, so this was retention, not a leak. A `malloc_trim(0)` now runs 15 s after each open and each test run, off the UI thread (ADR 0625).
    - Rows, cards, tabs and compact buttons got accessibility roles (ADR 0622).
  - **Results** (Linux, debug build, Xvfb, load 20–55 from parallel work):
    - journeys (load 51): failure-cockpit 34 s, new-project 31 s, big-project 14 s (87 s with a cold Expert cache), runtime-view 7 s, redaction pass;
    - crash (load 39): mid-edit 6 s (14 owned processes at the kill, all reaped), kill-expert 16 s, kill-runtime-vm 5 s, mid-generate 29 s, mid-fetch 10 s, redaction pass;
    - soak, 25 min (load 15): 47 cycles, 9 refreshes. Pass. RSS −170 MiB/h, anonymous RSS +79 MiB/h (+28 from 10 minutes in), live heap +6 MiB/h; handles, threads and processes flat. Before the trim: 523 MiB/h, a fail.
  - **Open:**
    - The fetch panel's "Undo the change" offer does not survive an IDE crash mid-fetch; `mix.exs` keeps the new dependency, unfetched, until Mix: Get Dependencies.
    - On a project whose formatter uses a plugin (Phoenix's HTML formatter) and has no `_build` yet, Format Document only explains why it did not format until Expert has built the project, which can be a while after "Expert: ready" on a large project. The `mix format` fallback never compiles the plugin.
  - **Checks still to do** (not product limitations):
    - the 2-hour soak, to confirm that anonymous RSS stays in its 217–285 MiB band (live heap ~100 MiB) past 25 minutes; the journeys, crash cases and soak on the founder's Mac;
    - the flaky `ide-runtime` test `mix_events::tests::listener_receives_frames_for_its_keys_only` (ENOTCONN at load ~50; passes 5/5 alone), for C-20 or Q.
    - The debug build under Xvfb's software renderer queues keys behind slow frames, so the journeys wait for typed text before saving.

## 2026-12-23 — Lead: F-03a merged

- Merged `ticket/f-03a-hardening`: `cargo xtask journeys`, `crash` and `soak`, plus the product fixes found doing them. Those fixes cover focus after New Project, view swaps, the palette and Run in IEx; TEST RESULTS showing the first failure; boot compile not counting as a reload; Recompile at an idle IEx prompt; `git init` in an open folder; Stop/Detach queued during a node refresh; and `malloc_trim` after folder opens and test runs (ADRs 0620–0628).
- Applied ADR 0625's soak budgets to `perf/budgets.toml` (now 36) and added them to `phoenix-with-deps` in `fixtures/manifest.toml`. `soak.anon_slope` waits for the 2-hour soak.
- Still open: the 2-hour soak, and journeys, crash and soak on macOS. Remaining product items are in `docs/alpha/known-limitations.md`.
- **C-20 done on Linux** (ADRs 0640–0648, `docs/perf/c-20-eval-trace.md`, screenshots `docs/demo/img/c20-*.png` in both themes). Evaluate an expression in the running app and trace a function's calls, on OTP 27+ without `+D`.
  - **Helper** (ADRs 0640, 0642–0644): methods 0x0360–0x0365 (EVAL, EVAL_VALUE, EVAL_RELEASE, TRACE_START, TRACE_STOP, TRACE_READ) and capability bit 8, in the new module `iridis_helper_live`.
    - It reuses DBG-05's `iridis_dbg_eval` (now with the unsaved buffer's directives) and DBG-07's `iridis_dbg_trace` (a new `calls` kind).
    - Values stay in keeper processes (≤ 32 per connection) and are paged lazily.
    - A trace is one OTP 27+ trace session with a meta pattern and no process flags. The first design, a `call` flag on every process, cost every request ~0.25 ms.
    - A trace stops by itself on calls, time, rate or backlog. Reads are long polls by revision.
  - **Host** (`ide-runtime::helper::live`): typed results and errors, `CallLog`, and a trust check on every evaluate and trace start (ADR 0641). An untrusted folder runs nothing.
  - **UI** (ADRs 0646–0648):
    - **Evaluate Selection** (Ctrl+Shift+Enter / ⇧⌘↩) shows an anchored, lazily expanding result card. Errors are shown in the card, with a squiggle on the expression.
    - **Targets:** the app, IEx, or the macro viewer's scratch VM (shared, and held while needed), picked automatically or with *Evaluate: Choose Target…*.
    - **Confirmation:** asked once per VM when its `MIX_ENV` is not `dev` or a custom run configuration started it.
    - **Trace Calls** is in the context menu, the palette and the breakpoint editor. It puts a gutter mark on the function, with a popover (last calls, Stop, Show Calls), and fills the **Calls** panel (time, process, arguments, result or exception, duration, caller link).
  - **Measured** (gated `live_elixir`, release, load 8–17):
    - `eval.inline` p95 0.50–0.77 ms on OTP 29.2 and 0.52–0.73 ms on OTP 27.3;
    - `trace.overhead` 0.96–1.15 on OTP 29.2 (1.06 with the final 16 alternating rounds) and 0.98–1.02 on OTP 27.3;
    - 50 traced requests gave 50 entries with args, returns and callers, then the trace stopped.
    - The proposed TOML (`eval.inline` p95 ≤ 20 ms, `trace.overhead` ≤ 1.15 x-floor) is in ADR 0645, for the lead to add to `perf/budgets.toml`.
  - **Shared services:** the macro service now announces its scratch VM's client (`ServiceEvent::Client`), and the runtime service exposes the attached run as a live target, with its kind and whether it needs confirming.
  - **Pending:** the founder's macOS and Windows check (README "Evaluate and trace in the running app" sections). The lead's copy of the budgets into `perf/budgets.toml`.

## 2026-12-23 — Lead: C-20 merged

- Merged `ticket/c-20-eval-trace`, adding Evaluate Selection (Ctrl+Shift+Enter / ⇧⌘↩) with a lazily paged result card, and Trace Calls with a gutter mark and a Calls panel. Both run in the app, IEx or the scratch VM, and are trust-gated. Helper methods 0x0360–0x0365, capability bit 8 (ADRs 0640–0648).
- Applied ADR 0645's `eval.inline` (p95 ≤ 20 ms; measured 0.5–0.8 ms) and `trace.overhead` (≤ 1.15×; measured 0.98–1.06) budgets, now 38 in all.
- Fixed the `mix_events` listener test race (ENOTCONN at shutdown).
- Open: `edit.input` paired runs gave p95 within budget for both binaries, but the branch's median work landed in the slower of two speed modes more often (15/20 vs 10/20). Rerun on a quiet machine before the alpha build (see `docs/perf/c-20-eval-trace.md`). macOS and Windows checks are pending with the founder.

## 2026-12-23 — Lead: plugins and framework adapters (tickets FW-01–FW-04, ADR 0710)

- Founder asked about plugin support, and about Oban and Absinthe. Decision (ADR 0710): one internal framework adapter contract (declarative DSL rules for the index, runtime inspectors through the helper, checks), proved first-party on Oban (FW-02) and Absinthe (FW-03). After that, narrow user integrations (FW-04): declarative packs, and project-side Elixir integrations in trusted projects. No marketplace or in-process plugins, per spec §8.9 and the anti-goals. All post-alpha.

## 2026-12-23 — Lead: alpha scope widened (ADR 0711)

- Founder: "I need this alpha to land hard". He also proposed an interactive supervision graph.
- New alpha tickets: B-07 split groups (ED-01 lists splits as P0, and they were missing), E-06 interactive supervision graph, C-09b git stage/commit/blame/branches, C-22 Credo and Dialyzer, C-23 Phoenix routes, HEEx navigation, Ecto schemas and migrations.
- DBG-06 and DBG-09 moved into the alpha.
- Queue after V-01, N-01, DBG-13 and V-02: B-07, E-06, O-01 (readable output), O-02 (actionable errors), both added later the same day; C-09b, C-22, DBG-06, DBG-09, C-23. Then a hardening window with no new features.
- Release notes: C-20 is no longer listed as missing, and has a headline entry. The DBG-06/09 items are no longer listed as missing either, since they are now alpha tickets; update the notes again if either slips.
## 2026-12-23 — N-01: learn while you work

- **N-01 done on Linux** (ADRs 0690–0702), for the alpha's tester, a Neovim user new to Elixir.
  - **Learn Elixir in Iridis** (ADRs 0690–0692):
    - A New Project card writes a project from embedded templates through `Staging`, offline, then opens `README.md` and the first exercise.
    - It has eight exercises as failing tests: patterns, guards, pipes, maps, structs, `with`, a GenServer, and a Phoenix route behind a checkbox, fetched from the local Hex cache.
    - Stubs call `LearnElixir.todo!/2`, whose message names the exercise, the file to edit and the guide. There are no type-checker warnings on 1.19 or 1.20.
    - The gated `ide-mix --test learn` passes on Elixir 1.19.7 and 1.20.5: unsolved, every exercise fails helpfully; with the reference solutions (tests only), everything passes with no warnings, and Phoenix works with `HEX_OFFLINE=1`.
  - **Plain-language errors** (ADRs 0693–0697):
    - `ide_mix::explain` recognises 16 error kinds, the exception module first and stable compiler phrases second. Each kind has a stable key, and the record carries a list of fixes, shaped for O-02.
    - It is tested against output captured from Elixir 1.19.7 and 1.20.5 (`crates/ide-mix/tests/explain/`, 28 and 29 records). A gated test captures again and compares.
    - The diagnostic popover gains an "In plain words" part the first time it shows a diagnostic. TEST RESULTS gets a card under the failure, made off the UI thread.
    - Safe fixes (a compiler-suggested function name, a full alias, `_unused`) are previewed and applied with **Apply Suggested Fix** (Alt+Enter / ⌥↩), as one undo step.
    - TEST RESULTS now labels the values "left" and "right" (ADR 0698).
  - **Progress in TESTS** (ADR 0699): "Learn Elixir · N of 8 solved", a bar, and the exercise list with guide and API links. Click an exercise to open its file.
  - **Keys for This View** (ADR 0700):
    - Open it with `?` outside text fields and the terminal, Ctrl/Cmd+K Ctrl/Cmd+S, or the palette.
    - It shows the winning bindings for the focused contexts from the live keymap.
    - `learn_ui::keys::register` takes a `KeysProvider`, the hook for V-01's Vim mode.
  - **First-run sheet** (ADR 0701): an additive "New to Elixir?" section (two lines in `whats_new.rs`).
  - **`docs/alpha/neovim.md`** (ADR 0702): "Neovim user? Start here". Items that need V-01 or V-02 are marked.
  - **Tests:**
    - ide-ui 165 pass (main had 158), plus 1 ignored.
    - The workspace, without ide-ui, has 963 passing and 115 ignored.
    - New: 3 explain unit tests, 2 + 1 gated fixture tests, 5 learn unit tests, 2 gated learn tests, and 7 ide-ui tests.
  - **Open:**
    - The Problems panel shows no explanations yet; only the popover and TEST RESULTS do.
    - No screenshots: this machine has no display.
    - `?` is not bound inside the editor. V-01's normal mode decides there.

## 2026-12-23 — V-01: Vim mode

- **V-01 done on Linux** (ADRs 0670–0685), for the alpha's Neovim tester. Off by default; `editor.vim on`, **Toggle Vim Mode** in the palette, or "Use Vim keys?" on the first-run sheet (next to N-01's "New to Elixir?") turn it on at once.
  - **Engine** (`crates/ide-ui/src/vim/`, ADR 0670): pure Rust, no GPUI. Keys and the editor's text go in; edits, the caret, selections and IDE requests come out as effects.
    - Modes: normal, insert, replace, visual (char, line, block).
    - Motions, with counts: `hjkl w b e ge W B E 0 ^ $ g_ | gg G { } % f t F T ; , H M L`, `Ctrl-d/u/f/b/e/y`, `zz zt zb`.
    - Operators: `d c y > < = gU gu g~ gc`, plus `p P x X r R J gJ ~ s S C D Y Ctrl-a Ctrl-x`, `.`, `u`, `Ctrl-r`.
    - Text objects: words, paragraphs, brackets, quotes, tags, and Elixir `ie`/`ae` from the tree-sitter node (`ide-index`'s new `ParsedFile::do_blocks_at`, ADR 0675).
    - Search `/ ? n N * # g* g#` with incsearch and hlsearch; `:s`/`:%s` with a live match highlight and count.
    - Registers (unnamed on the system clipboard, `a`–`z`, `0`–`9`, `-`, `_`, `+`), macros, marks, the jump list.
    - Ex commands `:w :q :wq :x :wa :qa :e :<line> :noh :d :y :m :t :> :< :j :set :reg :marks :bn :bp :bd`, with ranges, Tab completion and history.
  - **One Vim change is one undo step** (ADR 0672): multi-step changes collapse by undoing to the text before them and redoing as one edit. `.` replays the command with the inserted text.
  - **Adapter** (`editor/vim_keys.rs`, ADR 0671):
    - A keystroke interceptor exists only while Vim is on, and only for the focused editor.
    - Insert-mode typing passes through untouched.
    - Keys Vim does not use stay the IDE's: Cmd and Alt chords (Alt+Enter included), F-keys, and Ctrl keys outside Vim's set (ADR 0681).
    - The completion menu keeps its keys, and `Ctrl-n`/`Ctrl-p` move through it.
    - Normal mode draws a block cursor (ADR 0680). The status bar shows a mode badge with pending keys and `recording @q`. The command line is a strip under the editor (ADR 0682).
  - **IDE keys** (ADR 0678): `gd gr K ]d [d ]h [h gt gT` and LazyVim's Space-leader defaults. `]d`/`[d` are new actions (Next/Previous Problem in File).
  - **User mappings:** Vim lines in keymap.txt (`nmap`, `imap jk <Esc>`, `nnoremap`, `unmap`, `let mapleader`), the format V-02 imports into.
  - **Keys for This View** (ADR 0685, N-01's hook):
    - Vim's essentials and its IDE mappings come first.
    - `?` stays search backward. The sheet is on `<leader>?` and `<leader>sk`.
  - **Splits:** `:sp`, `:vsp` and `<C-w>` are `ExEffect::Split`/`Window` requests, the hook for B-07. Until then they say there are no splits, or move between tabs.
  - **Tests:**
    - The scripted suite has 377 cases. They cover motions with counts, operators, insert, dot repeat, text objects (16 Elixir cases, 3 tree-only), visual, undo, ex and macros.
    - There is also a dot-repeat matrix of 9 operators × 18 motion families (162 cases).
    - Every case checks the text, the cursor, one undo step, and that `u` restores the text. Insert, dot, undo and macro cases run again with editor-side typing.
    - ide-ui: 210 pass (main had 165), plus 1 ignored. Clippy is clean on Linux and Windows (xwin).
  - **`edit.input`, Vim off vs on** (ADR 0684): 8 interleaved pairs, order swapped halfway, `IRIDIS_PERF_EDIT_VIM=1`, release, llvmpipe under Xvfb in `iridis-linux-run:spike`, load 5–15. Medians over runs, in ms:

    | | work p50 | work p95 | handled p95 | painted p95 | frames p95 | lost |
    |---|---:|---:|---:|---:|---:|---:|
    | Vim off | 2.35 | 3.88 | 1.23 | 13.38 | 0.23 | 0 |
    | Vim on (insert) | 2.33 | 3.75 | 1.21 | 13.19 | 0.23 | 0 |

    Every run's buffer hash after typing is the same, so Vim on typed exactly what Vim off did. No budget change is proposed.
  - **Not done:**
    - The `:s` preview shows matches and a count, not the replaced text. The `c` flag is ignored.
    - No search offsets (`/foo/e`), `\zs`/`\ze`/`\%V`, or back-references in patterns.
    - No `:normal`, `:g` or `:sort`. No `za`/`zc`/`zo` (only `zR`/`zM`).
    - No cursor movement inside the command line.
  - **Open:**
    - `<C-o>` in insert mode splits that insert into two undo steps.
    - `d%` backward from an `end` leaves part of the token.
    - The block cursor does not show on an empty line.
    - Vim mode covers the editor only: `j`/`k` in the file tree are not Vim keys.

## 2026-12-23 — DBG-13: debugger polish

- **DBG-13 done on Linux** (ADRs 0650–0654; README "Debugger" check steps 12–14; screenshots `docs/demo/img/dbg13-inline-after-click-*.png` in both themes). Debugger polish from DBG-05/07/10.
  - **1. Startup message** (ADR 0650): a `NOT_FOUND` refusal that comes before the link's first `ModulesChanged` is now a pending breakpoint with the reason "The app is still starting; the breakpoint arms once its module is on the code path". It raises no notice and is sent again on `ModulesChanged`. Test: `tests/session.rs::an_early_refusal_is_pending_and_sent_again_on_modules_changed`.
  - **2. Missed raise** (ADR 0651, amends 0603): the recorder's raise session also sets `trace:function(S, on_load, …)`, so the loader arms a module before any of its code runs. A module's first event narrows it to its raising functions, or untraces it when it is not the project's. The 1 s tick stays as a backstop. Gated test: `beam_elixir` raises from the first call into a module that this call loads; the notice came 41.1 ms after the command (load ~24–45). Loading 102 Mix modules took 40–49 ms with the pattern and without it.
  - **3. Inline value after a click** (ADR 0654): not reproduced. Nine driven GUI runs on the phoenix fixture (breakpoint at 9, and at 7 plus F10; clicks at three places; 0.05–2.5 s timings; both themes) all kept line 6's `_params: %{}`, and so do DBG-10's own screenshots. No shim was added. Regression test: `inline.rs::run_to_cursor_from_line_9_to_11_keeps_line_6s_value`. Founder check step 14 asks for a recheck; ADR 0654 names the shim to add (a second `refresh()` 150 ms later) if it shows up again.
  - **4. Flaky `values_elixir`** (ADR 0653): three causes, all fixed at the source, not with longer timeouts. Line 115 of `variables.ex` had a capture, and `erl_debugger` line breakpoints also stop in the anonymous function on the line, so the process stopped a second time after Continue; it now calls a named function. A log-only breakpoint whose message fails is a log error and the process runs on. The decider gets 10 s to compile a condition or message (`DECIDE_PREP_MS`) and 1 s to run it. A new gated test checks a slow log message. Measured at load ~54: a false condition costs 86.1 µs per hit, a hit count 4.0 µs and a log point 80.2 µs.
  - **5. Expandable values** (ADR 0652): console results and watch values open as lazy trees (`debug_ui::result_tree`, a `TermView<TermPart>` per open value). "… N more" and cut rows fetch their part through `DebugSession::fetch_value`, show "loading…", and say why when the stop has gone. A watch tree closes when its stop ends. Checked in the GUI: `conn`, `Enum.to_list(1..500)` ("… 400 more" loads the next 100) and the watch `conn.req_headers`. Five unit tests.
  - **Acceptance:** `values_elixir` passed 20 times in a row in the full gated ide-debug suite (`--no-fail-fast`), twice: before merging main (load 2–37) and again after merging F-03a and C-20 (load 4–42). The slow log message ran on in 2.0–2.1 s every time. Per hit after the merge (median of 20): a false condition 29.7 µs, a hit count 6.7 µs, a log point 47.8 µs.
  - **Other gated failures in those 40 runs** (none in DBG-13's code; each was compared with main):
    - `test_run_elixir` (DBG-08's barrier: "no stop at line 5", the VM gone or held before ExUnit starts): 10 of the 20 runs before the merge, 0 of 20 after it. A/B before the merge: main (already with F-03a and C-20) 1 of 8, the branch 6 of 9. Swapping in main's fixtures or helper beams did not stop it, so whatever main fixed came in with the merge.
    - `beam_elixir::beam_only_on_phoenix` (DBG-07's held callers: "held b got its reply", once an Agent `{:get, _}` timeout): 4 of the 20 runs after the merge, none before. Main without DBG-13 failed it 2 of 4, so it came with the merge.
    - `session_elixir::debug_break_and_step_budgets_on_phoenix` (step p95 above 15 ms): 3 of 20 before the merge, 1 of 20 after. Step p95 swung from 1.3 to 58 ms between runs, and did not track the 1-minute load. In an interleaved A/B, main reached 16.4 ms and the branch 10.0 ms (3 pairs, load 27–39).
  - **Checks** (after merging main): fmt, workspace clippy and tests, `check-hot`, `perf check-budgets`, `cargo deny`, xtask tests (72), `check-macos`, `helper --check` (OTP 27; beams rebuilt after the merge), ide-ui clippy and tests in Docker (164 pass, 1 ignored), and Windows clippy for `ide-debug` and `ide-ui`.
  - **Open:**
    - Item 3 needs the founder's recheck on a real display (step 14).
    - In a short Watches panel, the empty state and the rows overlap the input. This was there before DBG-13.
    - The `session_elixir` step budget (15 ms) is noisy on the shared machine, on main too.
    - The founder's macOS and Windows check (steps 12–14).
  - **For the lead** (test and merge notes, not product limits):
    - `beam_only_on_phoenix` fails in about 1 run in 5 on main since the F-03a/C-20 merges (held callers not released after resume). It is for C-20 or DBG-07 follow-up.
    - `iridis_dbg_trace.erl` now holds DBG-13's raise session next to C-20's `calls` sessions. Git merged them without a conflict, and the beams were rebuilt. C-20's owner may want to read the merged file.

## 2026-12-23 — Lead: DBG-13 merged; DBG-14 opened

- Merged `ticket/dbg-13-polish` (ADRs 0650–0654):
  - a breakpoint refused during startup now waits for the app instead of failing;
  - raises are caught in modules loaded by the same call (an `on_load` trace pattern);
  - `values_elixir` is no longer flaky (three causes fixed);
  - console results and watches open as lazy trees.
- New alpha ticket DBG-14, first in the queue because it is a regression: held callers are not released after resume on Phoenix (`beam_only_on_phoenix`, 4 of 20 runs). It came in with the C-20 and F-03a merges. DBG-14 also covers the Watches layout overlap.

## 2026-12-23 — V-02: bring your Neovim

- **V-02 done on Linux** (ADRs 0740–0750), for the alpha's Neovim tester. **Import from Neovim…** (palette; a link on the first-run sheet when Neovim or a config is found) brings a Neovim config's mappings, leader and options into Vim mode.
  - **New crate `ide-nvim`** (ADR 0740), GPUI-free, behind a `Target` trait the app implements (`nvim_import::AppTarget`):
    - `locate`: finds `nvim` on PATH, Homebrew, `~/.local/bin`, bob, nix, snap, Program Files, WinGet and scoop, and the config through `XDG_CONFIG_HOME`, `NVIM_APPNAME` and `%LOCALAPPDATA%\nvim`;
    - `run`: the owned headless run;
    - `statics`: reads the config without Neovim;
    - `table`/`translate`: the mapping rules;
    - `report`: the text report and the keymap block.
  - **Reading Neovim** (ADR 0741): `nvim --headless -n -i NONE` with one Lua script, in a fresh temporary working folder:
    - `--cmd` takes a baseline of Neovim's own maps, and `-c` dumps after the config;
    - it fires UIEnter and VeryLazy, LspAttach on a scratch buffer and gitsigns' on_attach, and reads lazy.nvim key specs and LazyVim's LSP keys;
    - it writes JSON atomically.
    - Checked on Neovim 0.9.5, 0.11.7 and 0.13.0. LazyVim (401 maps) takes 0.4 s, kickstart 0.6 s, init.vim 0.2 s.
  - **Safety** (ADR 0742):
    - consent shows the exact command and the config folder, next to three ways that run nothing;
    - downloads go through a refusing local proxy that records the hosts, which the report lists ("api.github.com, api.mason-registry.dev, github.com" for LazyVim);
    - the config folder is snapshotted and put back;
    - `SSH_*` and `NVIM` are removed from the environment;
    - the run stops at 10 s with the process tree, and init.lua is then read without running.
  - **Only the user's own** (ADR 0743): Neovim's defaults (the baseline and `$VIMRUNTIME`), `<Plug>`, which-key groups, select- and terminal-only maps, and options at Neovim's default are left out and counted.
  - **Translation** (ADR 0744): one ordered rule table over command words, qualified function names, upvalues, callback text and desc words. It covers Telescope, fzf-lua, snacks, mini.pick, neo-tree, nvim-tree, oil, mini.files, LSP and diagnostics, gitsigns, fugitive, trouble, conform, neotest, vim-test, dap, toggleterm, Comment, bufferline and LazyVim's own helpers.
    - Targets are existing actions only, checked against the app's list. Approximations are marked ≈; misses name the missing feature.
    - Keys come over in Iridis notation (`<C-w><C-h>` → `<C-w>h`, `<A-j>` → `<M-j>`, `<Cmd>` only in normal mode).
    - Conflicts with Vim mode's defaults, the IDE's Ctrl keys and the user's own lines become row notes.
  - **keymap.txt** (ADRs 0745, 0746):
    - the import is one `# >>> Imported from Neovim` … `# <<< End of the Neovim import` block after the header's comments, so the user's own lines below it win;
    - re-import replaces only the block, and unticked rows stay in it as comments;
    - options are `set` lines: a new `Line::Set`, with `Options::set` shared with `:set`;
    - the save applies at once (`Editors::reload_vim_keymap`), with no restart.
  - **Without Neovim** (ADR 0747): a tolerant Lua tokenizer and a Vim-script reader. They handle `vim.keymap.set`, `nvim_set_keymap`, helper wrappers by inferred signature (kickstart's `map`), aliases, requires, lazy `keys = {…}`, `vim.opt`/`vim.o`, `vim.cmd [[…]]`, `let mapleader`, `set` and map commands, and follow requires and lazy imports.
  - **Dialog** (ADR 0749): one view through looking, consent, running, paste, report, saving and failed. The report shows each row with a checkbox, modes, keys, target, desc, origin and notes; skipped rows sit behind "Show the N skipped, and why", followed by Notes. "Turn on Vim mode" is offered with the save.
  - **Fixtures** (ADR 0748, `crates/ide-nvim/tests/data/README.md`):
    - LazyVim starter @ 803bc181 (Apache-2.0), kickstart.nvim @ 33f589f6 (MIT) and a hand-written init.vim, with the Neovim 0.13.0 dumps (redacted) and golden reports and keymap blocks (static ones for kickstart and init.vim);
    - a gated re-capture (`IRIDIS_NVIM`, `IRIDIS_NVIM_FIXTURE_HOMES`);
    - the `fixtures/manifest.toml` entry is proposed in ADR 0748 (lead-only file).
  - **Acceptance:**
    - The fixtures import as their goldens say, through ide-nvim's replica target and through the app's own target (ide-ui `nvim_import::tests`).
    - The import never hangs. A fake `nvim` that sleeps is stopped at its limit (unit test), and a real `init.lua` with `while true do end` is stopped at 10.0 s on 0.9.5, 0.11.7 and 0.13.0 (gated test), with a report.
    - With no Neovim, the static path imports every literal kickstart `vim.keymap.set` line (the terminal-mode `<Esc><Esc>` is left out as terminal-only), plus its LSP helper's maps: 26 to actions, 4 as keys and 19 skipped.
    - **Not met: 80 % of LazyVim's leader mappings on an action.** The measured coverage of the 162 leader keys (`lazyvim/coverage.golden`, ADR 0750):

      | | Keys | Share |
      |---|---:|---:|
      | On an action, the same command | 48 | 29.6 % |
      | On an action, the nearest (≈) | 23 | 14.2 % |
      | **On an action** | **71** | **43.8 %** |
      | As keys Vim mode runs | 6 | 3.7 % |
      | Not imported | 85 | 52.5 % |

      All 85 misses name a missing Iridis feature, and none is a translation failure:
      - 17 UI toggles;
      - 7 notification history;
      - 7 pickers;
      - 7 bufferline tab commands;
      - 11 git blame, stage and log (C-09b);
      - 4 GitHub;
      - 3 tab moves;
      - 3 history pickers;
      - 3 sessions;
      - 3 lazy.nvim windows;
      - the rest, 2 or fewer each.
      With the editor toggles, C-09b and the tab commands, coverage would be 67 %. No action was invented.
    - kickstart (live): 26 to actions, 4 as keys, 54 skipped. init.vim: 20 to actions, 13 as keys, 3 skipped, leader `,`, `set shiftwidth=4` and `set timeoutlen=500`.
  - **Tests:**
    - ide-nvim: 20 unit tests (one gated on `IRIDIS_NVIM`) and 6 fixture tests (one gated re-capture);
    - ide-ui: 213 pass (main had 210), plus 1 ignored. New: the fixtures through the app's target, every imported block applying cleanly in Vim mode and the GPUI keymap parser, and the target's answers.
  - **Not done:**
    - The 80 % LazyVim target: it needs new Iridis actions (ADR 0750 lists them by keys gained).
    - Options Iridis has no setting for (relativenumber, scrolloff, wrap, tabstop) are shown, not imported.
    - The dialog has no screenshot yet. Run on Linux with `cargo run`; the GPUI view is not driven by a test.
  - **Open:**
    - Mappings to features Iridis does not have yet are skipped, with the reason: 73 of a stock LazyVim's 162 leader keys after B-08 (some UI toggles, notification history, git blame and staging, some pickers).
    - A plugin that opens its own network connection, ignoring proxy settings, is neither blocked nor listed.
    - Keys a plugin defines later than VeryLazy plus 50 ms are missed.
    - On macOS the IDE's Cmd keys never conflict, so no "takes these keys from the IDE" note appears there.

## 2026-12-23 — Lead: V-02 merged

- **V-02 merged** (ADRs 0740–0750). Applied ADR 0748's `nvim-import-configs` entry to `fixtures/manifest.toml` unchanged.
- **LazyVim coverage target lowered** (lead note in ADR 0750). V-02 measured 71 of 162 leader keys (43.8 %) on an Iridis action, not the 80 % asked for. Each of the other 85 says which feature it needs.
  - The new acceptance: every key lands on an action or names the missing feature. Mapping keys to near-misses to pad the number is rejected.
  - Tab commands and simple toggles go into B-08, git keys come with C-09b, and the rest stays post-alpha. That should reach about 67 %, to be re-measured in the hardening window.
- **Split ticket renamed B-08.** The split ticket shared the id B-07 with the done themes ticket.
  - ADRs 0679, 0685, 0711 and 0750 still say B-07.
  - Vim's "no splits" message no longer names a ticket.
- Checks on the merged tree:
  - fmt, check-budgets (38), xtask (72), check-hot, known-limitations, deny, ide-nvim (26), check-macos;
  - ide-ui clippy and tests in Docker: 219 passed, 1 ignored.

## 2026-12-23 — E-06: interactive supervision graph

- **E-06 done on Linux** (ADRs 0720–0733, `docs/perf/e-06-graph.md`). The founder asked for "another view of the supervisor tree … as a graph or interactive tree people could move stuff around in or filter and search".
  - **A second view of the same models** (ADR 0720):
    - SUPERVISION has a **Tree | Graph** switch, and switching keeps the selection.
    - The graph reads E-02's `SupervisionTree` and `ProcessTable` and adds no helper load. Its only own requests are explicit actions: Links, colouring, Kill.
    - On first opening it expands all, folds OTP's and Elixir's own applications, and fits the graph (or opens at 80 % on the project's application).
  - **Layout** (ADRs 0721–0723):
    - A linear-time Buchheim tidy tree, left to right or top down.
    - Stable keys come from the application and child ID (the PID only for `:undefined` children), so a refresh relays out only when the structure changed. Moves animate in 260 ms, and cards fade in and out.
    - Supervisors with more than 32 children become group nodes with a count and an activity strip, opened in pages of 50.
  - **Painting** (ADR 0724): one custom GPUI element.
    - Linear culling, then three levels of detail: dots, cards, text.
    - Text is cached per size step, and dimming is drawn as a scrim.
    - It has a minimap. Steady frames allocate nothing (a test asserts it).
  - **Interaction** (ADRs 0725, 0731):
    - Pan, wheel and pinch zoom, and keys (arrows along the tree, Enter, Space, `/`, `+`, `-`, `0`, `F`, and an Escape cascade).
    - Drag a card to move it with its subtree. Pins are saved per project by key, and survive restarts. There is a Reset Layout.
    - Focus This Subtree. Cards in view are accessible tree items.
  - **Search** by name, registered name, module, PID or application, with matches lit and the rest dimmed.
  - **Filters** by application, kind, mailbox above N, and restarted in the last 5 minutes.
  - **Colour by** memory, reductions/s or mailbox, with a legend (ADR 0727).
  - **Links and monitors overlay**, with outside processes placed by a small force layout (ADR 0726).
  - **Live** (ADR 0729):
    - A restart flashes amber, with "restarted · was <previous PID>".
    - Crashed cards turn red, and hovering shows the exit reason from the console's Logger reports.
    - Auto-refresh is off by default, every 1, 2 or 5 s, incremental, and only while the graph is shown.
  - **Kill Process…** (ADR 0728): dev runs in trusted folders only, never OTP's own apps, confirmed, through C-20's evaluate (`:c.pid(0, …)`, local VM only).
  - **Speed** (ADRs 0730, 0733):
    - Models of 1,500 or more nodes are built on a worker on refresh.
    - Builds share sibling strings and reuse buffers, which made the 10,000-node build cost a third less.
    - A failed refresh keeps the children it listed, instead of dropping 10,000 cards for one refresh.
  - **Learn Elixir exercise 8, "Supervisors"** (ADR 0732): a `:rest_for_one` bakery, killed from the graph. Phoenix becomes exercise 9.
  - **Driver:** `IRIDIS_PERF_GRAPH=overview|search|metric|flash|measure` sets up the screenshots and measures at 10,000.
- **Acceptance on the 10,000-worker lab:**
  - The graph matches the tree view: 10,048 rows; 10,017 are nodes and 31 are under folded system applications.
  - Killing `OtpLab.Config` flashes exactly one restart, with the previous PID (`perf: graph: flash: 1 restart(s), previous <0.218.0>`).
  - Pins are keyed by application and child ID, so they survive restarts (unit tests). Search and filter relight in the same frame.
  - Proposed `runtime.graph.frame`: the worst camera phase's p95 is 0.74 ms (≤ 8 ms).
  - Proposed `runtime.graph.layout`: a refresh that changes 50 nodes costs p95 3.7 ms on the UI thread (CPU 2.5 ms; ≤ 4 ms), at load 43 → 22. The ADR 0730 TOML is for the lead.
- **Screenshots:** `docs/demo/img/e06-{overview,search,metric,flash}-{dark,light}.png`.
- **Tests:**
  - ide-ui 186 pass and 2 are ignored (main: 165 and 1).
  - The workspace without ide-ui has 1,035 passing and 115 ignored.
  - The gated learn tests (unsolved/solved on 1.19.7 and 1.20.5, and Phoenix offline) pass.
- **Open:**
  - The budgets should be confirmed on an unshared host; this one was at load 20–80. They also need a perf-e2e scenario around the driver.
  - macOS and Windows have been type-checked and pass clippy, but have not been tried by hand.
  - The links overlay covers the selected node and up to 31 of its children, not a whole large subtree.

## 2026-12-23 — Lead: E-06 merged

- **E-06 merged** (ADRs 0720–0733): the interactive supervision graph.
- **Budgets applied from ADR 0730**, unchanged: `runtime.graph.frame` (p95 ≤ 8 ms) and `runtime.graph.layout` (p95 ≤ 4 ms), on `otp-lab-10k`. The fixture's manifest entry lists both. There are now 40 budgets.
  - `runtime.graph.layout` measured p95 3.7 ms against 4.0 on a host at load 20–80, so the margin is thin. Re-measure on an unshared host in the hardening window.
  - A perf-e2e scenario that runs `IRIDIS_PERF_GRAPH=measure` is a follow-up.
- Resolved append conflicts in progress, the ADR index and release notes. The "New to Elixir?" entry now says nine exercises, as E-06 adds a supervisors one.
- Checks on the merged tree:
  - fmt, check-budgets (40), xtask (72), check-hot, known-limitations, deny, ide-mix tests, check-macos;
  - ide-ui clippy and tests in Docker: 240 passed, 2 ignored.

## 2026-12-23 — DBG-14 done on Linux (ADRs 0760–0764)

- **DBG-14 done on Linux** (ADRs 0760–0764; screenshots `docs/demo/img/dbg14-watches-*.png`, both themes). The held-caller regression is fixed at its source, the merged trace module has been reviewed as one design, and Watches is correct at short heights.
  - **Root cause of "held b got its reply"** (ADR 0760, amends 0607): a race in DBG-07's own watcher, not a line of C-20 or F-03a. On resume the agent tells the guard and then the watcher, and nothing orders the two. The watcher read each held caller's queue length as `base` after the server had already resumed. When b's reply landed first, `base` counted it, b's queue never grew, and b stayed suspended until the 30 s cap. A temporary log line showed the reply already in the mailbox in 4 of 6 runs. A scratch module reproduces it deterministically: stuck before, released after.
  - **Fix:** a caller is released when its own reply is in its mailbox, matched by the call's monitor reference (`{[alias|Ref],_}`, `{Ref,_}` or `{'DOWN',Ref,…}`). The reference comes from the `'$gen_call'` receive trace, or else from the caller's `gen:do_call/4` frame. The check runs at `{resumed}` and then every 10 ms. No timeout was lengthened.
  - **Second cause in the same test** (ADR 0762): "the Agent handling `{:get, _}`: timed out". The breakpoint answer went out before the watcher had traced the scope's targets. Arming took 398 ms at load 62–79. The agent now waits for the watcher's ack (`iridis_dbg_watch:targets/1`, at most 5 s) before it answers.
  - **Trace module review** (ADR 0761): sessions only ever clear their own patterns. Two faults were fixed:
    - Stopping C-20's engine removed the VM-wide crash logger handler that the debugger's engine had installed. `iridis_dbg_crash:remove/1` now takes the owning tracer.
    - Call-trace returns were routed by stack guesswork and could land in the history. They are now routed by timestamp shape: a tuple goes to the calls, an integer to the history.
    - Holds stay the watcher's alone. Stopping a call trace neither releases nor keeps them.
  - **Raise narrowing gap** (ADR 0764, amends 0651), found by the new test at load 35: narrowing a freshly loaded module (untrace all, then trace the kept functions) left its raising functions untraced for one `trace:function` call, so a raise in that window gave no notice. In a scratch test it missed 84–93% of 100,000 raises across 1–2 narrowings, and 0 after the fix. The kept functions are now traced first, and the others are untraced one by one (one call each, only those still traced).
  - **New gated test** `beam_elixir::call_trace_beside_held_callers`:
    - Setup: raise notices on, two C-20 call traces (`Cart.add/2`, `handle_call/3`), a message-scoped breakpoint and a hold of b and c.
    - During the hold it stops one trace; the callers stay held.
    - Both replies arrive after resume: 100–955 ms after it over 20 runs, and b's traced `add/2` took over 5 s.
    - The stopped trace keeps a's and b's entries. The raise session still gives a notice.
    - `callers_mailbox_and_hold` now waits for c's call to be queued instead of sleeping 400 ms.
  - **Watches at short heights** (ADR 0763):
    - Tab-body empty states measure their box and show in full when they fit. Otherwise they become one row (icon, title, short hint) with the full text as a tooltip.
    - Tab bodies and the Watches list clip.
    - The Watches field sits under a divider.
    - Checked from screenshots in both themes at 220 px, 140 px and the 96 px minimum (and tall): no overlap.
  - **Acceptance:** 20 full gated ide-debug suites in a row, run from the release test binaries in cargo's order (`--ignored --test-threads=1`).
    - Load: runs 1–5 had 12 busy loops plus the main A/B running beside them (load 21–58), runs 6–10 the main A/B beside them (18–39), runs 11–20 the machine's own load (3–27).
    - `beam_only_on_phoenix`: 20 of 20. `call_trace_beside_held_callers`: 20 of 20.
    - `values_elixir`, `stepping_elixir`, `test_run_elixir`: 20 of 20.
    - `session_elixir`: the step budget (p95 > 15 ms, 20–204 ms) failed in 6 runs, 5 of them under the synthetic load. `a_stop_overtakes_a_2mib_processes_answer_on_phoenix` failed once, at load 58 ("0/30 stops sent before the answer arrived": the hit always came after the answer).
    - Main (d337e41), 8 runs in the same window: `beam_only_on_phoenix` failed 4 (3 × the Agent `{:get, _}`, 1 × "held b got its reply"), and the step budget failed 7.
    - C-20's `ide-runtime` `live_elixir`: 4 of 4 (3 at load 29–49, 1 after the last helper change).
  - **Checks:**
    - Passed: fmt, workspace clippy and tests (without ide-ui), `check-hot`, `perf check-budgets`, `cargo deny`, xtask tests (72), `known-limitations --check`, `check-macos`, `helper --check` (OTP 27), and Windows clippy for `ide-debug` and `ide-ui`.
    - ide-ui clippy and tests in Docker: 217 pass, 1 ignored.
    - After the last helper change: `helper --check`, workspace tests and `live_elixir` again.
  - **Open:**
    - The `session_elixir` step budget (15 ms) is still noisy under load, on main too.
    - The founder's macOS and Windows look at the Watches panel.
  - **For the lead:**
    - No protected files changed.
    - Main gained V-02 since this branch was cut, so `docs/progress.md`, `docs/adr/README.md` and `docs/spec/tickets.md` will need a docs-only merge.

## 2026-12-23 — Lead: DBG-14 merged

- **DBG-14 merged** (ADRs 0760–0764). The held-caller regression's root cause was a race in DBG-07's watcher: on resume it read each caller's queue length after the reply could already have arrived. A caller is now released when its own reply, matched by monitor reference, is in its mailbox. No timeout was lengthened.
- Three more fixes in the same module set:
  - a breakpoint answer is held until the watcher has armed;
  - stopping a call trace no longer removes the debugger's crash handler;
  - raise narrowing on a fresh module no longer leaves a window where functions are untraced.
- No protected-file changes.
- Checks on the merged tree:
  - fmt, check-budgets (40), xtask (72), check-hot, known-limitations, deny, `helper --check` (OTP 27), ide-debug tests, check-macos;
  - ide-ui clippy and tests in Docker: 241 passed, 2 ignored;
  - gated `beam_elixir` (release, OTP 29 cell): 3 of 3 passed.
- Still open: the `session_elixir` step budget is noisy under load, on main too, and goes to the hardening window. The founder's macOS and Windows look at the Watches panel is pending.

## 2026-12-23 — B-08: editor split groups

- **B-08 done on Linux** (ADRs 0770–0784; README "Editor groups (B-08)" check steps 1–11 on macOS and Windows; screenshots `docs/demo/img/b08-two-groups-*.png`, `b08-three-groups-*.png` in both themes, `b08-tab-drag-dark.png` and `b08-after-drop-dark.png`). The editor splits into groups, each with its own tabs.
  - **Layout** (ADR 0770, `editor/groups.rs`, pure and unit-tested): a tree of splits with fractions. It splits, removes, resizes, equalizes, and finds the neighbour in a direction (largest overlap, then nearest centre). Drawn with flex bases and gpui-kit's divider handle. A divider highlights on hover, drags with a minimum group size, and resets on double-click.
  - **One file in two groups** (ADRs 0771, 0772): the document keeps one owner `EditorState`, which holds the undo history. Other groups show read-only mirrors that replay each owner edit; selections and scroll are per view. The focused group always shows the owner: focusing a group swaps owner and mirror (text, selections, scroll and folds).
    - Mirrors follow the owner's highlighting (`syntax::follower_factory`), share its gutter (diagnostics, tests, breakpoints) and copy its git bars.
    - Sync checks:
      - a length check after each edit;
      - a full rope comparison at the typing pause;
      - a resync on a mismatch and on reload.
      `perf_edit` counts resyncs.
  - **Cached group views** (ADR 0773): each group is a `GroupView` entity drawn with `AnyView::cached`, so a keystroke repaints the focused group only.
    - Fixed while measuring: carets that kept blinking in unfocused editors. `EditorState::focus` starts the blink timer, and only GPUI's blur stops it; GPUI sends no blur for an editor focused and left within one update, or while the window is inactive. Each leaked timer repainted its group every 500 ms.
    - `editor::focus_editor` now starts the caret only in the editor that still has focus when the update ends, and only while the window is active.
  - **Focus and the mouse** (ADR 0774): only the focused group's active tab has the accent underline. A click in another group focuses it and keeps the click (cursor placement, selection).
  - **Commands and keys** (ADR 0776; 28 new actions, each in the palette):

    | Command | Linux and Windows | macOS |
    |---|---|---|
    | Split Editor Right | Ctrl+\ | ⌃⌘\ (⌘\ stays Toggle Breakpoint) |
    | Split Editor Down | Ctrl+K Ctrl+\ | ⌘K ⌘\ |
    | Focus Group Left/Right/Above/Below | Ctrl+K arrows | ⌘K arrows |
    | Focus First/Second/Third Group | Ctrl+1/2/3 | ⌘1/2/3 |
    | Move Tab to Group Left/Right | Ctrl+Alt+Left/Right | ⌃⌘←/→ |

    - Palette only: Move Tab to Group Above/Below (Ctrl+Alt+Up/Down stay Add Cursor), Close Group, Close Other Groups, Reset Group Sizes.
    - Closing a group's last tab closes the group.
  - **Tab drag** (ADR 0777): drop a tab on a tab or the strip to move it, or on a group's edge to split there. While dragging, the edge band under the pointer lights up with a half-group preview, and the middle with a framed one.
  - **Session** (ADR 0775): views are saved in group order, so a file shown twice is listed twice, plus an `editor-groups 1 …` layout line with sizes, active tabs and pins. Restore installs the empty groups before the files load, then places each view.
    - Checked in the GUI: three groups with a dragged divider (0.36/0.64), quit with Ctrl+Q, reopen. The groups, tabs and sizes came back.
  - **Panels follow the group** (ADR 0781): any open (go to definition, test failures, debugger stops, search, the file tree) shows the file in the group where it is already visible, else in the focused group.
  - **Vim** (ADR 0780): a window is a group.
    - `:sp`, `:vsp`, `:new`, `:vnew`, `:q` and `:close` work on groups, and so do `<C-w>` s/v/n, h/j/k/l, w/W, p/t/b, q/c, o and the new `=`.
    - `:q` on a mirror closes that view only.
  - **Tab commands** (ADR 0779): Close Other Tabs, Close Tabs to the Left/Right, First/Last Tab and Pin Tab, in the palette and the tab's right-click menu (with Split Right/Down and Copy Path).
    - Pinned tabs stay first, show a pin, and survive the close commands.
    - Closing several unsaved files asks once ("Save changes to N files?").
  - **Editor toggles** (ADR 0778): Toggle Line Numbers, Whitespace, Indent Guides, Inline Diagnostics and Soft Wrap. They are global, apply to every view, and are kept in settings.txt as `editor.*`.
  - **Neovim import** (ADR 0782): the tab commands, toggles and window keys now land on these actions. **LazyVim coverage: 86 of 162 (53.1 %)**, up from 71: 60 exact, 26 ≈, 3 as keys, 73 skipped (each names the missing feature). The kickstart and init.vim goldens move their `<C-w>` maps from keys to actions.
  - **Also fixed:** the breadcrumbs kept showing the previous file after a switch to a file whose cursor facts were cached (also on main; `make_active` now clears the cache).
  - **Perf** (ADR 0784): `IRIDIS_PERF_EDIT_GROUPS=3|3same` and `IRIDIS_PERF_GROUPS=n` drive groups in the existing in-app driver. Paired runs of main d337e41 and the branch, release, Docker, 6 order-swapped rounds of each mode on llvmpipe and on Intel UHD. Medians, ms:

    | Renderer | Mode | work p95 | frames p95 | open work p95 | inactive renders |
    |---|---|---:|---:|---:|---:|
    | llvmpipe | main | 6.04 | 0.36 | 11.16 | – |
    | llvmpipe | branch, 1 group | 6.15 | 0.37 | 10.77 | 0 |
    | llvmpipe | branch, 3 groups | 6.12 | 0.37 | 10.93 | 2 |
    | llvmpipe | branch, 1 file in 3 groups | 8.89 | 0.53 | 10.01 | ~406 |
    | Intel | main | 5.64 | 0.34 | 9.76 | – |
    | Intel | branch, 1 group | 5.83 | 0.35 | 10.50 | 0 |
    | Intel | branch, 3 groups | 5.83 | 0.35 | 10.36 | 2 |
    | Intel | branch, 1 file in 3 groups | 8.69 | 0.52 | 9.75 | ~407 |

    - Every run typed the same text, with 0 lost frames. The views stayed in sync with 0 resyncs.
    - The 2 inactive renders are the first keystroke's (the file turns dirty).
    - With one file in three groups, the two mirrors repaint on each key: +2.7 ms, still under a frame.
    - **`ttw.s1` with a restored split** (20 pairs, p50): llvmpipe 78.78 (main) / 78.77 (1 group) / 78.52 ms (3 groups restored); Intel 45.96 / 46.29 / 45.58 ms. The paired median differences are within ±0.4 ms.
    - No budget change is proposed.
  - **Tests:** the GPUI side (mirrors, restore, drag) has no unit test; it was checked by driving the app and by the perf driver's sync checks. ide-ui 225 pass (main had 219), plus 1 ignored: the layout tree (5) and the toggle settings. ide-nvim 20 + 6 with re-blessed goldens. xtask 72.
  - **Checks:**
    - fmt; workspace clippy and tests (without ide-ui);
    - check-hot; `perf check-budgets` (38, valid); `cargo deny`; known-limitations;
    - check-macos;
    - ide-ui clippy and tests in Docker; Windows clippy (xwin) for ide-ui.
  - **Not done:**
    - No relative line numbers (gpui-kit draws absolute numbers only) and no zen mode.
    - Vim mode has no `<C-w>` resize-by-count (`+ - < > _ |`) or window moves (`H J K L`).
    - Neovim's `set number`/`wrap` options are still shown, not imported as the new toggles.
  - **Open:**
    - Mirrors show the owner's gutter and git bars, but not its squiggles, bracket-pair frames or inline values. Hover and completion work in the focused group only.
    - Events that notify the whole editor area (opening a file, new diagnostics, a tab turning dirty) repaint every group once.
    - An older build that reads a split session opens each file once, in one group.

## 2026-12-23 — Lead: B-08 merged

- **B-08 merged** (ADRs 0770–0784): editor split groups, owner/mirror views of one file, session restore of the layout, Vim `:sp`/`:vsp`/`<C-w>` on groups, tab commands and pins, and editor toggles. It also fixes leaked caret timers in unfocused editors (ADR 0773).
- LazyVim coverage is now 86 of 162. Stale V-02 limitation lines about splits are removed, and the miss count is updated to 73.
- No protected-file changes. `edit.input`, `edit.open` and `ttw.s1` are unchanged in paired runs (ADR 0784). One file open in three groups costs about +2.7 ms per key, still under a frame.
- Checks on the merged tree:
  - fmt, check-budgets (40), xtask (72), check-hot, known-limitations, deny, check-macos;
  - ide-ui clippy and tests in Docker: 247 passed, 2 ignored.
- ide-nvim failed once (19 of 20), then passed 70 runs in a row. The suspect is the "text file busy" race in `a_hanging_nvim_is_stopped_at_the_limit`, fixed in the next commit.

## 2026-12-23 — O-01: readable output

- **O-01 done on Linux** (ADRs 0790–0809, `docs/perf/o-01-readable-output.md`). Errors, crash reports and logs are shown as entries, not lines. The raw text is kept as it came and is one click away (**Raw**) or one copy away.
  - **`ide-output`, a new GPUI-free crate** (ADRs 0790–0796):
    - Entries partition the raw lines, as line ranges into a capped text, so Raw and copies are exact.
    - A per-line state machine recognises Logger lines, exceptions, crash and supervisor reports, compile errors and warnings (old and new formats), test failures and Phoenix/Ecto lines.
    - Stack frames are classified with D-03's `FrameContext`: project frames are shown and linked, the rest fold to "+N frames in deps and Elixir", and the first project frame is the entry's link.
    - `inspect` output is parsed into a `TermPart` and shown in TermView, with search inside. Changesets read `field: message`.
    - DBG-07's masking applies to every row, tree and copy; only Raw is unmasked.
    - Identical entries collapse with a count and first and last time. Repeated compile warnings show once. In a compile cascade the first error is marked **likely cause**, and the rest are grouped under it.
    - Phoenix requests are grouped by `request_id` (with no request IDs, nothing is grouped). Each row has the verb, path, status, time, query count and DB time, and opens to params, logs and queries. A request that raised is red and opens its error. A query repeated in one request gets an N+1 hint.
    - Rows are flat and uniform, with tail-incremental layout. The recogniser does 0.54–0.65 µs a line.
  - **Logger handler `iridis_helper_log`** (ADRs 0797–0799):
    - LOG_START, LOG_READ (a long poll) and LOG_STOP (0x03E0–0x03E2), with capability bit 9 (512). Events 0x04E0–0x04EF are reserved; none are sent.
    - The handler formats with the default handler's formatter at log time, so the records' text matches the console's. Crash terms are bounded and masked on the VM.
    - Records are aligned to text entries, whether the record arrives first or late. In an instrumented run the structure comes from the handler.
  - **Where it applies** (ADRs 0801, 0804, 0805):
    - The runtime console: the reader threads are unchanged, and a feed thread recognises off the UI thread.
    - The RUN dock, and the generators' and New Project's job output. C-17's 32-line limit is gone.
    - Test logs: **Open as Readable Output** on a failure's captured log and console output.
    - The terminal keeps its `file:line` links and gains **Open Last Error in Readable View**. **Paste as Readable Output** opens copied text.
  - **Filters and navigation** (ADR 0806): level, errors only, application, text search, a **Saved** marker on each save (and **Recompiled** on each recompile), **Show Only New**, Pause (with a count of what arrived) and Follow. Every control is in the palette (`Output: …`).
  - **Crash cards** (ADR 0795): process and name, reason, last message, the state folded, the stack, restarts attached ("restarted N times"), and **Show Process** while the app runs.
  - **N-01 explanations** under errors, in the problem popover's format.
  - **Not landed:**
    - The append-cost A/B compares Raw against Readable in one binary, not against a build of main, because main has no `log.flood` driver (ADR 0809).
    - **Show Process** searches the process table by the crash's registered name. A crash of an unnamed process has no Show Process.
    - The explanation card under an error is mouse-only. Its text is also in the problem popover and in TEST RESULTS.
    - Test logs open in a readable tab in the editor area, not inline in TEST RESULTS.
    - The terminal is not recognised continuously: it has links and **Open Last Error in Readable View** only, as the ticket says.
    - Pasted text and the dock classify frames by the folder's own apps (`apps/*`, the folder name) only.
    - Events 0x04E0–0x04EF are reserved but unused: records are polled with LOG_READ.
- **Acceptance:**
  - The recordings of `fixtures/phoenix` (plus an overlay) on Elixir 1.19.7/OTP 28 and 1.20.5/OTP 29 give the expected entries, with raw text identical to the input (9 corpus tests): request error, GenServer crash with a large state, supervisor reports, a compile cascade from a missing `end`, Ecto N+1, log flood, warnings across recompiles, and test failures.
  - The gated `log_elixir` test runs `phx.server` with the handler on both versions (2,410 and 2,421 lines; 414 records, of which 413 aligned and 1 was a debug report never printed). Entries from records arriving first, records arriving late, and text alone have the same shape, with 0 mismatches. The crash comes from the handler, with its state.
  - An offline test checks that the same records give the same entries on both alignment paths.
  - No redaction canary appears in a card, tree, entry copy or handler term.
  - `log.flood` (50,000 lines at full speed, 5 paired runs): frame work p95 4.03 ms (worst run 4.77 ms; budget 8 ms). Line latency p95 at most 60.2 ms (budget 100 ms).
  - The console's append cost is unchanged in paired Raw/Readable runs: 12.9 against 12.6 µs per 4 KiB chunk at full speed, and 51.6 against 53.6 µs when paced.
  - Feed batches went from 2,048 to 256 lines per hold of the lock, after one run's frame reached 8.4 ms waiting for it.
  - The budget and fixture TOML are proposed in ADR 0808, for the lead.
- **Screenshots:** `docs/demo/img/o01-{crash-card,folded-trace,request,compile-cascade}-{dark,light}.png`.
- **Tests:**
  - ide-ui 246 pass and 2 are ignored (main: 240 and 2).
  - ide-output has 10 unit tests, 9 corpus tests and 1 gated test.
  - The workspace without ide-ui has 1,011 passing and 116 ignored.
- **Checks:** fmt, workspace clippy and tests, check-hot, `perf check-budgets` (40, valid), xtask tests (73), `cargo deny`, known-limitations, `helper --check` (OTP 27), the gated `log_elixir` on 1.19.7 and 1.20.5, the gated `ide-runtime` `live_elixir` (3) on 1.20.5, check-macos, ide-ui clippy and tests in Docker, and `cargo xwin clippy` for ide-ui all pass.

## 2026-12-23 — Lead: O-01 merged

- **O-01 merged** (ADRs 0790–0809): readable output. It adds the new crate `ide-output`, the Logger handler `iridis_helper_log.erl` (methods 0x03E0–0x03E2, capability bit 9) and the readable console, RUN dock and job output.
- Applied from ADR 0808, unchanged: fixture `log-flood-50k`, and budgets `log.flood.frame` (p95 ≤ 8 ms) and `log.flood.latency` (p95 ≤ 100 ms). There are now 42 budgets. The ticket's single `log.flood` budget is split into those two.
  - Re-measure on an unshared host in the hardening window.
  - A perf-e2e scenario is a follow-up.
- Checks on the merged tree:
  - fmt, check-budgets (42), xtask (73), check-hot, known-limitations, deny, ide-output tests, `helper --check`, check-macos;
  - ide-ui clippy and tests in Docker: 253 passed, 2 ignored;
  - gated `ide-runtime` `live_elixir`: 3 of 3, plus the ide-runtime unit tests.

## 2026-12-23 — C-09b done on Linux (ADRs 0810–0827)

- **C-09b done on Linux** (ADRs 0810–0827; screenshots `docs/demo/img/c09b-{changes,blame,branches,commit}-{dark,light}.png`). Iridis stages, commits, blames and switches branches by running the installed `git`; status, markers and diffs stay in-process.
  - **ide-git** (ADRs 0810–0817): `cli` finds `git` by absolute path (≥ 2.26) and runs it through `ide_proc::Supervisor` with fixed arguments, user text on stdin or after `--`, literal pathspecs, no prompt, editor or pager, a timeout and Cancel. `guard` builds the untrusted-folder overrides: hooks from an empty folder, fsmonitor off, and every program-valued key the repository sets replaced by the user's own value, git's default or empty; three keys with no safe value refuse. `write` stages, unstages and discards whole files and any lines of a diff (the new index text is merged from the diff the user saw, written with `hash-object` + `update-index`, refused when stale). `commit` runs `git commit -F -` (amend; signing as configured, failures named). `blame` parses `--porcelain` (`--contents -` for a dirty buffer). `refs` lists branches with ahead/behind, switches, creates, logs, shows a commit and builds fetch/pull/push arguments.
  - **GUI** (ADRs 0820–0826): CHANGES has a commit box (Ctrl/Cmd+Enter, Amend, "Commit (n)", untrusted note, spinner with Cancel, outcome with git's output), then Staged Changes and Changes with hover buttons, header Stage All/Unstage All, keys and a "…" menu. The diff view stages hunks from +/− gutter markers and lines from a selection. Blame is a column left of the line numbers, painted from the editor's row layout (age bar, hover card, click for the commit). Switch Branch… and Git Log/File History use the picker; a commit opens in the diff view. Fetch, pull and push run in a TERMINAL tab. One write runs at a time; nothing runs on a timer.
  - **Actions and V-02** (ADR 0827): 19 git actions with stable ids ("Git: …" in the palette). LazyVim leader coverage is now **82 of 162 (50.6 %)**, up from 71 (43.8 %): 56 the same command, 26 nearest, 6 as keys, 74 not imported. Goldens re-blessed (LazyVim, kickstart, init.vim); only git rows changed.
  - **Acceptance** (`crates/ide-git/tests/writes.rs`, temporary repositories with `Iridis Test <test@example.invalid>`, `GIT_CONFIG_GLOBAL` isolated, `GIT_CONFIG_NOSYSTEM=1`, pushes only to a local bare repository):
    - stage a hunk, commit, the status clears; lines, CRLF, BOM and new files by line; whole files; unstage before the first commit;
    - amend replaces the last commit (message, tree, parent);
    - blame equals `git blame --line-porcelain` per line (commit, original line, path) for a file renamed in its history and for a buffer with unsaved lines;
    - an untrusted commit runs no hook (`pre-commit`, `commit-msg`, `post-commit`), no fsmonitor, filter or `gpg.program` from the repository, and lists the hooks skipped; the same commit trusted runs them;
    - a signing program that fails gives a Signing error; one that hangs is stopped by the timeout and by Cancel, and nothing is committed;
    - the status service sees the writes (C-09 behaviour holds); `tests/no_writes.rs` now also runs blame, log, show and branches in both trust modes and requires no write.
  - **Perf:**
    - **Blame** (release, git 2.43, generated `blame-10k`: 10,075 lines, 120 commits, one rename; 30 runs after a warm-up, load 9–13): trusted file p50 221.1 / p95 233.8 / max 255.8 ms; buffer p95 231.5 ms; untrusted file p95 223.8 ms, buffer p95 224.7 ms; parsing 1.6–1.8 ms. Off the UI thread. Budget `git.blame` p95 ≤ 300 ms and the `blame-10k` fixture entry are proposed in ADR 0815 (lead-only files).
    - **Status refresh unchanged** (paired, `examples/status_vs_git` built from main and from this branch, 10 alternating pairs of 20 runs, order swapped halfway, a clone of this repository, load 64–68): paired median differences: first status −0.95 ms, full refresh −1.39 ms, one-path refresh −1.46 ms, index rewrite +0.03 ms (main medians 18.0 / 12.8 / 6.2 / 0.48 ms). All within the noise of a loaded host; the status code is unchanged.
  - **Found by the screenshots and fixed:** the blame column painted under the editor (an absolute box without insets sits where the flow puts it: y = 834 px); both CHANGES sections showed `MM` (each now shows its side's letter); the branch picker's names did not line up and showed `↓0`; a commit's subject appeared twice; recent blame runs were cool-coloured (now warm).
  - **Checks:**
    - Passed: fmt, workspace clippy and tests without ide-ui (1,019 passed, 116 ignored; ide-git 65), `check-hot`, `perf check-budgets` (40), xtask tests (72), `cargo deny`, ide-nvim tests (26), `known-limitations --check`, `check-macos`, Windows clippy (`cargo xwin clippy`) for ide-git and ide-ui.
    - ide-ui clippy and tests in Docker: 246 passed, 2 ignored.
  - **Not done:**
    - No inline end-of-line blame: blame is the gutter column only (the editor has no end-of-line text yet).
    - Blame Line opens the commit view, not a popup.
    - Lines edited since the blame show "Not Committed Yet" until the next save.
    - Unstage Hunk at the cursor maps editor rows to the staged text approximately when staged and unstaged changes overlap.
    - The UI finds `git` once per run on `PATH` and the install locations; it does not skip `PATH` entries inside the project.
    - No ide-ui test spawns git; the git behaviour is tested in ide-git, the UI by unit tests and screenshots.
    - A push sets an upstream only when the repository has exactly one remote.
    - No commit graph or log tool window: Git Log is a picker of the last 500 commits.
  - **Open:**
    - The founder's macOS and Windows checks (steps in `docs/demo/README-macos.md` and `README-windows.md`).
  - **For the lead:**
    - Protected files to add, as proposed in ADR 0815: the `git.blame` budget in `perf/budgets.toml` and the `blame-10k` entry in `fixtures/manifest.toml`. No protected file was edited.
    - V-02's progress entry (and so the known-limitations page) still says 85 of LazyVim's 162 leader keys are skipped; it is now 74. That entry is V-02's record, so this branch leaves it.
    - B-08 also re-blesses `crates/ide-nvim/tests/data/lazyvim/coverage.golden`; this branch changes only git rows in it.

## 2026-12-23 — Lead: C-09b merged

- **C-09b merged** (ADRs 0810–0817, 0820–0827): git writes.
  - Stage and unstage files, hunks and lines; discard; commit and amend.
  - A blame gutter, branches with ahead/behind, and Git Log/File History.
  - Fetch, pull and push run in a terminal tab.
  - In untrusted folders, hooks and repository programs are neutralised.
- **Merge with B-08:** B-08 moved editor rendering into `editor/split.rs::render_group`, so the blame column is now attached to the focused group's editor there. Mirrors in other groups show no blame column (a known gap).
- **Neovim goldens re-blessed** on the merged code. LazyVim coverage is 97 of 162 (59.9 %): 71 from V-02, plus 15 from B-08 and 11 from C-09b.
- **Applied from ADR 0815:** the `git.blame` budget (p95 ≤ 300 ms), unchanged, with `blame-10k` in the manifest as a `harness` fixture. There are now 43 budgets.
- Checks on the merged tree:
  - fmt, check-budgets, xtask, check-hot, known-limitations, deny, ide-git, ide-nvim, check-macos;
  - Windows xwin clippy for ide-git and ide-ui;
  - ide-ui clippy and tests in Docker: 258 passed, 2 ignored.

## 2026-12-23 — C-22 done on Linux (ADRs 0830–0842)

- **C-22 done on Linux** (ADRs 0830–0842; README "Credo and Dialyzer (C-22)" check steps 1–11 on macOS and Windows; screenshots `docs/demo/img/c22-*.png` in both themes). Credo and Dialyzer results in Problems and the editor.
  - **Detection** (ADR 0830): from the application model only. Credo or Dialyzer is offered when `credo` / `dialyxir` is a dependency of the root, the single app, or an umbrella child (then it runs in that child's directory).
  - **Credo** (ADRs 0832, 0834):
    - `mix credo --format json --mute-exit-status [files]`, so `.credo.exs` (and its `strict:`) applies as on the command line.
    - It runs on save of the saved files: 300 ms debounce, coalesced, the whole project above 64 files. While a test run is queued or running, the run waits; a test run requested during a save run cancels it and re-checks its files afterwards.
    - It also runs on demand (Run Credo, the Problems toolbar). `credo.on_save` is on by default (Toggle Credo on Save).
  - **Dialyzer** (ADR 0833):
    - `mix dialyzer --format dialyxir --ignore-exit-status`, on demand.
    - Dialyxir's own PLT cache (`plt_core_path` / `plt_local_path`) is used, shared with the terminal.
    - Progress is parsed from its step lines: "Building PLT 2 of 3 · Elixir · 271 modules", then "PLT up to date (cached)" on later runs.
    - The note that success typings are not proofs is in an info row above the list, in the details pane and in the popover.
  - **Job queue** (ADRs 0831, 0832):
    - Runs go through C-05 as `Origin::User` jobs in the dependency's `MIX_ENV` (dev, so never in the test lane), with the probe's build path.
    - On-demand runs are listed in the RUN dock; save runs only when they fail. All of them can be cancelled.
    - The queue can now keep stdout and stderr apart (`separate_streams`, `JobHandle::stream_output`): Credo's JSON is on stdout, Dialyzer's warnings on stderr.
  - **Problems** (ADRs 0837, 0839):
    - One set per (file, producer): a Credo result never erases Expert's or Dialyzer's.
    - Source chips with counts, and a Credo Filter menu (checkable categories and priorities with counts).
    - Run and Cancel with live status for each tool.
    - A details pane: message, the first fix with its key, the check's documentation and a HexDocs link.
    - The status bar shows a running or failed run (ADR 0840).
  - **Editor** (ADR 0838):
    - Issues carry byte offsets in the file on disk. Each tab remembers its disk version, and the issues are moved through the edits made since, so a result that lands after more typing stays on its code.
    - Issues of closed files are shown when the file opens.
    - The popover names the check, category and priority, and quotes the check's explanation.
  - **Explanations** (ADR 0835) are read at runtime from the installed packages' own docs (`Code.fetch_docs` on the `ebin`, through `ide_hex::docs`), once per folder after the first issue:
    - Credo: the `## Explanation` section. 115 modules in 0.34–0.99 s.
    - Dialyxir: the warning module (34 modules in 0.23–0.62 s).
    - Links are versioned from the `.app` file.
  - **Disable for this line** (ADR 0836): `# credo:disable-for-next-line Check` (or `previous-line`, bare or named, as the project's existing comments do), as an N-01 `Fix`.
    - Alt+Enter (⌥↩) applies it, as does the details pane's button.
    - The tool's fixes come first, so O-02 can append its own to `Issue::fixes`.
  - **For O-02 and N-01's open item:**
    - `Problem.lint` carries the issue and its fixes.
    - The details pane is where an Expert entry's explanation can go (`ide_mix::explain::explain`, on selection; ADR 0837).
  - **Acceptance:**
    - **Fixture** (ADR 0841): `crates/ide-mix/tests/data/lint_demo`, with one Credo issue (`Warning.IoInspect`, `lib/lint_demo.ex:14:8`) and one Dialyzer warning (`invalid_contract`, `lib/lint_demo/prices.ex:11`). Its lock is resolved offline from the local Hex cache; hex.pm was never contacted.
    - **Gated tests** (`crates/ide-mix/tests/lint.rs`, 4 tests): pass on Elixir 1.19.7 / OTP 28 and 1.20.5 / OTP 29. They cover both entries at their locations, the fix-and-save clear, the installed check docs, the cached second Dialyzer run, nothing in an untrusted folder, and a cancelled run stopping.
    - **In the app** (driven under Xvfb on the same fixture):
      - both entries at [14:8] and [11:3];
      - deleting the `IO.inspect` line and saving cleared Credo's entry;
      - in an untrusted folder the Run buttons are disabled, and neither Run Credo nor a save started a run (no `lint:` line in the log).
  - **Measured:**
    - **Credo saved-file run:** submit to parsed result 0.54 s (1.19.7, quiet machine) and 1.36–2.02 s at load 30–40. Credo project run: 0.5–1.9 s. The first run after `deps.get` compiles Credo: 3.5–3.8 s, and 13 s at load 40.
    - **Dialyzer:**
      - First run with the PLT build: 64 s (1.19.7), 61 s in the app (PLT 55 s), and 126–220 s at load 14–40.
      - Cached: 2.0–4.8 s.
      - Cancel: 0.09–1.1 s.
    - **On the UI thread:**
      - The save handler does one set insert and arms one timer.
      - Parsing, file reads and placing the issues on their lines run on the background executor.
      - A result's apply (`set_lint`) and the 250 ms progress tick are the only UI work: see the `lint: … ms on the UI thread to apply` log line.
      - Nothing is added to the keystroke path.
  - **Tests:** workspace without ide-ui 1002 passed, 120 ignored; ide-ui 256 passed, 2 ignored (main 247 + 2); xtask 72 passed; the 4 gated lint tests pass on 1.19.7 / OTP 28 and 1.20.5 / OTP 29.
  - **Checks:** fmt; clippy `-D warnings` (workspace without ide-ui on the host, ide-ui in Docker, ide-mix and ide-ui for Windows with xwin); `check-hot`; `perf check-budgets` (40 budgets, valid); `cargo deny check`; `known-limitations --check`; `check-macos`. All pass.
  - **Not done:**
    - Dialyzer on save (on demand only, as specified).
    - A UI override of Credo's `strict:` (`.credo.exs` decides).
    - Disable for several lines or for the file.
    - Persisted Problems filters.
    - An IDE perf scenario for Credo on save (`perf/*.toml` is lead-only).
  - **Open:**
    - The founder's macOS and Windows check of the Problems panel, the popover and PLT progress.
    - A save during a run can leave the next result's positions one save behind until the coalesced follow-up run lands.
    - A diagnostic popover stays open when the pointer leaves the editor straight from a squiggle (gpui-kit closes it on the next move over the text). This is not new: N-01's explained popovers do the same.
  - **For the lead:** the `fixtures/manifest.toml` entry for `lint-demo` is in ADR 0841.

## 2026-12-23 — Lead: C-22 merged

- **C-22 merged** (ADRs 0830–0842): Credo on save and on demand, and Dialyzer on demand with PLT progress, in Problems and the editor. Problems is kept per producer, "Disable for this line" is an N-01 `Fix`, and the check docs are read from the installed packages.
- Applied ADR 0841's `lint-demo` fixture to `fixtures/manifest.toml`, rewritten in the manifest's schema.
- The C-22 screenshots lack the default gpui-kit icons everywhere, toolbar and file tree included: the agent's screenshot environment was missing them. The icons C-22 uses are the same defaults used across the app. Re-shoot the screenshots in the hardening window.
- Checks on the merged tree:
  - fmt, check-budgets (43), xtask (73), check-hot, known-limitations, deny, ide-mix tests, check-macos;
  - Windows xwin clippy for ide-mix and ide-ui;
  - ide-ui clippy and tests in Docker: 267 passed, 2 ignored.

## 2026-12-23 — DBG-06 done on Linux (ADRs 0870–0881)

- **DBG-06 done on Linux** (ADRs 0870–0881; screenshots `docs/demo/img/dbg06-{pipeline,clause-head,one-line-fn}-{dark,light}.png`). Every construct a user puts a breakpoint on is breakable, and stepping a pipeline shows each stage's value.
  - **Helper** (ADRs 0870–0877): a new module, `iridis_dbg_lines`, rewrites the debug copy's Erlang forms between the analysis and `sys_coverage` (Elixir code only; the user's source and `_build` are never touched). It only moves annotations and binds new temporaries, so evaluation order is unchanged; a function whose rewrite fails keeps its forms.
    - **Pipeline stages** (ADR 0871): each stage of a multi-line pipeline is bound to a temporary from a per-function pool (`_iridis@p1`…`p64`, no atom made at run time), so each stage stops on its own line and its value stays readable for the rest of the frame.
    - **Clause heads** (ADR 0872): `case`/`cond`/`with … else` heads, and `if`/`else` branches, get a marker on the head's line, so a breakpoint on `r when r == 1 ->` stops there with `r` bound.
    - **Literal bodies** (ADR 0873): a body that is a literal (`:fizz`, `{:ok, x}`) has no line in Elixir's forms; its position comes from the source file (parsed only when such a body exists, ≤ 4 MiB).
    - **Pairs, lists, conditions, elements** (ADR 0874): a pair or list as the last expression moves to its first element's line; a comprehension's filter, an `if` condition and `case` subjects on their own lines are breakable; `x =` then `case` on the next line no longer stops twice.
    - **Generated lines** (ADR 0876): a breakpoint on a line a macro generated (`use Phoenix.Controller` on line 2) carries `generated: {macro, line}`; the gutter tooltip names the macro.
    - **Line table** (ADR 0875): `iridis_dbg_table:lines/2` and the agent's `{lines, M}` request give each breakable line its kind (`line`, `stage`, `clause`, `body`, `branch`, `condition`); used by the snapshot test. No new helper method, event or capability bit; the feature list gains `pipeline_stages`.
    - `iridis_helper.erl`'s boot list gains `iridis_dbg_lines` (one word, outside the `iridis_dbg*` modules), and `ide-runtime`'s `launch.rs` ships 21 beams.
  - **Wire and host** (ADRs 0878, 0879): stage values are frame variables `|>1`…`|>N` with `pipe: {stage, stages, line, head, label}`, after the real variables, masked like them, never in an evaluation's binding. `ide-debug` decodes them into `Var.stage` and breakpoints' `generated` into `Breakpoint.generated`. The table's `max_line` no longer counts an annotation as a line (ADR 0879).
  - **GUI** (ADR 0880): each finished stage shows `→ value` at the end of its line; the Variables panel lists stage rows (`|> Enum.filter :153 = [3, 9, 15]`, a rule above each pipeline, a tooltip); the breakpoint tooltip names the generating macro. **Found by the screenshots and fixed:** a stop landed on the viewport's bottom edge with the stage lines after it hidden; `Editors::goto_line` now centres a jump target unless it is already three rows inside the view.
  - **Acceptance** (`crates/ide-debug/tests/lines_elixir.rs`, gated, Elixir 1.20.5 on OTP 29.2):
    - the phoenix fixture's suite (9 tests) passes with all 28 project modules instrumented, none failed, no new warning (compared with and without the line pass);
    - stepping `Shop.Stepping.Lines.stages/1` stops on 152, 153, 154, 155, 157 and shows 1, 2, 3, then 4 stage values (`[3, 6, 9, 12, 15]`, `[3, 9, 15]`, `["3", "9", "15"]`, `"3,9,15"`);
    - the variables module's breakable-line table (`Shop.Stepping.Vars`, `Shop.Stepping.Lines`) matches its snapshot; clause heads, an `else` branch, a one-line `fn` and a comprehension body stop with their values; the controller's line 2 is `generated` by `Phoenix.Controller.Pipeline`.
    - Elixir 1.19.7: its forms for these constructs are the same as 1.20.5's, and its line tables for both modules are identical (lab, 1.19.7 on OTP 29.2, outside the support window). On its supported cell (OTP 28) the debugger suites skip: the engine needs OTP 29.
    - Semantics lab (every construct, 28 wrapped expressions, 15 stages, 14 heads, 7 literal bodies): same results and 0 warnings with and without the pass on 1.20.5 and 1.19.7 on OTP 29.2 and 28.5; the pass alone on 1.19.7 and 1.18.4 on OTP 27.3 (OTP 27 has no `sys_coverage:beam_debug_info/1`, so no debug copy there).
  - **Perf** (ADR 0881): `debug.instrument` paired against main (6 alternating runs of 55 samples, load 11–23): median p50 10.9 vs 11.7 ms, p95 50.5 vs 51.2 ms; paired differences p50 −1.0, p95 +0.2 ms. The pass alone: 0.17–0.9 ms per fixture module, 3.4 ms for `CoreComponents` (whose compile is 88 ms). No budget change.
  - **Checks:**
    - Passed: fmt, workspace clippy and tests without ide-ui (1,041 passed, 119 ignored), `check-hot`, `perf check-budgets` (43), xtask tests (73), `cargo deny`, `known-limitations --check`, `helper --check` (OTP 27), `check-macos`, Windows clippy (`cargo xwin clippy`) for ide-debug and ide-ui.
    - ide-ui clippy and tests in Docker: 260 passed, 2 ignored.
    - Gated ide-debug suites on Elixir 1.20.5 / OTP 29.2: `lines_elixir` 2, `beam_elixir` 2, `values_elixir` 4, `stepping_elixir` 1, `session_elixir` 3, `test_run_elixir` 3, all passing. The first `session_elixir` run failed: a step into `Shop.Catalog.list_products/0` now stops first on line 27 (the first stage) rather than 28, as the pass intends, so the test's `CATALOG_FIRST` is now 27. Its rerun passed, budgets included.
    - The same suites on Elixir 1.19.7 / OTP 28.5 pass by skipping (the engine needs OTP 29).
    - Expectations changed by the new lines (each checked against the source): `stepping_elixir` stops on a `case` or `cond` on the line after its `kind =` rather than on the `=` line, on the pair a `rescue` returns (69), and steps into a pipeline's stages in order (154, then 155); `values_elixir`'s comprehension breakpoint stops on its body (89, `i = 1`, `j = 10`) rather than moving to 92.
  - **Not landed:**
    - `receive … after` and `try … after` literal bodies are not indexed (ADR 0873).
    - Not a stage: an operator stage (`|> Kernel.+(1)` compiles to `+`), a stage whose input is a literal with no position, and stages of a one-line pipeline, which share one stop (their values are still recorded; the line shows the last).
    - A pipeline headed by a literal (`__MODULE__ |> …`) has no stage-0 value.
    - A function past 64 temporaries keeps its remaining pipelines nested (lines as compiled, no stage values).
    - Code a macro quoted with `location: :keep` keeps its own file and lines and is not rewritten (ADR 0876).
    - The line table (`{lines, M}`) is an agent request only, with no wire method; the UI does not mark breakable lines in the gutter.
    - At 1440×900 the Variables panel shows the first two stage rows without scrolling.
  - **Open:**
    - The founder's macOS and Windows checks (steps in `docs/demo/README-macos.md` and `README-windows.md`, "Debugger: line fidelity (DBG-06)").
    - The call stack shows compiler names such as `-map/2-lists^map/1-1-` as they are (DBG-10's rule, ADR 0553); an Elixir name would read better.
  - **For the lead:**
    - No protected file was edited and none needs to be: `debug.instrument` holds (ADR 0881).
    - `iridis_helper.erl` gains one word (`iridis_dbg_lines` in `modules()`), the only change outside the `iridis_dbg*` modules in `helper/`.
    - `goto_line` now centres every jump (stops, frames, definitions, perf-edit's mid-file jump), not only debugger stops.

## 2026-12-23 — Lead: DBG-06 merged

- **DBG-06 merged** (ADRs 0870–0881): a debug-copy-only forms pass (`iridis_dbg_lines`) makes the debugger stop on each pipeline stage, keeping the stage values, and on clause heads, `else` branches, literal bodies and comprehension filters and bodies. Breakpoints on macro-generated lines name their macro. No protected file changed, and `debug.instrument` holds (ADR 0881).
- Accepted as is: `goto_line` now centres every jump whose target is fewer than three rows inside the view (ADR 0880), and `iridis_helper.erl` gains `iridis_dbg_lines` in `modules()`.
- Elixir 1.19.7 is covered by the semantics lab only: the gated suites need OTP 29, and 1.19 is supported only up to OTP 28.
- Checks on the merged tree:
  - fmt, check-budgets (43), xtask (73), check-hot, known-limitations (regenerated), deny, `helper --check`, check-macos;
  - ide-debug and ide-runtime clippy and tests;
  - gated ide-debug suites in release on Elixir 1.20.5 / OTP 29: lines 2, beam 2, values 4, stepping 1, session 3, test_run 3;
  - ide-ui clippy and tests in Docker: 269 passed, 2 ignored.
- Next: DBG-09 (debug the running app), now that DBG-06 is in.

## 2026-12-23 — C-23 done on Linux (ADRs 0890–0909)

- **C-23 done on Linux** (ADRs 0890–0909; README "Phoenix routes, HEEx and Ecto (C-23)" check steps 1–10 on macOS and Windows; screenshots `docs/demo/img/c23-*.png`). Phoenix routes, HEEx navigation and checks, Ecto schemas and migrations.
  - **Framework facts** (ADRs 0890, 0891): `ide_index::framework`, the first framework adapter, shaped for FW-01.
    - Activation by `mix.lock` package (`phoenix`, `phoenix_live_view`, `ecto`, `ecto_sql`).
    - A pass separate from the cold index: walk the project, prefilter files by byte markers, run tree-sitter rules on the few that match, reuse unchanged files by size and mtime, and use up to 4 threads past 64 files. It also reads `Phoenix.Component` from `deps/`.
    - Built off the UI thread after the first index publish and after relevant saves (150 ms debounce), then swapped in as one `Arc` (ADR 0904).
    - Static, so routes, HEEx navigation and the schema browser work in an untrusted folder.
  - **Routes** (ADRs 0892, 0899, 0905):
    - The rules mirror Phoenix's macros:
      - `scope` (path, alias and keyword forms, `alias: false`, `host:`) and `pipe_through`;
      - verbs and `match`;
      - `resources` (only/except, singleton, param, nesting with `:<name>_id`, Phoenix's action order);
      - `live`, `live_session`, `forward`, aliases and endpoint sockets;
      - `Mix.env()`, `config_env()` and `compile_env` conditions evaluated for dev, and `for` over literal lists.
    - An unknown route-like macro (`live_dashboard`) is kept as a "Library macro" row, and `mix phx.routes` lists its expansion under it.
    - Check with `mix phx.routes` compares the two row by row. Dev-excluded rows and macro expansions count as agreement.
    - Rows go to the action (`action/2` from the workspace index), a LiveView's `mount` or a plug's `call`. Find Uses lists the `~p` uses in REFERENCES.
  - **`~p`** (ADR 0896): a byte scan of every source and template, matched by segments (literal over parameter). F12 on a `~p` path opens its route.
  - **HEEx** (ADRs 0893, 0894, 0897):
    - **Definition:** F12 on `<.component>`, `<Mod.component>`, an attribute or a slot opens its `def`, `attr` or `slot`.
    - **Resolution** follows the module's own components, its imports and what `use` injects (quotes followed through `unquote`), and aliases. It includes `Phoenix.Component`'s own `attr.(…)` declarations.
    - **Completion:** components after `<.`, attributes (required first, with type, default and `:global` includes) and slots after `<:`. It is answered before Expert, which does not resolve function components. It opens on `.`, `:` and space only, so ordinary keystrokes do no new work.
    - **Checks:** Phoenix's own rules and messages (undefined attribute, missing required attribute or slot, undefined slot, global given directly; slot attributes). They run on the background executor when typing pauses, when a tab opens and when the facts change, and land in Problems as **Phoenix**.
  - **Ecto** (ADRs 0895, 0898, 0900, 0901, 0906):
    - **Schemas:** fields, with implied foreign keys (`@foreign_key_type`) and timestamps marked; associations, embeds, changesets and the migrations that touch the table.
    - **Migrations:**
      - Rows come from the files (version, name, tables and operations), with state from `mix ecto.migrations`: up, down, no file or unknown.
      - Failures are reported in plain words (database unreachable or missing, credentials, no repo).
      - Migrate and Roll Back One each open a dialog first. It shows the folder, the exact command (`MIX_ENV=dev mix ecto.rollback --step 1`), which migrations it touches, and a warning for rollback. The status is read again after a run.
      - New Migration opens the C-17 generator dialog.
    - All Mix runs are user jobs in the queue, started by a user action, listed in the RUN dock, and never run untrusted. The one automatic run is a single Status when Migrations first opens in a trusted folder.
  - **UI** (ADRs 0902, 0903):
    - One Phoenix view in the editor area with Routes, Schemas and Migrations tabs.
    - Uniform-list tables, a filter (⌘F / Ctrl+F), detail strips and empty states that say why.
    - A Restricted Mode banner with Trust Folder….
    - Seven palette commands.
    - New icons: Database, Route, Table.
  - **Acceptance** (gated `crates/ide-mix/tests/phoenix_ecto.rs`, ADR 0907): on `fixtures/phoenix` plus the C-23 overlay (`crates/ide-index/tests/framework/overlay`) and a file of bad calls, packages from the local Hex cache (`HEX_OFFLINE=1`; hex.pm never contacted), and Postgres in a throwaway `c23-pg` container on a non-default port:
    - The compiler's Phoenix component warnings equal the static checks as a set.
    - `mix phx.routes` agrees: 28 matched, 1 not in dev.
    - `mix ecto.migrations` gives `[up, up, down]` with the static versions. Roll Back One gives `[up, down, down]`, and Migrate gives all up.
    - Passed on Elixir 1.20.5 / OTP 29.2 (21.6 s) and 1.19.7 / OTP 28.5 (22.8 s).
    - In the app (Xvfb): 28 routes matched in the view, schema detail, migration status, the rollback confirmation, HEEx completion and Problems; screenshots in both themes.
  - **Icons in screenshots** (ADR 0908): C-22's missing default icons came from the environment. Debug builds read gpui-kit-assets' icons at run time from `$CARGO_MANIFEST_DIR/assets` (rust-embed without `debug-embed`), which is `/cargo/registry/...` when built in the Docker build image. The run container did not mount the registry there. Mounting `$HOME/.cargo:/cargo:ro` fixes it, and release builds are unaffected. The C-23 screenshots show every icon.
  - **Measured:**
    - **Framework build** (release `framework_report`, 20 runs, load 2.6):
      - phoenix-with-deps (1,186 files, 333 parsed, 408 routes, 512 components, 233 migrations): cold median 39.5 ms, unchanged rebuild 4.0 ms.
      - fixtures/phoenix: cold 1.54 ms, unchanged 0.16 ms.
      - In the app (debug) on the experiment project: 11–20 ms for 40 files, 17 parsed.
    - **Index budgets, paired main (bbc8798) vs branch runs.** The index code is unchanged; `ide-index` only gains the `framework` module.
      - `index.cold` (fresh `index_workspace`, 24 pairs): median 14.65 ms vs 14.75 ms, paired difference +0.12 ms.
      - `index.open_cached` (24 pairs): 7.29 ms vs 7.34 ms (+0.10 ms; budget p95 ≤ 10 ms).
      - `index.reparse` p95 (parse-3k):
        - at load 2.6–3.7, 4 pairs: main 0.100–0.119 ms, branch 0.106–0.114 ms (median difference +0.003 ms);
        - at load 7–16, 7 pairs: main 0.102–0.191 ms, branch 0.108–0.224 ms;
        - budget 2 ms.
      - All within noise and far inside their budgets.
    - **Keystroke path:** nothing new on ordinary keys. `.`, `:` and space look back at most 512 bytes for a HEEx tag. Definition and completion inside HEEx are lookups. The checks run on the background executor.
  - **Tests:**
    - Workspace without ide-ui: 1073 passed, 122 ignored. This includes the new `framework_rules` (8) and `phoenix_static` (5).
    - ide-ui: 271 passed, 2 ignored (main 267 + 2).
    - xtask: 73 passed.
    - Gated `phoenix_ecto` passes on 1.19.7 and 1.20.5.
  - **Checks:** all pass.
    - fmt.
    - clippy `-D warnings`: the workspace without ide-ui on the host, ide-ui in Docker, and ide-index, ide-mix and ide-ui for Windows with xwin.
    - `check-hot`, `perf check-budgets` (43 budgets, valid), `cargo deny check`, `known-limitations --check` and `check-macos`.
  - **Not landed** (ADR 0909):
    - The O-01 request-entry link from a route row.
    - HEEx checks for files that are not open.
    - Per-router and per-repo Mix commands: the first router and the first repo are used.
    - `ecto.rollback --to`/`--all` and `migrate --step`.
    - Routes from unsaved edits: the facts are read after save.
    - Hover for attr docs.
    - Components from dependencies other than LiveView.
  - **Open:**
    - The founder's macOS and Windows check (steps 1–10).
    - Only the generated Phoenix layouts have been tested. Routers that build routes with their own macros show "Library macro" rows until Check with `mix phx.routes` runs.
  - **For the lead:**
    - The proposed `framework.build` and `framework.rebuild` budgets are in ADR 0907. They need a producer step before they can go into `perf/budgets.toml`.
    - No `fixtures/manifest.toml` change is needed.
    - Re-shoot the C-22 screenshots with `$HOME/.cargo:/cargo:ro` mounted in the run container (ADR 0908).

## 2026-12-23 — Lead: C-23 merged

- **C-23 merged** (ADRs 0890–0909): a Phoenix view in the editor area with Routes, Schemas and Migrations tabs. Phoenix and Ecto facts are built off the UI thread after the index publishes. F12 and completion work for HEEx components, attributes and slots, and `~p` paths go to their routes. Phoenix's component checks show in Problems. Migrate and Roll Back One are confirmed Mix jobs that never run in an untrusted folder.
- Not applied yet: ADR 0907's proposed `framework.build` (p95 ≤ 100 ms) and `framework.rebuild` (p95 ≤ 10 ms) budgets on `phoenix-with-deps`, because no perf step produces them. Hardening window: add the producer step, then the budgets and the manifest's budgets list. The agent measured 39.5 ms cold and 4.0 ms unchanged.
- The C-22 screenshot icons: debug builds read gpui-kit-assets' default icons at run time from the cargo registry path fixed at compile time (`/cargo/registry/...` in the build image). C-22's run container did not mount it. Re-shoot C-22 with `$HOME/.cargo:/cargo:ro` mounted or from a release build. Release builds embed the icons and are not affected.
- Checks on the merged tree:
  - fmt, check-budgets (43), xtask (73), check-hot, known-limitations (regenerated), deny, check-macos;
  - ide-index and ide-mix clippy and tests (302 passed);
  - ide-ui clippy and tests in Docker: 273 passed, 2 ignored.
  - The gated `phoenix_ecto` suite was not rerun here, because it needs a Postgres container. The agent passed it on 1.19.7 / OTP 28.5 and 1.20.5 / OTP 29.2, and the only change merged under it since (DBG-06) touches neither ide-index nor ide-mix.

## 2026-12-23 — O-02: actionable errors (implementing agent)

- **O-02 done on Linux** (ADRs 0850–0867), on branch `ticket/o-02-actionable-errors`. It is awaiting the lead's review and the founder's macOS and Windows check.
  - **`ide-suspect`** (new, pure, no GPUI; ADRs 0850, 0852):
    - Suspects and fixes from evidence only. Each carries a label: **certain** (the compiler or runtime said so) or **likely**, with why.
    - A lexical block scanner (ADR 0853) finds a missing `end`, an extra `end` and an unclosed bracket (ADR 0854).
    - Compiler hints become fixes (ADR 0855): did you mean, unused variable → `_`, unused alias or import → remove, deprecated → the stated replacement, an undefined module the index has → `alias`, and a missing dependency → Add Dependency or Mix: Get Dependencies.
    - Runtime errors (ADR 0856): the top project frame is the suspect.
      - FunctionClauseError: each clause against the arguments, with a stub clause or the clauses to look at.
      - MatchError, CaseClauseError and WithClauseError: the value against the pattern, a new clause, or the `{:error, _}` → `case` rewrite.
      - KeyError: the nearest key.
      - UndefinedFunctionError: the arities that exist, Make Public.
      - Protocol.UndefinedError for nil: `x || default`.
      - Ecto: NoResultsError → `get` with a nil branch; a missing table → Run Pending Migrations; connection refused → a reachability probe and Show Repo Config.
    - Test failures (ADR 0859): the suspect is the first project frame below the test. "Use Actual Value as Expected" shows the diff first.
  - **Clause comparison** (ADRs 0857, 0858):
    - Elixir's own blame comes first. Iridis's ExUnit formatter now keeps the `-…-` marks of `:blame_diff`.
    - When blame has no marks (colours in a terminal), or there is no blame (Logger), the helper's **CLAUSE_MATCH (0x0400, capability bit 10)** compares the clauses purely:
      - it reads the debug info, parses the arguments without creating atoms, and evaluates guard BIFs only;
      - each argument is capped at 16 KiB, and a request at 32 arguments and 20,000 nodes;
      - the heap is capped at 4 M words, with a 3 s deadline;
      - it loads and runs no app code.
    - Events 0x0500–0x050F stay reserved and unused.
  - **UI** (ADRs 0861–0863, 0865):
    - **Go to Suspect** (F4, and a button) on output entries, crash cards, the RUN dock, TEST RESULTS, the Problems details pane, the terminal, the IEx console and the failed-recompile banner. It opens the line and a card: where, how sure and why, the clauses with the failing argument or guard highlighted, value against pattern, notes, fixes, and N-01's plain words.
    - **Ctrl+. (⌘.)** lists quick fixes first (Iridis's, N-01's and Expert's typed code actions with the published diagnostics as context; ADR 0860), then refactorings, then Expert's other actions.
    - Every edit fix opens C-19's preview with N-01's "why it works". It applies as one edit per buffer (one undo step) and never applies by itself.
    - The console shows a **"Recompile failed: lib/…:9, missing `end` (likely after line 6)"** banner, with "The app keeps running its old code until a compile succeeds.", Go to Suspect and Fix….
    - Untrusted folders get explanations and compiler-hint fixes. Mix commands are disabled with the reason, and the helper is never asked.
  - **N-01's open item:** Problems shows N-01's explanation for Expert's diagnostics (ADR 0866).
  - **Acceptance:**
    - **Corpus** (ADR 0864): 33 cases (24 on `fixtures/library`, 9 on `fixtures/phoenix`), each recorded on Elixir 1.19.7 and 1.20.5, redacted.
      - Certain suspects: 50/50 right.
      - Likely suspects: 16/16 right, no misses. This is in-sample: the same agent wrote the cases and the heuristics.
      - Every expected fix is offered, and apply then undo gives the original bytes (66/66).
      - **22/22 library fixes**, applied with Elixir 1.20.5, compile with `--warnings-as-errors` or make the failing test pass.
    - **In the app** (Xvfb, both themes, `docs/demo/img/o02-*.png`):
      - the Ctrl+. list puts "Rename to _discount · certain · compiler" first, then Expert's quick fix, then the refactorings;
      - a FunctionClauseError from TEST RESULTS shows both `subtract/2` clauses, "the guard is false", with the guard highlighted (including a `when` on the head's second line);
      - `mix compile` in a TERMINAL tab, then F4, gives the missing-`end` card, the preview and Apply; one Ctrl+Z restores the file;
      - a failed IEx recompile shows the banner, and Go to Suspect opens the card.
    - The clause match runs no app code (ADR 0858; the gated `live_elixir` test checks that a module the app hasn't loaded is answered "not loaded" rather than loaded, and that 100 calls with 300 fresh names create no atoms).
  - **Perf** (ADR 0866, `docs/perf/o-02-actionable-errors.md`):
    - One analysis takes 0.7–19.9 ms on a worker. CLAUSE_MATCH takes about 2.4 ms. The Ctrl+. list appeared after 17.2 ms including Expert.
    - **`edit.input` is unchanged:** 8 order-swapped paired release runs of main bbc8798 and the branch. Work p95 median 6.07 vs 6.12 ms, 0.36 vs 0.37 frames, 0 lost frames, the same text hash.
    - Nothing runs per keystroke.
  - **Tests:**
    - workspace without ide-ui: 1085 passed, 123 ignored;
    - ide-ui (Docker): 275 passed, 2 ignored (main 267 + 2);
    - ide-suspect: 29 unit tests plus the corpus;
    - xtask: 73.
  - **Gated tests:**
    - ide-suspect `fixes_compile_or_pass` (22 fixes);
    - ide-exunit `elixir` 7/7 on 1.19.7 / OTP 28 and on 1.20.5 / OTP 29 (after the formatter change).
    - Earlier on the branch, with ide-runtime and ide-lsp unchanged since: ide-runtime `live_elixir` and `helper_elixir`, and ide-lsp's Expert quick-fix test.
  - **Checks:** all pass.
    - fmt;
    - clippy `-D warnings`: the workspace without ide-ui on the host, ide-ui in Docker, ide-ui for Windows with xwin;
    - `check-hot`; `perf check-budgets` (43, valid); `cargo deny check`; `known-limitations` (regenerated); `helper --check`; `check-macos`.
  - **Not landed** (ADR 0867):
    - a missing-LiveView-assign fix for KeyError;
    - a guard or nil clause for Protocol.UndefinedError (`x || default` is offered);
    - an end-to-end Ecto test against a database (unit-tested on recorded text);
    - reading colour-only blame marks in a terminal (the helper is asked instead);
    - a banner for recompiles typed in a TERMINAL tab's own IEx (F4 still finds them);
    - running Expert's command-only code actions;
    - an inline popover anchored at the line (the card sits at the editor's top right);
    - a GUI test of F4 with Vim mode on.
  - **Open:**
    - The founder's macOS and Windows check (`README-macos.md` and `README-windows.md`, "Actionable errors").
    - The likely-suspect accuracy on real alpha errors: add the cases the alpha meets.
  - **No protected-file changes are proposed.**

## 2026-12-23 — Lead: O-02 merged

- **O-02 merged** (ADRs 0850–0867): Go to Suspect (F4) from output entries, crash cards, the RUN dock, TEST RESULTS, Problems, TERMINAL, IEx and the "Recompile failed" banner. It opens the line and a card that says how sure it is, and why. Fixes are previewed and applied as one undo step. Ctrl+. (⌘.) lists quick fixes first. The new crate `ide-suspect` has no GPUI. The helper's CLAUSE_MATCH (0x0400, capability bit 10) compares clauses without running app code.
- Merge fixes:
  - `ide-runtime`'s `BEAMS` now has 22 entries (DBG-06 and O-02 each added one), and the helper beams were rebuilt from the merged sources.
  - `assets.rs` lists both C-23's and O-02's icons.
  - The `Aux::Phoenix` and `Aux::FixPreview` arms are both kept.
- The accuracy figures are in-sample: certain 50/50, likely 16/16. Add the cases alpha testers hit to `crates/ide-suspect/tests/corpus`.
- O-02's screenshots also lack the default gpui-kit icons (same cause as C-22, ADR 0908). Hardening batch A re-shoots C-22; re-shoot O-02 the same way.
- Checks on the merged tree:
  - fmt, check-budgets (43), xtask (73), check-hot, known-limitations (regenerated), deny, `helper --check`, check-macos;
  - workspace clippy, and tests without ide-ui: 1107 passed, 0 failed, 126 ignored;
  - ide-ui clippy and tests in Docker: 281 passed, 2 ignored;
  - Windows xwin clippy for ide-suspect, ide-runtime and ide-ui.
- Gated suites, release build, Elixir 1.20.5 / OTP 29:
  - ide-runtime: live_elixir 4, helper_elixir 13;
  - ide-debug: lines_elixir 2, beam_elixir 2;
  - ide-exunit: elixir 7;
  - ide-suspect: corpus fixes 1 (22 of 22 fixes compile or pass).

## 2026-12-23 — DBG-09 done on Linux (ADRs 0910–0920)

- **DBG-09 done on Linux** (ADRs 0910–0920; screenshots `docs/demo/img/dbg09-{console-debug,attach,stop-after-reload,restart}-{dark,light}.png`). The app you started with Run is debuggable as it runs: Debug attaches to the same VM with no restart, and a Phoenix reload keeps the breakpoints armed.
  - **Launch flags** (ADRs 0910, 0911, 0917): Run, Run in IEx and run configurations that boot the app (`mix phx.server`, `mix run --no-halt`, `iex -S mix`) start with `+D` on OTP 29+, behind the setting `debug.enable_on_launch` (default on; palette **Toggle Debugger on Launch**, applies from the next launch). Not Run Plain, test runs or compile/scratch VMs. `+D` goes in front of the effective `ERL_AFLAGS`, once; a `+D` the user already has in `ERL_AFLAGS`, `ERL_ZFLAGS` or `ELIXIR_ERL_OPTIONS` is kept. One pure module, `ide_runtime::helper::debug_launch`, is used by the runtime service, the terminal's run configurations and the gated suite. On OTP 27/28 nothing changes.
  - **Attach** (ADRs 0912, 0919): Run never attaches by itself. Debug (toolbar bug, F5 / ⌃⌘Y with nothing paused, the Console header's new **Debug** button, the Debug view's **Attach Debugger**) binds the run's DEBUG lane and arms the breakpoints in the running VM. A Run that is still starting is bound when its helper connects. A breakpoint set during an unattached Run hints once: "Breakpoint kept: Debug (F5) attaches to the running app, no restart".
  - **Restart with Debugging** (ADR 0913): when the VM cannot take the debugger, the Debug view says why (setting off, Run Plain, helper not connected, no engine; OTP < 29 shows the toolchain page) and restarts the same kind of run with `+D` (IEx stays IEx), keeping the breakpoints.
  - **Reloads** (ADRs 0914, 0915): an Elixir compiler tracer (`iridis_dbg_capture:trace/2`), installed in `Code`'s global tracers only while breakpoints exist, hands a watched module's `on_module` bytes to the agent, which instruments and loads them before the module runs. Elixir 1.20's Mix compile does not load modules at definition, so `iridis_dbg_compile:instrument_bin/4` instruments a module that is not loaded yet. The reload request itself stops. Compiles in another OS process are re-armed by MODULES_CHANGED and the 1 s tick, as before.
  - **Found by the screenshots and fixed** (ADR 0920): the startup settings reads (`format_init`, `lint_init`, and the new `debug_launch_init`) were pushed into `Workspace::tasks`, which `open_folder` clears right after; on a start with a folder, `format.on_save`, completion keys, editor toggles, Vim mode and `credo.on_save` from `settings.txt` were never applied. They are now detached.
  - **Acceptance** (`crates/ide-debug/tests/running_app_elixir.rs`, gated, Elixir 1.20.5 / OTP 29.2, release; ADR 0918):
    - `mix phx.server` in a fixture copy, launched as Run launches it (`ERL_AFLAGS` = `+D -kernel shell_history disabled` from the user's own value), serves requests unattached; the session attaches to the same OS pid in 0.5–1.1 ms; the breakpoint on `ProductController.index/2` line 7 is armed in 20–52 ms; a real `curl` stops there.
    - The controller is edited on disk; the next `curl` makes Phoenix's code reloader recompile it ("Compiling 1 file"), and that same request stops at line 7, still verified at its resolved line, 89–229 ms after it was sent; its response is the new code's. IEx `recompile()` through the helper (67–182 ms): the next request stops, same pid throughout.
    - Without `+D` (setting off on OTP 29, and the OTP 28.5 cell): the app runs, the helper offers no debugger, the session reports `Unavailable`.
    - In the GUI (Xvfb, both themes): Run, a breakpoint, Debug view "The App Is Running", Attach Debugger, `curl` stops; an edit plus a request stops in the new code; with the setting off, "The App Runs Without the Debugger" and Restart with Debugging, after which a `curl` stops.
  - **`debug.idle_overhead`** (ADR 0916): A = main's Run launch (helper, no `+D`), B = `+D` with the engine attached and registered, no breakpoint; both VMs at once, bursts A B B A; the metric is the median of the rounds' ratios (6 rounds, as `trace.overhead`, ADR 0645). Five runs on the shared host (load 4–40): **0.992, 0.939, 0.978, 1.020, 1.018 x-floor** (≤ 1.05). The first version took the ratio of the overall medians over 3 rounds; one stalled round decided it (1.122 from rounds 0.886, 1.647, 1.020 at load 7 → 40, and one more failed run in the first full gated pass), so it was changed. The host stalls (0.5–1.2 s medians on both sides) make it unable to resolve better than about ±5 %: `+D` with the engine attached is not measurably slower than the floor. Holds; no budget change.
  - **Helper:** changes only in `iridis_dbg.erl`, `iridis_dbg_capture.erl` and `iridis_dbg_compile.erl` (beams rebuilt with OTP 27). No new module, method, event or capability bit; no wire change (`docs/debug-protocol.md` describes the tracer).
  - **Checks** (merged with main ebc21fd first; helper beams rebuilt with OTP 27):
    - fmt; `perf check-budgets` (43, valid); xtask tests (73); `check-hot`; `known-limitations` (regenerated) and `--check`; `cargo deny check`; `helper --check`; `check-macos`.
    - Workspace clippy `-D warnings` and tests without ide-ui: 1,111 passed, 0 failed, 129 ignored. ide-ui clippy and tests in Docker: 284 passed, 2 ignored (main 281 + 3). Windows clippy (`cargo xwin clippy`) for ide-runtime, ide-debug and ide-ui.
    - Gated, Elixir 1.20.5 / OTP 29.2, release: ide-debug `running_app_elixir` 3, `lines_elixir` 2, `beam_elixir` 2, `values_elixir` 4, `stepping_elixir` 1, `session_elixir` 3, `test_run_elixir` 3; ide-runtime `live_elixir` 4. On the OTP 28.5 cell: `running_app_elixir` 3 (the no-`+D` path; the other two skip).
    - `test_run_elixir` failed once in the first full pass at load ~40 (a stop not seen in time; it took 116 s against 28 s) and passed on three reruns. To rule the new tracer out, the agent now leaves alone a module whose `on_module` bytes are the ones it is already instrumented from and whose copy is still loaded (a test module DBG-08's capture armed in the same compile).
  - **Not landed:**
    - Run configurations get `+D` but run in a terminal without the runtime helper, so Debug cannot attach to them yet (Debug a configuration starts it under the debugger, as before).
    - A compile in another OS process (a terminal `mix compile`, the IDE's compile job) is picked up by Phoenix's listener and loaded lazily: the first request(s) after it run uninstrumented until MODULES_CHANGED or the 1 s tick re-arms them, within a second.
    - A process paused in a module survives the first reload of that module, but a second reload while it is still paused (or still in the old code) ends it: Mix purges old code with `code:purge/1`. Resume before saving that module again.
    - Breakpoints follow edits made in Iridis only: a file changed outside it (another editor, a git checkout) keeps its breakpoints on their line numbers.
    - During a compile the breakpoint may show "not loaded" for up to a second before `on_module` re-arms it (gutter flicker).
    - Toggle Debugger on Launch is a palette toggle only; no settings page row.
  - **Open:**
    - The founder's macOS and Windows checks (steps in `docs/demo/README-macos.md` and `README-windows.md`, "Debug the running app (DBG-09)").
    - Re-measure the `debug.idle_overhead` budget on an unshared host in the hardening window.
  - **For the lead:**
    - No protected file was edited and none needs to be: `debug.idle_overhead` holds (ADR 0916). The test's statistic is now the median of the rounds' ratios, like `trace.overhead`; `perf/budgets.toml`'s comment for the budget still reads as before and needs no change.
    - Helper changes are only in `iridis_dbg.erl`, `iridis_dbg_capture.erl` and `iridis_dbg_compile.erl`; `BEAMS` and `iridis_helper.erl` are unchanged.
    - Outside DBG-09's own code: the startup settings fix (ADR 0920) in `workspace_format.rs` and `workspace_lint.rs` (format on save, completion keys, editor toggles, Vim mode and Credo on save were not applied on starts with a folder).

## 2026-12-23 — Lead: DBG-09 merged

- **DBG-09 merged** (ADRs 0910–0920): the app, the IEx session and the app-booting run configurations start with `+D` on OTP 29+, under the setting `debug.enable_on_launch` (on by default). Debug attaches to the running VM without a restart. When a VM can't be debugged, the Debug view says why and offers Restart with Debugging. A compiler tracer re-instruments modules with breakpoints as Phoenix's code reloader or IEx `recompile` compiles them, so the reload request itself stops.
- **Accepted:**
  - ADR 0916's `debug.idle_overhead` metric, the median of the rounds' ratios. It measured 0.94–1.02 against ≤ 1.05 at load 4–40; re-measure on a quiet host.
  - ADR 0920's fix to `workspace_format.rs` and `workspace_lint.rs`. Before it, `settings.txt` values (format on save, completion keys, editor toggles, Vim mode, Credo on save) were never applied when Iridis started with a folder, because `open_folder` cleared the task that read them.
- **Open (pre-existing, DBG-08):** `test_run_elixir` sometimes fails with "no stop at line 5". The test body's breakpoint stays `Unverified` / `not_loaded`, so the test module ran before it was armed, and the rest of the suite then fails in turn (`Lost(PeerClosed)`).
  - It failed in 1 of 6 runs on main 7a324a9 and in 1 of 6 runs with DBG-09, alternating, at load 2–14. The same signature showed on both, and earlier in the DBG-09 agent's runs at load about 40.
  - Assigned to the next debugger fix batch, with the C-10 reload-badge race.
  - Fixed in hardening batch C (ADR 0980).
- Checks on the merged tree:
  - fmt, check-budgets (43), xtask (73), check-hot, known-limitations (regenerated), deny, `helper --check`, check-macos;
  - ide-runtime, ide-debug and ide-mix clippy and tests;
  - ide-ui clippy and tests in Docker: 284 passed, 2 ignored.
- Gated suites, release build, Elixir 1.20.5 / OTP 29: running_app 3, session 3, lines 2; test_run 3 in 9 of 11 runs, with the failures above.

## 2026-12-23 — F-03a hardening batch B (implementing agent)

- **F-03a hardening batch B** (ADRs 0950–0959; `docs/testing/journeys-and-soak.md`), on branch `ticket/hardening-b`, awaiting the lead's review. Every alpha feature landed since F-03a now has a GUI journey that checks what a user sees. The suite was run repeatedly and the bugs it found were fixed. No new features.
  - **Journeys added** (`cargo xtask journeys`: 13 journeys plus redaction; ADR 0951):
    - vim-mode (V-01, V-02): motions, `dd`, `u`, `.`, `:w`, `/`, then Import from Neovim… from a scratch `init.lua`, whose `jk` mapping works without a restart;
    - learn-elixir (N-01): New Project → Learn Elixir, the progress strip, `?` in TESTS, Run All Tests, one exercise solved;
    - editor-groups (B-08): split right and down, shared undo, pin, Close Other Tabs, move a tab to the next group, and the layout restored at the next start;
    - supervision-graph (E-06, behaviour only): search, select, Escape, arrow keys, Workers only;
    - readable-output (O-01): a 3,000-line log flood counted in full, a crash card with a masked field, folded frames, Errors Only, Raw and Pause;
    - git-workflow (C-09b): stage one hunk, commit, amend, blame (behaviour only), branch create and switch, then push and pull to and from a local bare remote, and Git Log;
    - credo (C-22): Problems after save, Apply Suggested Fix and its undo, Run Credo;
    - phoenix-view (C-23): routes, a route click, F12 on a component, an attribute warning, schemas, and Roll Back One… cancelled at its confirmation;
    - go-to-suspect (O-02): F4 on a FunctionClauseError, the "Recompile failed" banner in IEx, preview, Apply, one undo, one redo.
  - **Crash cases added** (`cargo xtask crash`: 7 cases plus redaction; ADR 0955):
    - mid-commit: the IDE killed while a pre-commit hook runs;
    - mid-credo: the IDE killed during `mix credo`, a Mix job. mid-generate and mid-fetch already kill during Mix jobs.
  - **Probe and redaction** (ADRs 0950, 0954):
    - with the probe on, it shows the new views' state: groups, blame, Problems, the suspect card, readable output, the graph, CHANGES, the Phoenix view, Vim's command line and open dialogs;
    - the journeys read those views' text and fail on any environment canary;
    - the new runs' files go through the canary scan.
  - **Product bugs fixed**, each with a unit test:
    - **TESTS froze the window as soon as tests could run, since DBG-08** (2026-12-19). The Debug button's tooltip locked the test catalog that the row renderer already held (`exunit_ui/nav.rs`; ADR 0957).
    - Vim `u` and Ctrl+R left the restored text selected, which put Vim into visual mode. The caret now goes to the change's start (`editor/vim_keys.rs`; ADR 0952).
    - With files named on the command line, the saved editor groups were applied to the wrong tabs. They now apply only when the saved tabs are restored (`workspace.rs`, `workspace_session.rs`; ADR 0953).
    - After a dialog opened from the command palette closed (Import from Neovim…, for one), the editor never got the keyboard back. It now does, checked in render, because focus events skip inactive windows (`workspace.rs`; ADR 0956).
  - **Harness fixes:**
    - The local Hex repository now overrides an exported `HEX_OFFLINE=1` and `HEX_MIRROR` (ADR 0958).
    - Two flakes were fixed at their cause, with no retries (ADR 0959):
      - Expert wrote `mix.lock` on its own during `mid-edit`;
      - `learn-elixir` read the Phoenix exercise's checkbox before its default was set.
  - **Results** (Linux, debug build, Xvfb, `iridis-linux-run:spike`, journeys and crash running at the same time beside other agents' work):
    - final round, after the last fix: three full runs each. Every journey and crash case passed 3 of 3. Journeys load 22–29, crash load 32–53.
    - The round before (load 11–67) passed everything except one run each of learn-elixir and mid-edit, both fixed above.
    - Times per case are in `docs/testing/journeys-and-soak.md`.
  - **Checks** (all pass):
    - fmt;
    - `perf check-budgets` (43);
    - xtask tests (74) and clippy;
    - `check-hot`;
    - `known-limitations` (regenerated, `--check`);
    - `cargo deny check`;
    - `check-macos`;
    - ide-ui clippy and tests in Docker;
    - Windows xwin clippy for ide-ui and xtask.
  - **Scope** (left out on purpose):
    - DBG-*;
    - Dialyzer (a PLT takes minutes);
    - Learn Elixir's Phoenix route exercise and a real migration rollback (the Hex cache has no `ecto_sql`);
    - E-06's details pane and links, and blame's rendering (batch A).
    - No Postgres container was needed.
  - **Open:**
    - The fetch panel's "Undo the change" offer does not survive an IDE crash mid-fetch; `mix.exs` keeps the new dependency, unfetched, until Mix: Get Dependencies.
    - On a project whose formatter uses a plugin (Phoenix's HTML formatter) and has no `_build` yet, Format Document only explains why it did not format until Expert has built the project, which can be a while after "Expert: ready" on a large project. The `mix format` fallback never compiles the plugin.
  - **No protected-file changes are proposed.**

## 2026-12-23 — Lead: hardening batch B merged

- **Batch B merged** (ADRs 0950–0959): nine alpha journeys (13 in all) and two crash cases (7 in all). The redaction scan now covers the new outputs.
- **Bugs fixed:**
  - the TESTS freeze (ADR 0957);
  - Vim `u` and Ctrl+R entering visual mode;
  - saved groups being applied to files named on the command line;
  - the editor losing the keyboard after a palette dialog.
- **Rerun on the merged tree** (with DBG-09) in `iridis-linux-run:spike`, with the toolchains on PATH and `IRIDIS_FIXTURES_DIR` pointing at the shared fixture cache:
  - journeys 13/13 pass, `big-project` included once the fixture cache was set;
  - crash 7/7 pass, with redaction clean.
- **Found by batch B, fixed by batch D** (ADRs 1000–1002):
  - **Privacy, must fix before the alpha:** a FunctionClauseError's arguments are not masked in the suspect card and TEST RESULTS, so a `password:` value shows in full.
  - A killed first Credo run leaves `deps/erlex` half compiled.
  - Run Tests in the first 1–2 s after a trusted open is dropped.
- Checks on the merged tree:
  - fmt, check-budgets (43), xtask tests (74) and xtask clippy, check-hot, known-limitations (regenerated), deny, check-macos;
  - ide-ui clippy and tests in Docker: 288 passed, 2 ignored.

## 2026-12-23 — Hardening batch A (implementing agent)

- **Hardening batch A done on Linux** (ADRs 0930, 0931, 0935–0941), on branch `ticket/hardening-a`. No new features (ADR 0711). Awaiting the lead's review and the protected-file changes below.
  - **Framework budgets producer** (ADR 0930):
    - perf-e2e gains **samples metrics**: a program writes its own timings as `{"metrics": {...}}` to the file named by the scenario's `samples_env`, and the measured runs are pooled. `exit_after` is optional for them; env values expand `{root}` and `{project}`. xtask tests 73 → 76.
    - `framework_report` writes every build and rebuild to `IRIDIS_PERF_SAMPLES`, after the timed loop.
    - Paired direct runs against main 21ab1b6 (10 pairs, load 14–17): build median 43.9 vs 45.7 ms, rebuild 4.7–5.3 vs 4.9–5.7 ms. The timed code is unchanged.
    - The scenario at load 16–17: `framework.build` p50 53.5 / p95 76.8 ms, `framework.rebuild` p50 6.0 / p95 8.3 ms. An earlier trial at load 15–18 measured 126.5 and 12.8 ms. The budgets stay at 100 and 10 ms (ADR 0907).
  - **Graph and log-flood scenarios** (ADR 0931): the graph and flood drivers write samples and, under perf-e2e, stop, write their trace and quit.
    - `graph-otp-lab-10k`, 5 runs at load 6–12: `runtime.graph.frame` p95 0.7 ms (≤ 8), `runtime.graph.layout` p95 2.5 ms (≤ 4).
    - `log-flood-50k`, 5 runs at load 14–18: `log.flood.frame` p95 3.8 ms (≤ 8), `log.flood.latency` p95 90.8 ms (≤ 100). A trial at load 23 measured 119.5 ms.
    - Against main 21ab1b6: graph 6 pairs (frame p95 0.68 vs 0.68 ms, layout p95 3.48 vs 3.75 ms) and flood 10 pairs (latency p95 about 57 vs 58 ms): the same within noise.
  - **Screenshots re-shot** (ADR 0939): C-22's 10 and O-02's 14 (`docs/demo/img/c22-*`, `o02-*`), both themes. Each was reviewed: the default icons are there, the TERMINAL prompt is `ubuntu@demo:/tmp/proj`, no host path shows.
    - One procedure: `docs/testing/screenshots.md` and `docs/testing/shot.sh`. The script mounts the cargo registry at `/cargo` and sets the hostname `demo`.
    - A debug build now says at start, on stderr and in its log, when gpui-kit's default icons cannot be read (`assets::check_default_icons`), and `shot.sh` fails the run on that line.
  - **E-06 leftovers:**
    - The details pane's Metrics note wraps under its key instead of being cut (ADR 0935). Screenshots `docs/demo/img/ha-graph-metrics-{before,after}-{dark,light}.png`.
    - The links overlay covers the selection's whole shown subtree, nearest first, in chunks of 1,000, at most 10,000 processes, and off-canvas edges are culled (ADR 0936, supersedes ADR 0726's 31 children). Screenshots `ha-graph-links-{before,after}-{dark,light}.png`: 1 link before, 11 after, for the same selection.
    - The graph driver now also measures the overlay with a process linked to all 10,000 workers. With 9,999 edges on screen the level-of-detail sweep cost p95 30–69 ms a frame; a profile put tiny-skia's stroker and the path binner on top, because a far edge is stroked over its whole length. Now only the part of each edge near the canvas is stroked (`scene::clip_quad`, the same curve), and at most 1,000 edges are drawn a frame (the first on screen, nearest first; the footer says so). 3 alternating pairs at load 14–55: p50 0.9–1.0 vs 3.4–8.8 ms, **CPU p95 1.9–2.0 vs 37–53 ms**. The cap alone did not help (p95 35–52 ms).
    - The graph budgets hold (above).
  - **Blame in every group** (ADRs 0937, 0938): one blame per document, a column per view from that view's own rows and scroll, hover per view. No git run is added. Screenshots `ha-blame-groups-{dark,light}.png`.
    - `IRIDIS_PERF_EDIT_BLAME=1` gives the editor benchmark a made-up blame, and the JSON counts the columns painted and their views.
    - 9 rotating triples against main 7a324a9 (10,000 lines, the same file in three groups, load 3.5–17): work p95 median per run 6.73 ms on main, 6.09 ms on the branch, 5.82 ms on the branch with blame in all three groups (612–618 column paints per run, 3 views). Inactive renders 404–408 in all, 0 lost keystrokes, the same text hash.
  - **Fixed on the way: opening TESTS froze the app** in any trusted project with tests (ADR 0940; on main since DBG-08). The rows held the test-state mutex while the Debug button built its tooltip, which locks it again. The tooltip is now built when it opens. Checked in the app.
  - **Tests:** ide-ui (Docker) 286 passed, 2 ignored (main 284; new: `samples_are_listed_in_milliseconds` and `clip_quad_keeps_the_part_on_screen`); xtask 76.
  - **Checks:** fmt; `perf check-budgets` (43, valid); `check-hot`; `cargo deny check`; `known-limitations` (regenerated); `check-macos`; ide-ui clippy `--all-targets -D warnings` in Docker; Windows xwin clippy `-D warnings` for ide-ui, ide-index and xtask. All pass.
  - **For the lead** (protected files; exact text in ADRs 0930 and 0931):
    - `perf/e2e.toml`: the scenarios `framework-phoenix`, `graph-otp-lab-10k` and `log-flood-50k`.
    - `perf/budgets.toml`: `framework.build` (p95 ≤ 100 ms) and `framework.rebuild` (p95 ≤ 10 ms) on phoenix-with-deps.
    - `fixtures/manifest.toml`: phoenix-with-deps's budgets list gains both metrics; the `produced_by` lines of otp-lab-10k and log-flood-50k name the new scenarios.
    - The budgets and the manifest line must land together (`check-budgets`).
  - **Not done** (ADR 0941):
    - A render test for the TESTS rows, or a debug check against re-locking the test state.
    - A "Load metrics" button in the runtime details pane.
    - The links overlay beyond 10,000 processes, and bundling many edges into one target.
    - The budgets on an unshared reference machine: `runtime.graph.layout` and `log.flood.latency` have the thinnest margins.
    - The screenshot driver's own `screenshot` command on Linux.

## 2026-12-23 — Lead: hardening batch A merged

- **Batch A merged** (ADRs 0930–0941):
  - samples metrics in perf-e2e, with producers for `framework.build` and `framework.rebuild`;
  - the `graph-otp-lab-10k` and `log-flood-50k` scenarios;
  - C-22's and O-02's screenshots re-shot with icons, plus a documented screenshot procedure (`docs/testing/screenshots.md`, `shot.sh`) and a debug-build check for missing icons;
  - the E-06 Metrics note now wraps, and the links overlay covers the whole subtree, clipped to the canvas, with at most 1,000 edges a frame;
  - blame in every split group, with one blame per document.
- **Applied** (ADRs 0930/0931):
  - `perf/e2e.toml`: the `framework-phoenix`, `graph-otp-lab-10k` and `log-flood-50k` scenarios;
  - `perf/budgets.toml`: `framework.build` (p95 ≤ 100 ms) and `framework.rebuild` (p95 ≤ 10 ms) on `phoenix-with-deps`, so there are 45 budgets;
  - `fixtures/manifest.toml`: the budgets list for `phoenix-with-deps`, and the `produced_by` lines for `otp-lab-10k` and `log-flood-50k`.
- **Checked:** `cargo xtask perf-e2e --scenario framework-phoenix --runs 2 --no-write` at load 3 gave build p95 42.5 ms and rebuild p95 4.8 ms. The two GUI scenarios move to the quiet-host reruns.
- **TESTS freeze:** batches A and B both fixed it. B's fix (ADR 0957, with a regression test) was kept, A's `debug_tip` was dropped in the merge, and ADR 0940 is marked superseded.
- Checks on the merged tree:
  - fmt, check-budgets (45), xtask (77), check-hot, known-limitations (regenerated), deny, check-macos;
  - xtask and ide-index clippy and tests;
  - ide-ui clippy and tests in Docker: 290 passed, 2 ignored.

## 2026-12-23 — Hardening batch C: debugger and reload races (ADRs 0980–0986)

- **Hardening batch C** (ADR 0711's window: root causes and fixes, no new features). Branch `ticket/hardening-c`.
  - **Debug test runs lost the test body's breakpoint** (ADR 0980; the DBG-08 `test_run_elixir` flake).
    - **Root cause:** the engine's SET_PENDING and TEST_READY could arrive before the formatter's boot had created the capture table (`-s iridis_helper start` runs before `-s Elixir.Iridis.ExUnit.Boot start`). Both were then dropped: the breakpoint stayed `not_loaded` and the barrier waited the full 60 s for a TEST_READY it had already been sent. When only the test body's breakpoint was lost, the test stopped and stayed at the controller's breakpoint while the suite waited 90 s for line 5. That gave the 110–200 s runs and the next test's `Lost(PeerClosed)`.
    - **Fix:** `iridis_dbg_capture:ensure/0`: the first of SET_PENDING, TEST_READY or the boot starts the capture. No wire change.
    - **Fail fast:** the suite's `paused_at` fails at once, with the reason, the time, the load, the breakpoints, the paused lines and the last 40 output lines, when any of these happens first: a stop at another line, a lost link, the run's end, or the barrier's `Iridis:` line. It cancels the run first, so no VM is left for the next test.
    - **Evidence:**
      - Main's code failed 2 of 4 suite runs at load 3–14.
      - With a 500 ms delay forced into the boot: unfixed, the run failed after 174 s; fixed, 3 of 3 passed in 28 s.
      - Unfixed with the delay, each of the three tests failed on its own at 61 s with "the barrier gave up (Iridis: the debugger did not attach within 60 s …)", with no cascade.
      - The final code passed **22 of 22 consecutive runs** of the whole suite (4 tests), release, no trace, at a 1-minute load of 14.9–36.1 at the start of each run, 27–90 s per run.
  - **Reload badge race** (ADR 0982; C-10's follow-up).
    - **Root cause:** `Iteration` took the save, the `Compiling` line and Mix's notification in the order the UI thread handled them. They come from three threads (the save's writer, the reader thread, the listener). Under load, a late save left *saved · next request* on the badge, and a late compile line left *reloading…*.
    - **Fix:** each signal carries the instant it was read. The save is stamped on the writing thread. The iteration notes the latest compile (start, end, modules) and judges a save by whether that compile covers it.
    - **Test:** `ide-mix` `reload::tests::late_signals_keep_the_badge_right`, six orders. Replayed on main's code, the same orders left both stuck badges.
  - **Breakpoints follow line edits** (ADR 0984). Lines added or removed above a breakpoint move it at once, in the gutter and in the session model. The engine keeps the saved file's line (the VM's code) until the save, which clears the breakpoint at the old line and sets it at the new one. Reverting the file, reloading it, or closing it unsaved puts the breakpoint back. The tooltip of a moved breakpoint says so. The typing path pays one comparison per edit.
    - **Tests:** `ide-debug` `lines::tests` (3) and `session::breakpoints_follow_line_edits_and_are_rearmed_on_save`; `ide-ui` `editor::debug_marks::tests`.
    - **`edit.input`:** 32 paired rounds against main 3b06d98 (release, the in-app driver, 10k lines, llvmpipe under Xvfb, load 1.3–32). In the budget's unit, work p95 differs by **+0.01 frames** at the paired median (IQR −0.01 to +0.14; threshold 1.0). That is +0.17 ms. Painted p95 differs by +0.01 frames. Every run typed the same text with 0 lost frames.
      - The host switches between a fast speed and a slow one (about 2x), for both binaries. Pairs at the same speed are equal (−0.06 ms).
      - A control binary without the typing-path call was fast as often as main or more often (3 of 8 against 1 of 8, the branch 1 of 8).
      - No budget change. Details in ADR 0984.
  - **`assert_receive` while a test is paused** (ADR 0985). Debug test runs raise `:assert_receive_timeout` to 5 minutes, only upwards, in the formatter's `init` after `test_helper.exs`. A test waiting for a message from a process paused at a breakpoint no longer fails on resume.
    - **Gated test:** `test_run_elixir::assert_receive_waits_while_the_sender_is_paused` waits 1.5 s at the breakpoint, then passes. Without the change it fails with "Assertion failed, no matching message after 100ms" (run at load 25).
    - **Not fixable from outside the code:** a timeout written in the test, `refute_receive` (it waits its whole timeout when it passes), and the app's own timeouts.
    - **Measured:** a suspended process's `receive … after` timer does not run out while it is suspended (OTP 29.2). Suspending the test process while anything is paused would also cover written timeouts. It needs the test's pid, so it is recorded as a follow-up.
  - **Mix's purge and a paused process** (ADR 0986): researched, documented, not changed.
    - Mix's `remove_and_purge` (`code:purge/1`, then `code:delete/1`) runs before anything compiles, and no hook runs before it.
    - Measured on OTP 29.2: the first reload leaves the paused process alive in the old code. The second reload's purge kills it.
    - The known limitation now says exactly that, and a Debug view notice is the follow-up.
  - **Helper:** only `iridis_dbg_capture.erl` and its beam (rebuilt with OTP 27). No new module, method, event or capability bit. `docs/debug-protocol.md` is unchanged (no wire change).
  - **Outside the debugger's helper modules:** `formatter/lib/iridis/ex_unit/debug.ex` (ADR 0985) and `ide-mix` `reload.rs` (ADR 0982). In ide-ui: `editor/mod.rs` (the `Saved` instant, two new events, the `on_edits` call, `apply_reload`, `remove_tab`), `editor/debug_marks.rs`, `debug_ui/{mod,gutter}.rs`, `workspace.rs` and `workspace_iterate.rs`. Batch A's `editor/split.rs` and `editor/blame.rs` are untouched.
  - **Checks** (on main 3b06d98):
    - fmt; `perf check-budgets` (43, valid); xtask tests (73); `check-hot`; `known-limitations` (regenerated) and `--check`; `cargo deny check`; `helper --check` (OTP 27); `check-macos`.
    - Clippy `-D warnings` and tests for ide-debug, ide-mix, ide-exunit and ide-runtime: 418 passed, 0 failed, 89 ignored.
    - ide-ui clippy and tests in Docker: 285 passed, 2 ignored (main 284 + 1).
    - Windows clippy (`cargo xwin clippy`, all targets) for ide-debug, ide-mix, ide-exunit and ide-ui.
    - Gated, release, Elixir 1.20.5 / OTP 29.2:
      - ide-debug: `running_app_elixir` 3, `lines_elixir` 2, `beam_elixir` 2, `values_elixir` 4, `stepping_elixir` 1, `session_elixir` 3, `test_run_elixir` 4;
      - ide-runtime: `live_elixir` 4, `helper_elixir` 13, `reload_elixir` 1;
      - ide-exunit: `elixir` 7.
    - OTP 28.5 cell: `running_app_elixir` 3 (started without `+D`), `test_run_elixir` and `session_elixir` (skip without the debugger), ide-exunit `elixir` 7.
  - **For the lead:** no protected file was edited, and none needs to be: `edit.input` does not move, and the gated suites keep their budgets. Helper: only `iridis_dbg_capture.erl` and its beam; `BEAMS` and `iridis_helper.erl` are unchanged.
  - **Not done:**
    - Suspending the test process while a debug test run is paused (ADR 0985, F), which would also cover written `assert_receive` timeouts.
    - A Debug view notice for a paused process running replaced code (ADR 0986, C).
    - Breakpoints of a file changed outside Iridis (another editor, a git checkout) keep their line numbers.

## 2026-12-23 — Lead: hardening batch C merged

- **Batch C merged** (ADRs 0980, 0982, 0984–0986):
  - **Debug test runs:** breakpoints are armed before the test runs (`iridis_dbg_capture:ensure/0`), and the suite fails fast with the reason.
  - **Reload badge:** it orders a save, Mix's `Compiling` line and the reload by when each happened, not by when the UI handled them.
  - **Breakpoints follow line edits:** they are re-armed at the new line on save and put back on revert. `edit.input` paired +0.01 frames.
  - **`assert_receive` in debug test runs:** the timeout is raised to 5 minutes.
  - **Mix's purge:** a paused process is killed by a second reload. Documented, with no code change.
- Checks on the merged tree:
  - fmt, check-budgets (45), xtask (77), check-hot, known-limitations (regenerated), deny, `helper --check`, check-macos;
  - ide-debug, ide-mix, ide-exunit and ide-runtime clippy and tests;
  - ide-ui clippy and tests in Docker: 291 passed, 2 ignored.
- Gated suites, release build, Elixir 1.20.5 / OTP 29, at load 19–36:
  - `test_run_elixir` 4/4 in 5 of 5 runs (before the fix it failed 1 run in 6);
  - running_app 3, reload 1;
  - `session_elixir` passed 7 of 8 runs. The failure's output was not kept; the suite asserts step-time budgets, and that run was at load above 20. Confirm in the quiet-host reruns, which already list `session_elixir`'s step budget.

## 2026-12-23 — Hardening batch D (implementing agent)

- **Hardening batch D done on Linux** (ADRs 1000–1006), on branch `ticket/hardening-d`. It is awaiting the lead's review. No new features (ADR 0711). Batch C's area (ide-debug, `debug_ui/`, the helper's debugger modules, reload, the debug-run options in ide-exunit) was not touched; ide-exunit is only called (`value_diff`, `Limits`).
  - **Privacy: runtime values masked wherever they are shown or copied** (ADR 1000). The suspect card's clause comparison, value against pattern, mismatch and notes; every TEST RESULTS failure detail (message, assertion sides and diff, formatted report, logs, console, tags); the O-01 crash headline and explanations. The last was a second leak found by the audit: a MatchError's value in a crash card's headline. The rule is the debugger's: `ide_output::mask`, by name. An argument is also masked when a clause head names its parameter with a secret word.
    - "Use Actual Value as Expected" is not offered for a value with a secret-named field, and the card says why. Writing the real value would put the secret into a committed test; writing the mask would make the test fail.
    - CLAUSE_MATCH returns only true, false or unknown, so no helper change was needed.
    - The audit of every display, log, export and clipboard path is listed in ADR 1000. O-01's Raw view stays unmasked by design (the program's own output, as in a terminal).
    - Corpus case `function_clause_secret`, captured on 1.20.5 and 1.19.7. Its `expect.secret` checks that the raw arguments hold the secret and the masked ones and every fix do not. Unit tests in ide-suspect, ide-output (fails without the fix) and ide-ui.
    - The `go-to-suspect` journey runs a FunctionClauseError whose `password:` is a redaction canary. It requires `**masked**` on the card and in TEST RESULTS and fails if the canary is shown. The probe now reports TEST RESULTS for every journey's canary scan.
    - Screenshots `docs/demo/img/o02-function-clause-secret-{dark,light}.png`. The earlier O-02 and TEST RESULTS images show no secret-named value, so they are unchanged.
  - **An interrupted dependency build is named and repaired** (ADR 1001; C-22, O-02).
    - **Root cause:** yecc and leex write `deps/<dep>/src/*.erl` in place, and Mix judges staleness by mtime only. A VM stopped mid-write, by SIGTERM as much as SIGKILL, leaves a half-written parser newer than its `.yrl`. Mix then never regenerates it.
    - Mix's own `mix deps.compile erlex --force` does **not** repair it (checked on 1.20.5): `--force` removes only `_build/<env>/lib/erlex`.
    - **Fix:** Problems' Credo row says "failed: the dependency erlex did not compile" and offers **Rebuild erlex**. The suspect card offers the same for any task's "could not compile dependency :X". The rebuild is a queued, trust-gated job that deletes the dependency's generated `.erl` files right before `mix deps.compile <dep> --force`, then Run Credo runs again.
    - Gated test `an_interrupted_dependency_build_is_named_and_rebuilt` and crash case `mid-credo-deps`. In one run the kill landed for real (107,379 of 130,523 bytes), and Rebuild repaired it.
  - **Run Tests during the first second after a trusted open waits instead of being dropped** (ADR 1002; D-01). The request is queued while the toolchain or the IDE's formatter is getting ready, with a notice. Stop cancels it. In `failure-cockpit`, Run All Tests was asked for while blocked and ran when the formatter was ready ("the queued run started" 0.5 ms after "ExUnit formatter compiled"). In a later full run the formatter won the race: the check depends on timing (ADR 1002).
  - **F-03a's open items:**
    - fixed: Generate LiveView, HTML and JSON Resource need a field before Preview (ADR 1003);
    - fixed: a refactoring's apply and Undo re-read the folders they moved files in, so Go to File is right at once. `big-project` now uses Go to File right after Undo (ADR 1004);
    - fixed: the generators' scratch copy keeps `.env`, `.env.*`, `.envrc` and `*.secret.exs` only while a preview runs. A crash's leftovers are deleted by the next prepare, and the redaction scan no longer skips the mirror (ADR 1005);
    - not fixed (ADR 1006): the fetch panel's Undo after a crash needs an on-disk journal and a new restart offer, which is a feature. Format Document with an uncompiled formatter plugin is by design (ADR 0360: formatting never compiles).
  - **Demo READMEs:** O-02 step 9 (secrets stay masked) and C-22 step 12 (a first run cut short).
  - **Checks** (Linux, load 15–50 from parallel work):
    - journeys 13/13 and redaction pass; crash cases 8/8 (with `mid-credo-deps`) and redaction pass;
    - gated suites (`--ignored`, release):
      - the ide-suspect corpus including `fixes_compile_or_pass`: 34 cases, each recorded on 1.19.7 and 1.20.5;
      - ide-mix `lint` (5, with the new interrupted-build test), `generators` (3), `phoenix_ecto` (with a Postgres container of this batch's, removed afterwards);
      - ide-exunit `elixir` (7) and ide-output `log_elixir` (1);
    - ide-mix lib (203), ide-suspect (32 and the corpus), ide-output, `g9`, `phoenix_static`;
    - ide-ui clippy and tests in Docker: 292 passed, 2 ignored;
    - fmt; `perf check-budgets` (45); xtask tests (77) and clippy; `check-hot`; `known-limitations` (regenerated, `--check`); `cargo deny check`; `check-macos`;
    - Windows xwin clippy for ide-ui, ide-mix, ide-suspect, ide-output and xtask.
  - **No protected-file changes are proposed. No helper change.**
  - **Not done:**
    - O-01's Raw view and "Copy All Raw" show a crash's values unmasked, as a terminal does (ADR 1000).
    - Masking also hides some source text in TEST RESULTS' report: a clause head's `token: token`, and the rest of a `password: …` expression on ExUnit's `code:` line.
    - (The fetch panel's Undo after a crash and Format Document with an uncompiled plugin stay in F-03a's open list; ADR 1006.)
  - **Checks still to do** (not product limitations): the journeys, crash cases and gated suites on macOS and Windows.

## 2026-12-23 — Lead: hardening batch D merged

- **Batch D merged** (ADRs 1000–1006):
  - **Runtime values are masked wherever they are shown:** the suspect card, TEST RESULTS, and O-01 crash headlines and explanations, with an audit list in ADR 1000. "Use Actual Value as Expected" is not offered when the value holds a secret-named field.
  - **Interrupted dependency builds** are detected for any dependency, and Rebuild <dep> deletes its generated sources before `deps.compile --force`.
  - **Early Run Tests requests** are queued, not dropped.
  - **Three F-03a items:** LiveView Resource Preview needs a field, Go to File is fresh after an Undo, and secret files are never kept in the generators' scratch.
- **Lead fix in the merge:** `generators::scratch::tests::secrets_are_copied_for_the_run_only` failed once in a parallel workspace run. A process another test forks before its exec briefly holds a copy of the dropped scratch's flock, and `sweep` rightly leaves a locked entry alone. The test now waits until the lock is free before sweeping. ide-mix lib tests then passed 8 of 8 runs.
- Checks on the merged tree (with batch C):
  - fmt, check-budgets (45), xtask (77), check-hot, known-limitations (regenerated), deny, check-macos;
  - workspace clippy, and tests without ide-ui: 1128 passed, 0 failed, 131 ignored;
  - ide-ui clippy and tests in Docker: 293 passed, 2 ignored;
  - journeys 13/13 and crash 8/8 (with `mid-credo-deps`), redaction clean;
  - gated suites: ide-suspect corpus, ide-exunit elixir 7, ide-mix lint 5, ide-debug test_run 4, ide-output log_elixir 1.

## 2026-12-23 — Hardening batch E: visual and keyboard polish (ADRs 1020–1025)

- **Method:** every view shot in both themes at 1440×900 and 1280×720 (`docs/testing/shot.sh`, the gpui-kit driver, a copy of `fixtures/phoenix` with a debugger stop), reviewed for clipping, alignment, tokens, type, contrast, empty states, wording and keyboard. Before shots come from main's binary. Pairs are in `docs/demo/img/he-*-{before,after}.png`.
- **Fixed:**
  - **The Debug tab has its own dock height** (ADR 1021; DBG-06). It is 40 % of the window, at least the shared 220 px, with its own drag. At 1440×900 Variables now shows all four pipeline stage rows and the whole call stack, where it showed two (`he-variables-before/after.png`). At 1280×720 the idle Debug view's empty state no longer clips its icon or touches the status bar (`he-debug-idle-720-before/after.png`).
  - **Escape in a sidebar or dock panel returns the keyboard to the editor** (ADR 1020). The terminal is excluded. A field's own Escape comes first (clear, close a menu), and the outline filter clears before it lets go. Before, Escape left the keyboard in the Search field, so typed keys went there (`he-escape-before/after.png`: Escape twice, then `ZZ`). *Focus Editor* (Esc) is in the palette too.
  - **The settings file documents every setting** (ADR 1023; DBG-09's Settings row). `settings.txt` ends with a commented list of every key, its default first and its palette command, `debug.enable_on_launch on|off [Toggle Debugger on Launch]` included. It is added once to an existing file. A test keeps the list complete and the commands real. The save notice says what applies when (`he-escape-after.png` shows the list).
  - **The welcome sheet asks about Vim keys first** (ADR 1024). At 1280×720 the choice was below the fold (`he-welcome-720-before/after.png`).
  - **About / Performance wraps and scrolls** (ADR 1025). It has a fixed label column, values that wrap, rows that scroll inside the window, and labels starting with a capital. At 1280×720 the dialog was taller than the window and cut long values (`he-about-720-before/after.png`; cropped above the Elixir path row).
  - **One wording style** (ADR 1022; a Wording section in `docs/design/README.md`):
    - the runtime tabs are Supervision, Processes and Nodes (they were upper case), on the design tokens, with the count as a caption (`he-runtime-tabs-before/after.png`);
    - the Keys sheet shows Title Case names ("Keys for This View", "Command Palette") and names the sidebar and the dock;
    - empty-state titles are in Title Case (Phoenix, Ecto, Live calls, generators, refactor, diagnostics);
    - prose names views as the window shows them ("the Run dock", "Packages", "the Tests view", "Test Results");
    - "Restricted Mode" is written the same everywhere: status bar, trust dialog, notices, the Tests view.
  - **The palette's disabled reasons** say "Open a folder first" when no folder is open. They used to say "Trust this folder…".
  - The Keys sheet names the Search and Elixir Toolchain views as the window does. The empty window's title is "Open an Elixir Project".
- **Batch D's area:**
  - fixed: "Select a test in the TESTS view", "in TEST RESULTS" (Go to Suspect's notice) and the Tests view's "Restricted mode:" now follow the style;
  - not fixed: TEST RESULTS says "0 failing tests" before any run;
  - masking is untouched, and `go-to-suspect`'s canary checks pass.
- **Perf:** **`edit.input` is unchanged.** 16 order-swapped paired rounds of release builds, main aaf8caf against this branch: the in-app driver, 10k lines, llvmpipe under Xvfb, load 1.5–6. Work p95 is 0.38 against 0.38 frames, a paired median difference of +0.00 frames (IQR −0.01 to +0.01; threshold 1.0). That is 6.32 against 6.41 ms. Painted p95 is 0.62 against 0.62 frames (paired −0.01). There were 0 lost frames, and every run typed the same text. `runtime.graph.frame` and `log.flood.frame` were not rerun: the Runtime view changed only in its three tab labels, built once per render as before, and the log views did not change. No budget change.
- **Demo READMEs:** "Restricted Mode" in the trust check steps (macOS, Windows), the runtime tab names, and the settings file's key list.
- **Checks** (Linux):
  - ide-ui clippy and tests in Docker on the merged tree: 296 passed, 2 ignored. Three are new: the settings key list, the palette's reasons and the Debug dock height.
  - journeys 13/13 and crash cases 8/8 (with `mid-credo-deps`), redaction pass both;
  - fmt; `perf check-budgets` (45); xtask tests (77); `check-hot`; `known-limitations` (regenerated, `--check`); `cargo deny check`; `check-macos`; Windows xwin clippy for ide-ui.
- **History note:** the commits before 7006829 (the four batch commits and the merge) do not build: `impl Aux` had a duplicated header. 7006829 fixes it. Squash on merge if each commit must build.
- **No protected-file changes. No helper change.**
- **DBG-06 open items after hardening E** (ADR 1021: at 1440×900 Variables shows every stage row of the fixture's four-stage pipeline):
  - **Open:**
    - Not a stage: an operator stage (`|> Kernel.+(1)` compiles to `+`), a stage whose input is a literal with no position, and stages of a one-line pipeline, which share one stop (their values are still recorded; the line shows the last).
    - A pipeline headed by a literal (`__MODULE__ |> …`) has no stage-0 value.
    - A function past 64 temporaries keeps its remaining pipelines nested (lines as compiled, no stage values).
    - The line table (`{lines, M}`) is an agent request only, with no wire method; the UI does not mark breakable lines in the gutter.
- **DBG-09 open items after hardening E** (ADR 1023: `settings.txt` lists `debug.enable_on_launch` with its palette command):
  - **Open:**
    - Run configurations get `+D` but run in a terminal without the runtime helper, so Debug cannot attach to them yet (Debug a configuration starts it under the debugger, as before).
    - A compile in another OS process (a terminal `mix compile`, the IDE's compile job) is picked up by Phoenix's listener and loaded lazily: the first request(s) after it run uninstrumented until MODULES_CHANGED or the 1 s tick re-arms them, within a second.
    - A process paused in a module survives the first reload of that module, but a second reload while it is still paused (or still in the old code) ends it: Mix purges old code with `code:purge/1`. Resume before saving that module again.
    - Breakpoints follow edits made in Iridis only: a file changed outside it (another editor, a git checkout) keeps its breakpoints on their line numbers.
    - During a compile the breakpoint may show "not loaded" for up to a second before `on_module` re-arms it (gutter flicker).
- **U-01 open items after hardening E** (the design pass; images under `docs/demo/img/`, other views at the size and theme given):
  - **Not done:**
    - The Runtime header packs the command, state, distribution, OTP, ERTS, Elixir, uptime and VM pid into one line, cut mid-word at 1440×900 (`he-runtime-tabs-after.png`).
    - In Restricted Mode the idle Debug view shows "Debug the App" with its primary button. Only a click turns it into "Trust This Folder to Debug": the panel does not know the trust state until a start is refused. The Tests view's Run All looks enabled too (`he-todo-debug-restricted.png`, 1280×720).
    - At 1280×720 the debugger's side tabs (Variables … Breakpoints) scroll sideways with no sign that History and Breakpoints are there (`he-variables-after.png` at 1440 shows them all; at 1280 they are cut).
    - The Run, Console and Problems docks' empty states are plain text in the top-left corner, not centred empty states like Debug's (1440×900 dark, Run dock).
    - The Application outline's header cuts "19 modules · 120 functio…" while the index is building (1440×900 dark).
    - Generate's options column lets `--merge-with-existing-context` overflow (1440×900 dark).
    - The toolchain doctor's "Copy Diagnostics" is bold and reads as a heading. Packages rows cut the requirement and lock text (1440×900 dark).
    - The Changes view says "No changes" and "The working tree matches HEAD." on two lines that mean the same.
    - Show Problems, Show Tests and the other Show commands do not move the keyboard into the panel. The `learn-elixir` journey relies on Show Tests leaving the editor focused.
    - No full tooltip audit of icon-only buttons.
    - TEST RESULTS says "0 failing tests" before any run.

## 2026-12-23 — Lead: hardening batch E merged

- **Batch E merged as one squashed commit** (ADRs 1020–1025). Its intermediate commits did not build on their own (a duplicated `impl` header, fixed in its 7006829), and squashing keeps every commit on main buildable.
  - Escape from a panel returns to the editor.
  - The Debug tab has its own dock height, so all pipeline stage rows and the call stack fit at 1440×900.
  - The Debug empty state fits at 1280×720.
  - The welcome sheet asks "Use Vim keys?" first.
  - About wraps and scrolls.
  - One wording style (`docs/design/README.md`), with Title Case runtime tabs and "Restricted Mode" written the same way everywhere.
  - `settings.txt` lists every user key.
- **Not done:** U-01 polish items, now in known-limitations. These are a cramped Runtime header, an enabled Debug button in Restricted Mode, side tabs that hide History and Breakpoints at 1280×720, empty states in the top-left corner, truncated Packages rows, Show* commands that don't move focus, and no tooltip audit yet. They are queued for the next polish batch.
- The agent briefly pulled `alpine:latest` to delete a root-owned folder, then removed the image. It was a public image, but this is noted because it was a network pull no brief asked for.
- Checks: ide-ui clippy and tests in Docker 296 passed, 2 ignored; fmt, check-budgets (45), known-limitations, check-hot, check-macos. The agent reported journeys 13/13, crash 8/8 and `edit.input` paired +0.00 frames.

## 2026-12-23 — Lead: quiet-host reruns and the 2-hour soak

- **Quiet-host reruns** (no agents running, load about 1–7, release build under Xvfb). All pass.
  - `edit.input`, 10 runs on large-file-10k: work p95 0.36–0.37 frames (budget 1.0), painted 0.61–0.68, no lost frames.
  - `framework-phoenix`: build p95 44.8 ms (100), rebuild 6.5 ms (10).
  - `graph-otp-lab-10k`: `runtime.graph.frame` p95 1.7 ms (8). **`runtime.graph.layout` p95 4.0 ms against its 4 ms budget**, so it passes with no margin. Batch A measured 2.5 ms. Queued for a look.
  - `log-flood-50k`: `log.flood.frame` 2.2 ms (8), `log.flood.latency` 56.9 ms (100).
  - Debugger: `debug.break_shown` p95 32.6 ms and `debug.step_shown` 32.0 ms (no budget). `session_elixir` 5/5 with `debug.step` p95 1.45 ms. `debug.idle_overhead` 1.005, 1.001 and 1.002 (≤ 1.05).
- **2-hour soak** (`cargo xtask soak --hours 2`, debug build, hexpm on phoenix-with-deps, load about 4): **pass**.
  - 245 cycles, of which 81 cancelled their test run, and 233 samples. The warm-up was 1440 s.
  - IDE RSS slope 47.3 MiB/h (budget 64). Handles 0.05/h (30), threads 0.07/h (10), extra processes 0 (2).
  - Redaction passed. There were no lost edits, crashes or leftover processes.
  - **Growth outside the live heap.** RSS went from 280 to 597 MiB (max 612), and anonymous RSS from 100 to 416 MiB. The glibc live heap stayed at 104–113 MiB (slope 0.8 MiB/h).
    - Anonymous RSS left the 217–285 MiB band that the 25-minute soak saw (ADR 0625).
    - Its slope was 96.5 MiB/h in the first hour after warm-up and 37.2 MiB/h in the second, so it is slowing but has not stopped.
    - The memory is not held by live allocations. It is freed memory glibc keeps, or mappings outside malloc (GPU buffers, glyph atlases).
    - At 37 MiB/h, a working day adds about 300 MiB. Queued for a look.
  - Decision on ADR 0625's open `soak.anon_slope` (Linux, 64 MiB/h): judge it. This run's anonymous slope was 46.0 MiB/h, so it passes. It goes in with the memory fix.

## 2026-12-23 — Hardening batch F: the last visual and keyboard polish pass (ADRs 1040–1046)

- **Method:** batch E's sweep was repeated with every view in both themes at 1440×900 and 1280×720 (`docs/testing/shot.sh`, the gpui-kit driver, a copy of `fixtures/phoenix` with a debugger stop, Restricted Mode at 1280×720). Before shots come from main's binary (f41093d). Pairs are in `docs/demo/img/hf-*-{before,after}.png`. The toolchains are mounted at `/opt/tc`, so the Elixir Toolchain page shows no host path (`DOCKER_ARGS`, now in `docs/testing/screenshots.md`).
- **Fixed** (batch E's U-01 open items):
  - **Crowded headers drop whole fields** (ADR 1040; rule 8 in `docs/design/README.md`).
    - The Runtime header lists state, node, OTP, Elixir, ERTS, uptime, VM pid and run, in that order, on one line that clips its second line. A field that does not fit is dropped whole, and a "…" says so.
    - The tooltip, built only when shown, lists everything: the command and state, the node and its connection, the versions, the uptime, pid and run, and the session.
    - At 1440×900 it used to cut "Elixi…" and "VM pid 328…" (`hf-runtime-header-before/after.png`).
    - The Application outline's summary does the same with its counts, so there is no more "120 functio…".
  - **Views know Restricted Mode up front** (ADR 1041).
    - The idle Debug view shows "Trust This Folder to Debug" with Trust Folder… before any start is refused.
    - The Tests view's Run All, Rerun Failed and Stop look disabled, and a Trust Folder… button sits next to the note.
    - The Run dock and Test Results offer Trust Folder… in place of Run All Tests (`hf-restricted-720-before/after.png`).
  - **The debugger's side tabs show when they overflow** (ADR 1042). At 1280×720 a ▾ button at the end of the strip lists all seven tabs, with the current one checked. The selected tab scrolls into view. Before, History and Breakpoints were off the edge with no sign of them (`hf-side-tabs-720-before/after.png`).
  - **Dock empty states are centred, with the next action and its key** (ADR 1043; `ui::dock_empty_state`):
    - Run: "Nothing Has Run Yet" with Run All Tests and the Command Palette key (`hf-run-dock-before/after.png`);
    - Console: "Nothing Running" with Run the App;
    - Problems: "No Problems" (Run Credo when Credo is in the project), "Every Problem Is Hidden" and "Problems Are Not Available";
    - References: "No References Yet" with Shift+F12.
  - **Test Results has a pre-run state:** "No Test Results Yet" with Run All Tests. It used to say "0 failing tests" (`hf-results-prerun-before/after.png`). After a run the header says "No failing tests", "1 failing test" or "N failing tests". With no test selected, the body is a centred "No Test Selected".
  - **Generate's options wrap.** A long flag (`--merge-with-existing-context`) goes under its label instead of past the column's edge (`hf-generate-options-before/after.png`).
  - **Panel headers are at normal weight:** the Elixir Toolchain doctor, New Project, Refactor and Generate. "Copy Diagnostics" no longer reads as a heading.
  - **Packages rows show their actions on hover** (ADR 1046). The requirement and the lock are readable at 1440×900, where they were cut to "locked 1…" (`hf-packages-before/after.png`). Each row's tooltip has the full text.
  - **Changes says "No Changes" once**, as a centred empty state: "The working tree matches HEAD. Edits show here, ready to stage and commit." The "No changes" summary line is gone. Row tooltips name their keys (Enter, Space, Delete).
  - **Show commands move the keyboard into the panel** (ADR 1044, with what IntelliJ, VS Code, Zed and Xcode do).
    - This covers Show Tests, Show Changes, Toggle Problems, Show Run Dock, Show Test Results, Show Console and Show Calls, and clicks on a sidebar icon or a dock tab.
    - Show References keeps the editor's focus. Escape returns to the editor (ADR 1020).
    - Journeys: `learn-elixir` waits for the Tests view's focus instead of clicking it; `credo` and `failure-cockpit` press Escape before typing in the editor.
  - **Tooltip audit** (ADR 1045). Every icon-only control has a tooltip, with its key where it has one. New tooltips: the diff's close button (Escape), the tab close button (Ctrl+W), Unpin Tab, Close Terminal, the environment row's remove button and the log row's copy button. Tree disclosure chevrons are excluded.
  - **Wording:** "Nothing Running" is the same in Console and Runtime. The restricted Debug text is one short sentence: "Debugging runs the project's code. Trust the folder first."
- **Found and fixed on the way:** with the pre-run state in, Show Test Results froze the window. The results panel called `active_run()`, which locks the shared run state, while it already held that lock. It now reads the active run first (ADR 0957's order).
- **Perf:** **`edit.input` is unchanged.** 12 order-swapped paired rounds of release builds, main f41093d against this branch. The in-app driver, 10k lines, llvmpipe under Xvfb, load 0.7–3.5.
  - Work p95: 0.39 against 0.38 frames, a paired median difference of −0.01 frames (IQR −0.02 to +0.01; budget 1.0). That is 6.5 against 6.3 ms.
  - Painted p95: 0.65 against 0.63 frames (paired −0.02).
  - 0 lost frames, and every run typed the same text.
  - `log.flood.frame` (the log row's copy tooltip changed), `cargo xtask perf-e2e --exe`, 2 paired rounds of 10 runs, load 0.9–3.4: p95 4.4 and 3.7 ms on main against 5.0 and 3.5 ms on the branch (budget 8). Eight frames a run make the p95 noisy; the quiet-host rerun had 2.2 ms. `log.flood.latency` p95 55.9/55.9 against 54.7/64.2 ms (budget 100).
  - `runtime-otp-lab-10k` (the Runtime header changed), 2 paired rounds of 5 runs, load 1.8–3.1: `runtime.refresh.full` p95 10.9/11.7 against 9.7/10.6 ms (25). `incremental` p95 4.0/4.5 against 5.2/4.3 ms (10). `full.drawn` p95 72.1/71.1 against 69.3/74.0 ms (no budget).
  - The Supervision graph's layout and `runtime.graph.*` were not touched or rerun (batch G).
  - No budget change.
- **Checks** (Linux):
  - ide-ui clippy (`-D warnings`, with and without the driver feature) and tests in Docker: 296 passed, 2 ignored;
  - journeys 13/13 and crash cases 8/8 (with `mid-credo-deps`), redaction pass both;
  - fmt; `perf check-budgets` (45); xtask tests (77); `check-hot`; `known-limitations` (regenerated, `--check`); `cargo deny check`; `check-macos`; Windows xwin clippy for ide-ui.
- **No protected-file changes. No helper change.** Every commit builds (`cargo check` of ide-ui with the driver feature, and of xtask, at each commit).
- **U-01 open items after hardening F** (the design pass; images under `docs/demo/img/`, other views at the size and theme given):
  - **Not done:**
    - The Runtime header's "…" sits at the end of the row, not right after the last field shown (`hf-runtime-header-after.png`).
    - At 1280×720 the debugger's Breakpoints tab cuts the end of a long location, e.g. "product_controller.ex:7" (1280×720 dark, Breakpoints).
    - At 1280×720 a Packages row with a long name still cuts its lock text, e.g. `phoenix_live_reload ~> 1.2 · locked 1…`. The tooltip has it all.
    - Generate's field hint "Array items: string, integer, boolean, decimal, floa…" is cut at 1440×900 (`hf-generate-options-after.png`).
    - The Keys sheet says "Keys for Workspace" when the window itself has the keyboard (no panel focused).
    - The Supervision graph opens at 1440×900 with nodes past the right edge, under the inspector. It is not fitted to the view on first show (batch G's area: the graph's layout).

## 2026-12-23 — Lead: hardening batch F merged

- **Merged `ticket/hardening-f`** (ADRs 1040–1046). All 11 U-01 items batch E left open are fixed.
  - Crowded headers drop whole fields, with the rest in a tooltip.
  - Debug and Tests show Restricted Mode up front.
  - The debugger's side tabs overflow into a menu.
  - Dock empty states are centred and show the next action and its key. Test Results has a pre-run state.
  - Show commands move focus into their panel.
  - Every icon-only button has a tooltip.
  - Packages row actions appear on hover.
  - Changes has one empty state.
- **Handed to batch G:** the Supervision graph isn't fitted to the view the first time it's shown (at 1440×900, nodes sit under the inspector).
- **Checks:**
  - fmt, check-budgets (45), xtask tests (77), check-hot, known-limitations `--check`, cargo deny and helper `--check` pass.
  - ide-ui clippy and tests in Docker: 296 passed, 2 ignored.
  - The merged tree is identical to the branch head (411fc09), so the agent's runs stand: journeys 13/13, crash 8/8, check-macos, Windows clippy, and `edit.input` paired −0.01 frames.

## 2026-12-23 — Hardening batch G: memory outside the heap and the graph layout's margin (ADRs 1060, 1061, 1065)

- **Memory: what grew.** The lead's 2-hour soak had anonymous RSS going 100 → 416 MiB while the live heap stayed flat (ADR 1061's context).
  - **Measured by mapping** (ADR 1060). The soak now starts the IDE with `GLIBC_TUNABLES=glibc.mem.decorate_maps=1` (glibc 2.39 names its mappings). At each sample it sums `/proc/<pid>/smaps` by kind: the main arena, thread arenas, large blocks, stacks, other anonymous memory, shared, file-private. That goes to `smaps.csv`, and `smaps-growth.txt` lists the mappings that grew most. The report adds a table by kind, the thread-arena count and the slopes of each hour.
  - **Found:** about 94 % of anonymous memory was glibc heaps in **103 thread arenas**. glibc allows 8 per core (128 here), and the IDE's ~75 threads, plus short-lived ones, had each taken one. Memory outside malloc (GPU and renderer buffers, the JIT, libraries' pools) was 1 MiB and flat; stacks 2 MiB. `malloc_trim` returns only whole free pages, so each arena kept its part-used pages, and transient work landing in a different arena each time crept up.
  - **The fix** (ADR 1061): `mallopt(M_ARENA_MAX, 2)` as the first statement of `main`, glibc only. It logs `memory: malloc arenas limited to 2`. A `MALLOC_ARENA_MAX` or `glibc.malloc.arena_max` in the environment wins. Rejected: 4 arenas (still 30 MiB/h), 1, periodic trims, another allocator (mimalloc or jemalloc: too large for the hardening window), bounding caches (the live heap was flat).
  - **40-minute soaks**, the same binary with the limit set through `GLIBC_TUNABLES`: anonymous slope 90.7 MiB/h by default (RSS 92.3, fail), 30.3 with 4 arenas, **−0.8 with 2**. Live heap 0.0–4.5 MiB/h in all three.
  - **No performance cost.** These were release builds in rotating rounds at loads 0.3–8.
    - `edit.input` work p95 was 0.37 frames, median of 8 runs, for the default, 2, 4 and the first `mallopt` build alike. Painted p95 was 0.61–0.62 and no frames were lost.
    - Idle on phoenix-with-deps was 221–225 MiB RSS against 227 by default, and anonymous 65.5–66.5 against 67.9–68.6 MiB.
    - Cold `index.workspace.cold` and `workspace.tree.cold` on every core were the same within run-to-run spread.
  - **`soak.anon_slope` is judged** at 64 MiB/h on Linux; macOS reports it. The TOML for `perf/budgets.toml` and `fixtures/manifest.toml` is proposed in ADR 1060.
  - **The 2-hour soak** on this branch (`--minutes 120`, debug build, hexpm on phoenix-with-deps, warm-up 1440 s) **passes**, beside the lead's run of main:
    - anonymous RSS after the warm-up stayed at 105 MiB (97–156), against 100 → 416 MiB;
    - after the warm-up, RSS 1.3 MiB/h, anonymous 1.4, live heap 0.8 (lead: 47.3, 46.0, 0.8);
    - hour 1 (1440–3600 s): RSS −0.4, anonymous −0.4, heap 1.6 MiB/h (lead: 104.6, 96.5, 1.2);
    - hour 2 (3600–7200 s): RSS −1.3, anonymous −1.7, heap 0.7 MiB/h (lead: 36.4, 37.2, 0.4);
    - 244 cycles, 81 test runs cancelled, 1 thread arena throughout; handles, threads and owned processes flat; no lost edits; redaction pass.
    - It ran 845142a's build. The head adds the graph's first-view width and a report table fix, which the soak does not reach.
- **`runtime.graph.layout`: noise, not a regression** (ADR 1065).
  - The graph's code did not change between 0dac4d2 and main. The lead's own 5 runs of one binary had p95 1.8 ms in runs 1–2 and 4.0–4.3 in runs 3–5.
  - Paired rotations of release builds were 0dac4d2, main and this branch, 2 runs a round, 15 rounds in all, load beside each in the ADR. 0dac4d2 and main reached 2.8–4.0 ms in some rounds and 1.8–1.9 ms in others.
  - The driver's CPU-time p95 equals its wall-time p95, so the tail is slower work, not waiting for a core. The host's `powersave` governor (0.8–4.8 GHz) and shared caches make whole runs fast or slow.
  - **Margin restored anyway.** A refresh matched every new node to the old model three times by key (flashes, fades, the animation). `GraphModel::match_old` now does it once, in walk order: it guesses the node after the last match, checks the key, and asks the map only on a miss. Adopting fell from 0.51–0.67 ms p50 to 0.27–0.45 ms. Layout p95 was 1.4–1.5 ms in 2 of 3 rounds and 2.9 ms in the third, against main's 1.9 ms. `runtime.graph.frame` p95 was 1.4–1.8 ms (budget 8).
  - **Budget unchanged** at 4 ms: on this host a p95 near 4 ms is the host. Rerun the scenario before reading it as a regression.
- **The Supervision graph's first view** (batch F's item).
  - **Reproduced** on the journey's path at 1440×900, with the Files sidebar, the Console dock and the inspector open. The 27-node graph needed zoom 0.51 to fit whole, under the 0.6 floor, so it opened at 80 % from its top left and the workers' column ran off the right edge (`docs/demo/img/hg-graph-first-view-before.png`).
  - It now opens as wide as the canvas when the whole graph would be too small to read: every level is in view and the rows scroll (67 % here, `hg-graph-first-view-after.png`). It stays at 80 % for graphs too wide even for that.
  - It is fitted again when the canvas changes size, until the user moves the camera.
  - Nothing runs on a refresh's path.
- **Checks** (Linux):
  - ide-ui clippy (`-D warnings`, with and without the driver feature) and tests in Docker: 299 passed, 2 ignored.
  - Journeys 13/13 and crash cases 8/8, redaction pass both, on the final binary and on the one before.
  - fmt; `perf check-budgets` (45); xtask tests (81) and clippy; `check-hot`; `known-limitations` (regenerated, `--check`); `cargo deny check`; `check-macos`; Windows xwin clippy for ide-ui and xtask.
  - Every commit builds.
- **Proposed protected-file changes** (lead): `soak.anon_slope` in `perf/budgets.toml` (Linux, phoenix-with-deps, 64 MiB/h) and in phoenix-with-deps' budgets list in `fixtures/manifest.toml`. The exact TOML is in ADR 1060. No other protected file. No helper change.
- **Upstream:** nothing found in GPUI or gpui-kit. The arenas are glibc's defaults, and the graph's time is Iridis's own.
- **U-01 open items after hardening G** (the design pass; the graph's first view is fixed, the rest as batch F left them):
  - **Not done:**
    - The Runtime header's "…" sits at the end of the row, not right after the last field shown (`hf-runtime-header-after.png`).
    - At 1280×720 the debugger's Breakpoints tab cuts the end of a long location, e.g. "product_controller.ex:7" (1280×720 dark, Breakpoints).
    - At 1280×720 a Packages row with a long name still cuts its lock text, e.g. `phoenix_live_reload ~> 1.2 · locked 1…`. The tooltip has it all.
    - Generate's field hint "Array items: string, integer, boolean, decimal, floa…" is cut at 1440×900 (`hf-generate-options-after.png`).
    - The Keys sheet says "Keys for Workspace" when the window itself has the keyboard (no panel focused).
    - The Supervision graph's minimap covers the bottom-right corner of the canvas, over nodes when the graph is taller than the view (`hg-graph-first-view-after.png`).

## 2026-12-23 — Lead: hardening batch G merged

- **Merged `ticket/hardening-g`** (ADRs 1060, 1061, 1065).
  - **Memory:** the growth outside the live heap was glibc spreading allocations over 103 thread arenas; `malloc_trim` cannot give back pages that are only partly used. Iridis now limits glibc to 2 arenas at the start of `main` (Linux, glibc only); a limit set in the environment wins.
    - 2-hour soak: anonymous RSS stayed at 105 → 105 MiB, against 100 → 416 MiB on main. RSS, anonymous and heap slopes were 1.3, 1.4 and 0.8 MiB/h (main: 47.3, 46.0 and 0.8).
    - No change to `edit.input` (0.37 frames) or idle memory (221–225 MiB).
  - **Soak:** sums `/proc/<pid>/smaps` by kind of mapping, reports slopes for each hour, and judges the anonymous slope on Linux.
  - **Graph layout:** the 4.0 ms reading was noise, not a regression. The graph code is identical to 0dac4d2, which shows the same spread on the powersave governor. A refresh now matches old nodes in one ordered pass, so layout p95 is 1.4–2.9 ms. The 4 ms budget stays.
  - **Graph first view:** it fits the graph's width when the whole graph would be too small to read, and refits when the canvas resizes until the user moves the camera.
- **Applied ADR 1060's protected changes:** `soak.anon_slope` (64 MiB/h, Linux) in `perf/budgets.toml` (now 46 budgets), and in phoenix-with-deps' budgets in `fixtures/manifest.toml`.
- **Checks:**
  - fmt, check-budgets (46), xtask tests (81), check-hot, known-limitations `--check`, cargo deny and helper `--check` pass.
  - ide-ui clippy and tests in Docker: 299 passed, 2 ignored.
  - The agent's runs on the same code: journeys 13/13, crash 8/8, check-macos and Windows clippy.
- **Still open (U-01):** the graph's minimap covers nodes in the canvas's bottom-right corner when the graph is taller than the view.

## 2026-12-23 — Lead: hardening window, Linux side done

- **Release notes** (`docs/alpha/release-notes.md`) gain three items from the hardening batches:
  - memory and handles stay flat over a 2-hour working session (Linux);
  - keyboard reach: the Show commands move focus, Escape returns to the editor, and icon buttons have tooltips;
  - Restricted Mode offers Trust Folder… up front in the views that would run code.
- **Known limitations:** regenerated, and `--check` passes.
- **ADR 0711's hardening window, done on Linux:** the 2-hour soak (passed twice: main, then batch G with flat anonymous RSS), the quiet-machine `edit.input` rerun, and batches A–G. Known limitations and the release notes are current.
- **Waiting on the founder's machines:**
  - journeys and crash cases on macOS (`cargo xtask journeys` and `crash` on the Apple Silicon Mac, see `docs/testing/journeys-and-soak.md`);
  - journeys on Windows (builds there, but the reaping checks are skipped; crash and soak need Unix);
  - the per-feature macOS and Windows checks in the demo READMEs.
- **Still waiting on founder decisions:** F-01 (signing), F-02 (name and licence) and the tester list.

## 2026-12-24 — Lead: issue mining from other IDEs (ADR 1100)

- **At the founder's suggestion,** three read-only research passes went through other IDEs' issue trackers for bug classes Iridis could share. Catalogues and status are in `docs/testing/issue-mining/`. Between them they hold 171 classes; about 5,100 issue titles were scanned and 460 read in full.
  - VS Code, ElixirLS and Expert: 50 classes.
  - Zed (issue text only) and VSCodeVim: 66.
  - JetBrains YouTrack and intellij-elixir: 55.
- **Found and confirmed** (the three passes found these independently; probes reproduced them on scratch copies):
  - A failed save truncates the file in place, through the same fallback in five writers.
  - Two overlapping saves can leave the older text on disk.
  - Saving through a symlink replaces the link.
  - A second instance claims the first one's recovery snapshots.
  - Settings reset to defaults on a file Iridis can't parse.
  - Reloading a file changed on disk wipes the cursor and undo.
  - Expert 0.2.6 runs `mix deps.get` on the user's lockfile.
  - Vim macros don't stop on a failed motion, and a long run can't be undone.
  - Option and AltGr characters are broken in Vim normal mode and the terminal.
- **Batches:** H (file safety), I (language server and Expert) and J (delete to trash with Undo, at the founder's request) are running. K (editor and Vim mode) and L (Mix, toolchain, processes and git) are queued. The checks for the founder's Mac and Windows are listed in the README.

## 2026-12-24 — Hardening batch J: delete to the system trash, with Undo (ADRs 1090–1093)

- **Founder request:** "move deletes to the system trash and allow undo if possible".
- **Trash** (ADRs 1090, 1091). `ide-fs::delete` is now the only module that deletes, trashes or restores. It has `DeleteRequest::trash`, `DeleteRequest::delete_permanently` and `Trash::restore`, the last with `RestoreTo::{Original, Beside}`.
  - **Linux:** the freedesktop.org Trash spec 1.0, written in-crate.
    - The home trash is used on the home's device. Elsewhere it is `$topdir/.Trash/$uid`, used only when `.Trash` is sticky and not a symlink, then `$topdir/.Trash-$uid`, made 0700 and owner-checked.
    - The `.trashinfo` is created first (O_EXCL), then the item is renamed with `RENAME_NOREPLACE`. `Path` is percent-encoded (relative to the topdir in a topdir trash) and `DeletionDate` is local time. Name clashes become `.2`, `.3`.
    - Nothing is copied across devices: `EXDEV` means "no trash here".
  - **macOS:** `NSFileManager trashItemAtURL:resultingItemURL:error:`; restore renames the resulting item back.
  - **Windows:** `IFileOperation` with `FOFX_RECYCLEONDELETE`, on fixed drives only. A progress sink gives the `$R…` path; restore renames it back and removes `$I…`.
  - **No new crates.** `Cargo.lock` gains edges only: `libc` and `rustix`'s `process` feature (Linux), `objc2` and `objc2-foundation` (macOS, features gpui already enables), and `windows` and `windows-core` 0.62 (Windows). The `trash` crate was rejected: it has no restore on macOS, `delete` returns no item, restore needs a list of the whole trash, and on Linux it adds a time-zone stack.
  - Symlinks go to the trash as links; their targets are never touched.
- **Files view** (ADR 1092).
  - **Move to Trash** (Del, ⌘⌫ on macOS) asks nothing. The status bar says "Moved money.ex to the Trash" with an accent **Undo** for 10 s (`docs/demo/img/hj-trash-moved.png`).
  - **Undo** works from Ctrl/Cmd+Z in the `FileTree` key context only, from Edit → Undo on macOS while Files has focus, from the notice, and from the palette's **Undo Move to Trash**. The editor's Ctrl/Cmd+Z stays in its own context, and a test checks that neither key reaches the other.
  - **Delete Permanently…** (Shift+Del, ⌥⌘⌫) keeps the counted dialog and says "This cannot be undone." The same dialog opens when an item can't go to the trash (no trash on that drive, another device, permissions), saying why first.
  - **Tabs** of a deleted file, or of the files under a deleted folder, close and are kept with their text, unsaved changes and undo history, for the last 20 deletes, 10 minutes each. Undo reopens them in place (`hj-trash-restored.png`). The restored file's disk stamp matches, so it doesn't read as an external change.
  - **Restore conflicts:**
    - When the original path is taken again, the user is asked: **Keep Both** ("money (restored).ex"), **Replace** (what is there goes to the trash, undoably), or **Cancel**.
    - When the trash was emptied, the kept tabs come back marked deleted on disk, so no unsaved text is lost.
- **Git Discard** (ADR 1093, VSC-19). Untracked files go to the trash with the same Undo. The set is exactly what `git clean -f -d` would remove (a `git clean -n -d` dry run), so ignored files and nested repositories stay. Tracked changes are discarded as before. Anything that can't go to the trash is asked about as Delete Permanently.
- **Tests:**
  - `ide-fs/tests/trash.rs` (12, Linux, scratch trash only):
    - a file, a folder, and file and folder symlinks;
    - names with spaces, Unicode, `%`, `#?&=` and a leading dot;
    - name clashes;
    - a taken path, restore beside and "(restored 2)";
    - an emptied trash; a missing parent made again;
    - fake topdirs (`.Trash-uid`, a non-sticky `.Trash` ignored, a sticky `.Trash/uid`, a symlinked `.Trash` refused);
    - a read-only topdir that leaves no info file and then deletes permanently;
    - a real tmpfs trash on `/dev/shm`.
  - Unit tests for percent-encoding, the info format, numbering and the Windows record name.
  - `ide-git` `discard_moves_untracked_work_to_the_trash`, plus the C-quote parser.
  - ide-ui:
    - the undo stack's bound and window;
    - the messages;
    - kept tabs following a restore beside;
    - `undo_in_files_and_undo_in_the_editor_never_cross`;
    - the macOS labels.
  - GUI journey **`trash-undo`** (`xtask/src/journeys/trash.rs`):
    1. With an unsaved edit, Del in Files closes the tab, and the file is in the scratch trash with its `.trashinfo`.
    2. Ctrl+Z in Files brings back the file and the tab with its text, Files keeps focus, and after 1.5 s there is no conflict or deleted-on-disk mark.
    3. Ctrl+Z in the editor then undoes text only.
    4. Ctrl+Z in another tab never undoes a delete, and the palette's Undo does.
  - Every journey app now gets its own `IRIDIS_TRASH_DIR`, so the user's trash is never reached.
- **Checks** (Linux):
  - fmt;
  - `perf check-budgets` (46), xtask tests (81), `check-hot`, `cargo deny check`;
  - ide-fs and ide-git tests (117) and clippy;
  - ide-ui clippy (with and without the driver feature), xtask clippy, ide-ui tests in Docker: 304 passed, 2 ignored (main 299);
  - journeys 14/14 (the 13 and `trash-undo`) and crash cases 8/8, redaction pass both;
  - `known-limitations` (regenerated, `--check`);
  - `check-macos` (workspace and runtime-shaders passes);
  - Windows xwin clippy for ide-fs, ide-git and ide-ui.
- **No protected files changed.** Nothing proposed.
- **B-03 open items after hardening J** (file operations: delete to the trash, Undo):
  - **Not done:**
    - Redo of an Undo in Files (Ctrl+Shift+Z there does nothing).
    - The restored item isn't selected in the tree; it appears unselected at the next refresh.
    - Finder's Put Back isn't offered for items Iridis moved to the Trash on macOS (as with VS Code). Undo in Iridis works, or drag the item out of the Trash.
    - Undo lasts for the last 20 deletes, 10 minutes each, and ends at quit. After that the item is still in the system trash, but the kept tabs' unsaved changes are gone.
    - The macOS and Windows trash code has only been type-checked and linted from Linux. The demo READMEs' check steps cover running it.

## 2026-12-24 — Lead: batch J merged (delete to the trash, with Undo)

- **Merged `ticket/trash-undo`** (ADRs 1090–1093), the founder's request.
  - Delete in Files moves the item to the system trash with no dialog, and the status bar offers Undo.
  - Ctrl/Cmd+Z in Files, Edit → Undo or the palette restores it, and reopens its tabs with their unsaved text and undo history.
  - The editor's undo and the tree's undo never cross.
  - Where there's no trash, Iridis asks before deleting permanently.
  - Git Discard sends untracked files to the trash.
  - The trash is written in-crate on Linux (freedesktop spec), and uses the OS API on macOS and Windows. No new crates.
- **macOS and Windows:** the trash code has been type-checked and linted for both but never run. Check steps are in the demo READMEs, under "Delete to the Trash and Undo (hardening J)".
- **Checks:**
  - The merged code is identical to the branch head (e1e15f0), apart from docs. The agent's runs stand: ide-ui 304 passed and 2 ignored, journeys 14/14 (with `trash-undo`), crash 8/8, check-macos, and Windows clippy.
  - Lead, in a fresh target: fmt, check-budgets (46), known-limitations `--check`, cargo deny, xtask tests (81), ide-fs and ide-git tests (117).

## 2026-12-24 — Hardening batch I: the language-server client and Expert (ADRs 1080–1086)

- **Hardening batch I** (ADR 0711's window: no new features), on branch `ticket/hardening-i`, awaiting review. Each class got a test that fails on main before its fix, or evidence that it is covered.
  - **EXP-01, Expert writes `deps/` and `mix.lock`** (ADR 1080). Expert 0.2.6 runs `deps.get` in the user's project on every engine start when `hex.pm` resolves (#1066). Expert now starts with `ERL_INETRC` pointing at `{lookup, [file]}.`, so `hex.pm` does not resolve, and the engine logs "dependencies will not be fetched". The gated `expert_leaves_deps_and_lock_alone` passes: the lock is byte-identical and `deps/` stays empty. The run with the mitigation removed was refused by the agent's sandbox; the command to run it is in the ADR. Bump at the first stable release with PR 1067; the ADR has the checklist. The pinned version is unchanged.
  - **EXP-07, leaked environment** (ADR 1081, `ide_mix::child_env`). No toolchain child inherits `ERL_ROOTDIR`; on main it broke every Mix job with `erlexec: not found`. Expert also drops `ERL_LIBS`, `ERL_*FLAGS`, `ERL_INETRC`, `RELEASE_*`, `HEX_API_KEY`, and `MIX_*` except `MIX_DEPS_PATH`, `MIX_EXS` and `MIX_TARGET`. Tests: `children_never_inherit_erl_rootdir` (fails on main), `expert_policy`, and the gated `leaked_environment_does_not_reach_expert`.
  - **EXP-03, stuck or looping Expert** (ADR 1082). A watchdog on the session thread raises "Expert looks stuck. Restart?" in the status bar, with the reason in its details, in four cases: progress quiet for 10 min, 3 requests in a row unanswered, the same build started 6 times in 2 min with no edit, or a core at 90 % for 3 min with nothing in progress. Fake-server tests cover each case and a healthy server.
  - **EXP-05, one bad item fails the whole message.** Diagnostics, completion items, locations and code actions now decode one by one; a malformed item is dropped and logged. `one_malformed_item_drops_only_itself` fails on main.
  - **EXP-09, EXP-10, EXP-11: covered.** New scripted-server tests pass on main: open documents are replayed at their current version after a restart, diagnostics for an older version are dropped, and server requests are answered without blocking the read loop.
  - **EXP-04, formatting from a drifted copy** (ADR 1083). Edits must keep the word multiset and the bracket balance, otherwise they are discarded (`OutOfSync`), the document is resent, and the file is formatted by `mix format`. Measured against Elixir's own formatter on 4,066 pairs: no false rejection, and 93 % of doubled or dropped lines caught. `format.time` p95 is 7.3 ms on 10k lines (5.3 ms without the check). A first version that parsed the result cost 111 ms and was dropped. The new drift test fails without the check.
  - **EXP-02, completion after non-ASCII text.** The client converts columns to UTF-16 correctly both ways (`completion_and_hover_positions_after_non_ascii_are_utf16`). The empty list is Expert's bug, #1068: fixed by #1069, but in no stable release yet. A hover error in HEEx comments with mixed alphabets is #1021.
  - **EXP-06, toolchain change** (ADR 1084). A re-resolution that gives a different toolchain now reopens the project's services. On main, Expert stayed on the old Elixir and test runs waited on "Preparing" for good. A removed install is noticed on a re-probe, a crash or Restart Expert. Test: `toolchain_changes_are_told_apart`.
  - **ELS-01, the folder is not the Mix root** (ADR 1085). Mix projects up to three levels below the folder are offered as "Open services/api". The search skips `deps`, `_build`, hidden folders and links, and stops after 2000 folders. Expert is no longer started bare beside them. Test: `mix_roots_below_a_monorepo`.
  - **ELS-02 and IEX-17, `.formatter.exs` inputs** (ADR 1086). Format on save leaves alone files that `inputs`, `excludes` or an umbrella app's own inputs keep out. Format Document still formats them. The gated `inputs_agree_with_mix_format` agrees with real `mix format` on all 8 files. Plugins whose dependencies are not compiled were already reported (covered).
- **Batch H's area:** not touched. The format-on-save change is in `workspace_format.rs`, before the save it already asked for.
- **C-04 open items after hardening I** (Expert 0.2.6's own bugs, with upstream links):
  - **Not done:**
    - Completion returns nothing when a non-ASCII character comes earlier on the line ([expert-lsp/expert#1068](https://github.com/expert-lsp/expert/issues/1068), fixed upstream in [#1069](https://github.com/expert-lsp/expert/pull/1069), not yet in a stable release).
    - Hover can fail in HEEx comments that mix alphabets ([expert-lsp/expert#1021](https://github.com/expert-lsp/expert/issues/1021)).
    - Expert offers no Hex package or version completion in `mix.exs`: it is kept off the network so that it cannot change `mix.lock` ([expert-lsp/expert#1066](https://github.com/expert-lsp/expert/issues/1066), fixed upstream in [PR 1067](https://github.com/expert-lsp/expert/pull/1067), not yet in a stable release).
    - Expert does not fetch dependencies: with unfetched dependencies it reports Mix's "unchecked dependencies" until you run Mix: Get Dependencies.
    - An engine start that times out leaves Expert's progress running for good ([expert-lsp/expert#1057](https://github.com/expert-lsp/expert/issues/1057)), and an incomplete `else do:` can send the indexer into a compile loop ([#1032](https://github.com/expert-lsp/expert/issues/1032)). Iridis now says "Expert looks stuck. Restart?" but cannot fix either.
    - A Mix project four or more levels below the opened folder is not offered; open it with Open Folder….
- **C-07 open items after hardening I:**
  - **Not done:**
    - Format on save reads `.formatter.exs` without running it: a computed `inputs` (built with `Path.wildcard`, say) formats every file on save, as before.
    - Formatter plugins that change words (Styler's rewrites) make Expert's edits look out of sync: those files are formatted by `mix format` instead, a little slower.

## 2026-12-24 — Lead: batch I merged (language server and Expert)

- **Merged `ticket/hardening-i`** (ADRs 1080–1086).
  - **EXP-01:** Expert 0.2.6 no longer runs `deps.get` on the user's lockfile. Each Expert spawn gets an `ERL_INETRC` that resolves names from the hosts file only, so its hex.pm gate fails closed. The pinned version is unchanged. Bump at the first stable release that has PR 1067.
  - **EXP-07:** a toolchain child never inherits `ERL_ROOTDIR`, and Expert gets a scrubbed environment.
  - **EXP-03:** a watchdog detects a stuck Expert.
  - **EXP-04:** format edits from a drifted copy are discarded, and the document is resent.
  - **EXP-05:** one malformed LSP item drops only itself.
  - **EXP-06:** a toolchain change reopens the project's services.
  - **ELS-01:** Mix projects below the opened folder show as "Open …" links, and Expert stays off without a root `mix.exs`.
  - **ELS-02, IEX-17:** format on save respects the `inputs` and `excludes` in `.formatter.exs`.
  - **Covered by new tests:** EXP-09, 10 and 11. **Immune client-side:** EXP-02.
- **Lead change:** `MIX_EXS` is removed from Expert's environment too (ADR 1081 note). A value left in the IDE's environment would point Expert at another project.
- **EXP-01 negative control not run.** Turning the mitigation off would let Expert contact hex.pm, which the rules forbid. Expert's own log line ("Could not connect to hex.pm, dependencies will not be fetched") shows the gate closing.
- **Windows check for the founder:** Expert starts and completes normally. The hosts-file-only resolver must still find `localhost` on Windows.
- **Upstream issues worth filing (founder's call):** Expert's engine spawn doesn't scrub `ERL_ROOTDIR`; a stable release with PR 1067; a setting to turn off the engine's network work.
- **Checks:** run with batch H on the combined tree (next entry).

## 2026-12-24 — Hardening batch H: save-path integrity (ADRs 1070–1079)

- **Classes closed.** These are from issue mining (ADR 1100). Each has a test that failed on main and passes now; `docs/testing/file-safety.md` lists what each test proves.
  - **A failed save destroyed the file** (VSC-02, JB-01). Seven writers had their own "temp, fsync, rename", and five fell back to truncating the target after any error. Under a 32,768-byte size limit, an 88,000-byte file saved as 90,000 bytes became the first 32,768 bytes of the new text. For Replace in Files and `mix.exs` no buffer held the text.
    - Now one crate, `ide-write` (ADR 1070), does every write: a unique temporary file, `fsync`, rename, folder `fsync`. It writes in place only from a synced full copy, when renaming would lose a hard link, an owner or an attribute, or the rename is refused (Windows sharing violations, after retries).
    - A failed save keeps the tab dirty: "Couldn't save money.ex: the disk is full." and "Your edits are still in the editor."
    - Moved to it: editor saves, conflict-checked writes, Replace in Files, Hex `mix.exs` edits, generators and refactorings, git discard, shell profiles, run configurations, settings, the keymap import.
  - **Overlapping saves left the older text** (VSC-01, JB-02). Main had 596 bad results in 300 rounds.
    - There is now one save in flight per document, through a gate in `ide-doc` (ADR 1073). An older save never lands last, repeated Ctrl+S presses coalesce, and a save never conflicts with the document's own last write.
    - Ctrl+S then quit waits for the save, without asking about unsaved changes. A run after `:w` waits too.
  - **Saving through a symlink replaced the link** (VSC-03, JB-08, ZED-02). The link's target is written now, and the link stays a link. A dangling link creates its target. On Linux and macOS, hard links, owner, group, mode and extended attributes (Linux ACLs, Finder tags) survive (ADR 1071).
  - **Read-only files** (JB-15): the save is refused untouched, with **Make Writable and Save** and **Cancel**. Replace in Files lists them as "read-only: make it writable to replace".
  - **Stamps** (VSC-06, JB-04; ADR 1072):
    - They come from the bytes read through one handle (main stamped a 61,440-byte read as 0 bytes).
    - Whole-second modification times (FAT, HFS+, SMB) no longer hide a same-length change.
  - **Save All and the save before a run** happen off the UI thread (JB-12, ADR 1074). The run starts once every file is on disk.
  - **A second Iridis took the first one's unsaved text** (VSC-05, JB-03). Recovery snapshots now go in one locked folder per running Iridis, and triage takes only folders whose owner is gone (ADR 1075).
  - **Settings were reset** by a build that couldn't read them (JB-05). Now such a file is kept, copied to `settings.txt.bak`, and a notice says so at start. Changes take a cross-process lock (ADR 1076).
  - **One file under two paths** gets one tab: a link, its target, `a/../b` (JB-13, VSC-11; ADR 1077).
  - **Files over 64 MiB** ask before opening, with Open Anyway (VSC-04, ADR 1078).
  - **Focus-in rechecks open files** off the UI thread (JB-11). A watch on a file outside the tree is re-armed after an atomic replace (VSC-08; main missed the second replace; ADR 1079).
  - **Temporary file names** are unique per write and process (`.<name>.<tag>-<pid>-<seq>`, VSC-14).
- **Tests:**
  - `ide-write`: 12 fault tests and 2 unit tests. Full disk through `RLIMIT_FSIZE` in a child process, `StorageFull` and `QuotaExceeded`, a refused rename, an in-place write failing part-way, a hook before the rename, 8 concurrent writers, links (absolute, relative, dangling, a loop), hard links, a read-only file and folder, modes, groups, `user.*` attributes.
  - `ide-doc` `save_safety.rs`: 14 tests. 11 failed on main, 1 is new (JB-04, fails without the fix), and 2 drive the new gate through a hook.
  - Replace in Files: 3 tests, all failing on main.
  - The other writers: 2 tests each.
  - `ide-fs`: the watch re-arm (failing on main), JB-04, and a linked file listed in the tree.
  - `ide-ui`: settings ×3, recovery ×1, editor ×2.
  - ACL copying is untested here: this host has no `setfacl`. The attribute test checks the group and `user.*` attributes, and reports the skip.
  - GUI: the journey `save-then-quit` (a symlinked file, Ctrl+S, then quit at once) and the crash case `mid-save` (`SIGKILL` right after Ctrl+S on a 16 MB file: old or new text, whole). Main writes this file by rename too, so `mid-save` guards against a regression rather than failing on main.
- **Perf:**
  - **`edit.input` is unchanged.** 8 order-swapped paired rounds of release builds, main 0f1d8de against this branch: the in-app driver, 10k lines, llvmpipe under Xvfb in `iridis-linux-run:spike`, load 3.0–25.5 (other batches were building). Work p95 median 0.42 against 0.38 frames, a paired median of −0.03 (IQR −0.14 to +0.02; threshold 1.0). Painted paired −0.02. There were 0 lost frames, and every run typed the same text.
  - **Save latency** goes up by the folder `fsync`, off the UI thread. Release, ext4, two interleaved rounds at load 20, p50/p95:
    - 10 KB: main 1.75/4.17 and 2.28/7.35 ms, branch 3.14/6.18 and 4.28/9.24 ms;
    - 1 MB: main 4.67/5.91 and 7.74/12.48 ms, branch 6.10/8.49 and 9.75/15.52 ms.
  - **Save All of 20 × 50 KB:** main blocked the UI thread for 44.2/50.8 and 65.9/77.9 ms. The branch's UI thread spends 0.006 ms making the jobs, and the worker takes 75–107 ms p50.
- **Checks** (Linux):
  - ide-ui clippy (`-D warnings`, with and without the driver feature) and tests in Docker: 305 passed, 2 ignored.
  - Journeys 14/14 (with `save-then-quit`) and crash cases 9/9 (with `mid-save`), redaction pass both, on the final binary.
  - Workspace tests without ide-ui: 0 failed. The race and fault suites ran 5 times in a row: 1,500 stress rounds, 0 failures.
  - fmt; `perf check-budgets` (46); xtask tests (81) and clippy; `check-hot`; `known-limitations` (regenerated, `--check`); `cargo deny check`; `check-macos`.
  - Windows xwin clippy with `--all-targets` for ide-write, ide-doc, ide-fs, ide-search, ide-mix, ide-hex, ide-git, ide-toolchain, ide-ui and xtask.
  - Every commit builds.
- **ADRs:** 1070 (the safe writer), 1071 (links, hard links, owners, attributes, Windows), 1072 (stamps), 1073 (one save in flight), 1074 (Save All off the UI thread), 1075 (recovery per instance), 1076 (settings), 1077 (one tab per real file), 1078 (large files), 1079 (focus recheck and watch re-arm). There are no protected-file changes, and none are proposed.
- **B-06 open items after hardening H** (saving and external changes):
  - **Not done:**
    - Temporary files left by a crash mid-save (`.<name>.iridis-save-<pid>-<n>`) are not swept (JB-17). After a failed in-place write the kept file may be the only copy of the text, so a sweep needs a review step.
    - A file in a folder Iridis can't create files in is not saved (it would have to be written in place with no full copy elsewhere); Vim writes such files in place.
    - On macOS a file's ACL is not carried over by a save; on Windows its ACL, alternate data streams and hidden or system attribute are not either.
    - A settings change is not saved while `settings.txt` has a header this build can't read.
    - A file over 64 MiB opens whole after Open Anyway; there is no paged read-only view.
    - Two windows started at the same moment after a crash can both offer the same held snapshot.
- **Mac and Windows checks for the founder:** "File safety" in `docs/demo/README-macos.md` (a symlinked file, a Finder tag, a case variant, iCloud Drive, read-only and locked files, a hard link, two windows) and `README-windows.md` (a file held by another program, the read-only attribute, a full drive, two windows, settings from a newer build).

## 2026-12-24 — Lead: batch H merged (file safety); checks for H, I and J together

- **Merged `ticket/hardening-h`** (ADRs 1070–1079).
  - Every writer of a user's file goes through the new leaf crate `ide-write`: a unique temp file, fsync, rename, then fsync of the folder. It never truncates first. It writes in place only from a synced full copy, and only for a hard link, owner or attribute, or a rename Windows refuses.
  - One save in flight per document.
  - Symlinks are saved through to their target.
  - Read-only files are refused, with "Make Writable and Save".
  - Stamps are taken from the bytes read, and whole-second mtimes aren't trusted.
  - Recovery snapshots are kept per instance.
  - A settings file this build can't read is kept and backed up, never overwritten.
  - One tab per real path.
  - Save All runs off the UI thread.
  - Files over 64 MiB ask before opening.
  - Open files are rechecked on window focus, and watches are re-armed after atomic replaces.
  - New: the journey `save-then-quit`, the crash case `mid-save`, and `docs/testing/file-safety.md`.
  - **Not done:** JB-17, sweeping stale temp files, because a kept temp file may be the only copy of the text.
- **Combined tree (main + H + I + J), lead runs with touched sources:**
  - fmt, check-budgets (46), xtask tests (81), check-hot, known-limitations `--check`, cargo deny and helper `--check` pass.
  - Workspace tests excluding ide-ui: 1,218 passed, 0 failed, 132 ignored.
  - ide-ui clippy, with and without the driver feature, and tests: 310 passed, 2 ignored.
  - Journeys 15/15 (with `trash-undo` and `save-then-quit`). Crash cases 9/9 (with `mid-save`). Redaction passes in both.
  - check-macos, and Windows clippy for the 11 crates touched.
- **Perf, the agents' paired runs:** `edit.input` −0.03 frames (H). Save p95 is up 2–3 ms from the folder fsync, off the UI thread. Save All's UI stall went from 44–78 ms to 0.006 ms. `format.time` 7.3 ms p95 (I, budget 16).

## 2026-12-24 — Hardening batch L: Mix, toolchain, processes, terminal environment and git (ADRs 1120–1129)

- **Hardening batch L done on Linux** (ADRs 1120–1129), on branch `ticket/hardening-l`. No new features (ADR 0711); one palette command was added to recover from a crash (Git: Remove Stale Index Lock). Each class below has its verdict and test; "failed on main" means the test was run against main's code, or with the fix disabled.
- **Fixed (the test failed on main):**
  - IEX-01: asdf-elixir's `exec-env` gave each Elixir version its own `MIX_HOME`; Iridis ran `mix` without it and found no Hex. A trusted resolution now sources the plugin's script and keeps what it sets (ADR 1121). `toolchain::tests::asdf_exec_env_gives_children_the_versions_mix_home`: on main `MIX_HOME` was `None`.
  - JB-28, ELS-06: a start file that printed the fixed marker made the login-shell capture take its text as `PATH`; the marker is now unique to each run (ADR 1122). `noisy_login_shell_gives_the_exact_path` (OSC 1337, motd, a `read` prompt, a decoy): on main `PATH=/decoy/bin`. The catalogue's "Covered" was wrong: no test ran a login shell.
  - IEX-10: a patched OTP's `OTP_VERSION` (`26.2.5.6 **`) did not match a declared `26.2.5.6`. `version::tests::otp_versions_as_installs_write_them` (on main `"26.2.5.6 **"`); `install_layouts_resolve_statically` (Homebrew HEAD keg, `Program Files`, kerl with a space).
  - ZED-36: `SHLVL` and `IRIDIS_*` reached terminal tabs (ADR 1123). `ide-term/tests/env.rs::terminal_children_start_without_shlvl_or_ide_settings`: on main "SHLVL reached the terminal".
  - JB-18: a stale `index.lock` gave a generic failure. Now `IndexLocked` with the path and whether git runs; Git: Remove Stale Index Lock removes it only when no git process runs and it is 5 s old (ADR 1124). `writes.rs::a_stale_index_lock_is_reported_and_removable`: on main `Other`. The crash case `mid-commit` now plants a stale lock and recovers through the command.
  - JB-24: under eol conversion one hunk staged the whole file, or the diff was one hunk (ADR 1120). `writes.rs::one_hunk_stages_one_line_under_every_eol_setting`, 20 cells: on main 8 cells "1 hunk in the diff" and 2 cells "30 30".
  - ZED-33: no stale message is ever restored (Iridis does not read `COMMIT_EDITMSG`), but a draft typed during a slow commit was wiped. Fixed (ADR 1125); the crash case `mid-commit` checks both the kept and the cleared box.
  - EXP-08: old Expert versions were never removed from the cache. Up to 8 folders holding only Expert's files go, once per process (ADR 1126). `provision::tests::old_versions_are_cleaned_and_the_pin_kept`.
  - ELS-10: with an unwritable PLT folder Problems showed Dialyxir's misleading last line ("Could not open …: no such file or directory"). Now Dialyzer's own reason, with the way out (ADR 1128). `lint::tests::an_unwritable_plt_folder_is_the_reason_given`; gated `lint.rs::an_unwritable_plt_folder_fails_fast_with_the_reason` (3.5 s). A stale PLT after an OTP change is Immune: Dialyxir names PLTs by version.
  - ZED-30: the diff of an untracked file was read whole before the binary check: a 512 MB file raised peak memory by 1.5 GB. Files over 32 MB are now "binary" without a read (ADR 1129). `writes.rs::a_huge_untracked_file_is_not_read_for_its_diff`: on main "peak rose by 1573876 kB".
- **Hardened (no failure on Linux):** VSC-23: case-only renames are recognised by device and inode on Unix, so `école.ex` → `École.ex` works on APFS too (ADR 1129). `ops::tests::case_only_renames_go_there_and_back`; the Mac check is the founder's.
- **Immune or Covered, now with a test:**
  - IEX-06, ELS-03: gated `ide-mix/tests/odd_paths.rs`: deps.get, compile, test, the formatter runner and Credo at `my proj é '$x' "q"`.
  - VSC-18, ZED-30 (project below the root): `writes.rs::odd_names_and_a_project_below_the_root_work_end_to_end` (a folder ending in a space, `naïve café.ex`, `core.quotepath=true`, opened at `apps/web`; status, diff, stage a line, blame, amend). Runs of blank lines in a message become one: git's `whitespace` cleanup for `-F` (ADR 0814).
  - IEX-09: gated `probe.rs::umbrella_root_and_app_with_the_same_name` (`emqx/apps/emqx`, `in_umbrella`, `override:` before `path:`).
  - IEX-18: `jobs::tests::a_prompting_task_ends_at_once_with_the_question_shown` (stdin is null; Mix's own advice is shown).
  - JB-22: `run_config::tests::environment_values_survive_save_load_and_spawn`; values are literal, no expansion (ADR 1127).
  - JB-23: `writes.rs::hooks_that_stage_files_and_case_only_renames_commit`.
  - JB-25: `discovery.rs::hidden_worktrees_and_edited_submodules`. Files edited inside a submodule are not shown, by design (ADR 0223); a moved submodule commit is.
  - ZED-09: `ide-lsp` `tests::stop_is_bounded_when_the_server_ignores_shutdown_and_sigterm`: 2.3 s, inside the 5 s the quit waits.
  - ZED-19: `ide-proc/tests/unix.rs::pty_program_crashing_ends_promptly_with_clean_signal_state` (SEGV, ABRT, BUS; no blocked or ignored signals in the child). On Ubuntu, apport holds a crashing process about 1.1 s.
  - ZED-43, ELS-07, JB-27: the new crash case `phoenix-orphans`. It runs the Phoenix server with esbuild and tailwind watchers that ignore SIGTERM, SIGHUP and SIGINT. After kill -9 of the IDE, every process is reaped and the port is free within 15 s. A quit with the same tree ends within 20 s, with nothing left.
  - JB-26: Immune. Fetch, pull and push run in a terminal tab; pipe-mode git has `GIT_TERMINAL_PROMPT=0`, a null stdin and timeouts (`signing_failures_and_hangs_are_reported`).
  - ELS-05, ELS-08, ELS-09, ELS-11, ZED-38: Covered or Immune by the tests listed in `docs/testing/issue-mining/README.md`.
- **Perf, with load:** asdf's `exec-env` costs one `bash` per toolchain resolution: 1.6 ms (50 runs, twice; `/bin/true` 0.44 ms; load average 2.35). The process-table scan runs only after a write fails with a lock present. The checkout-form conversion is in memory, and only when git converts the file's endings. The `check-attr` call runs only for files whose index blob has a CR. A diff of a file over 32 MB now costs a `stat`. No perf step changed; no budget changes are proposed.
- **C-09b open items after hardening L** (git):
  - **Not done:**
    - The editor's gutter markers compare the buffer with the base without git's checkout form, so under an end-of-line mismatch (an LF file under `eol=crlf`) every line is marked until the file is saved in checkout form (left for the editor's line-ending work, batch K).
    - On a case-insensitive file system (macOS by default) git does not see a case-only rename made in Files (`core.ignorecase`); use `git mv` in the terminal.
    - Files edited inside a submodule don't mark the submodule as modified (ADR 0223); a new commit in it does.
    - An untracked folder that holds only a nested repository or worktree is listed as that repository's folder (`.worktrees/b`), where `git status` lists the parent (`.worktrees/`).
    - No inline end-of-line blame: blame is the gutter column only (the editor has no end-of-line text yet).
    - Blame Line opens the commit view, not a popup.
    - Lines edited since the blame show "Not Committed Yet" until the next save.
    - Unstage Hunk at the cursor maps editor rows to the staged text approximately when staged and unstaged changes overlap.
    - The UI finds `git` once per run on `PATH` and the install locations; it does not skip `PATH` entries inside the project.
    - A push sets an upstream only when the repository has exactly one remote.
    - No commit graph or log tool window: Git Log is a picker of the last 500 commits.
- **C-22 open items after hardening L** (Dialyzer):
  - **Not done:**
    - Two projects building the same core PLT in one `MIX_HOME` at the same moment can race, because Dialyzer writes the PLT in place.
    - Dialyzer on save (on demand only, as specified).
    - A UI override of Credo's `strict:` (`.credo.exs` decides).
    - Disable for several lines or for the file.
    - Persisted Problems filters.
    - An IDE perf scenario for Credo on save (`perf/*.toml` is lead-only).
    - A save during a run can leave the next result's positions one save behind until the coalesced follow-up run lands.
    - A diagnostic popover stays open when the pointer leaves the editor straight from a squiggle (gpui-kit closes it on the next move over the text). This is not new: N-01's explained popovers do the same.
- **Not done (batch L):**
  - Expert and the ide-exunit runner were not started at an odd path in a test; Mix, the formatter, Credo and git were.
  - The Mac and Windows checks are the founder's ("Mix, toolchain, processes and git (hardening L)" in `docs/demo/README-macos.md` and `README-windows.md`).

## 2026-12-24 — Lead: hardening batch L merged

- **Merged `ticket/hardening-l`** (ADRs 1120–1129) onto main a16dc59. The branch was based on that commit and the merged tree equals the branch, so the batch's checks stand: workspace tests 1,240 passed, 0 failed, 136 ignored; ide-ui 310 passed, 2 ignored; journeys 15/15; crash cases 10/10 with the new `phoenix-orphans`; check-macos and Windows clippy clean.
- **Lead review** of the two changes that delete things:
  - The Expert cache cleanup (EXP-08) removes only folders named like a version that hold nothing but Expert's own files, follows no links, and keeps the pinned version.
  - "Git: Remove Stale Index Lock" removes the lock only from the palette, only when no git process runs, only when the lock is at least 5 s old, and only when two looks see the same lock.
- **Not run:** the gated Expert suite (`IRIDIS_EXPERT_TESTS`), which now also runs the cache cleanup on the real cache.
- **Carried to the text-model follow-up:** the gutter markers still compare raw line endings under a line-ending mismatch.

## 2026-12-24 — Hardening batch K1: the text model, reloads, line endings, encodings and long lines (ADRs 1110–1115)

- **Reload as an edit** (ZED-01, JB-21; ADR 1110). A clean file another program rewrites is read and diffed off the UI thread (`ide_doc::Reformat`, the formatter's line diff) and applied as one edit.
  - Every view's cursors, selections and first visible line stay with their code.
  - Undo returns to the old text, and the tab is then dirty. Redo is clean again (by content, ZED-44).
  - Over 32 MiB (old and new together) the text is replaced whole, cursors and scroll kept.
  - Planning a 10k-line reload took 13.2 ms (one line changed) and 3.9 ms (every line), debug build, off the UI thread.
- **Spurious "changed on disk"** (ZED-26): Covered. A `touch` and an identical rewrite through a rename show no banner and keep unsaved text (the journey's steps 5–6). The formatter never writes the user's file.
- **CRLF** (VSC-13, JB-14, ZED-10, VIM-05; ADR 1112). `\r\n` stays in the text.
  - In the editor, an edit whose inserted bytes hold the other kind of line break is undone and redone converted, as one undo step. This covers Enter, paste, snippets, completions and code actions. Typing pays one substring test.
  - Vim's motions treat the pair as one break, so `$x`, `A`, `J`, `o`, `O`, `p`, `cc` and `:s` are right.
  - Refactorings (`ide-refactor` `Edits::apply`, and the cursor target), Replace in Files (`ide-search`) and generators (`ide-mix` capture, for all-CRLF files) convert their own text. `ide-hex` and the formatter already did.
- **Encodings** (VSC-25, JB-35, ZED-42; ADR 1113): still UTF-8 only.
  - `ide_doc::NotText` names what a file is for the notice: UTF-16 or UTF-32 by BOM, or invalid UTF-8 (read-only, as before); NUL bytes ("may be binary", editable).
  - New tests: a BOM through edit, save, reload and recovery; é and 😀 across the 256 KiB write buffer; undo of multi-byte text. All of them passed on main (Immune or Covered).
- **Long lines** (VSC-07, JB-07, ZED-07, VIM-14; ADR 1114). `IRIDIS_PERF_EDIT_LONG=<bytes>` puts a long line where the benchmark types, and times Compare with Disk on it.
  - **Typing** is linear in the line, the same on main: work p95 8.9 / 14.5 / 18.0 ms at 250 KB / 1 MB / 2 MB. The growth is all in gpui-base's draw.
  - **Vim** costs the same on as off.
  - **Highlighting** (gpui-base, over 10,000 bytes) and **search previews** (256 bytes) were already capped.
  - **The diff view was Exposed.** gpui-component shapes the widest lines whole, which stalled the UI thread for 234 ms / 903 ms / 1,685 ms. Lines over 10,000 bytes are now shown shortened, with a header note; Copy as Patch and staging keep the whole lines. The stall is now 17.6 ms at 1 MB and 19.3 ms at 2 MB.
  - A budget and fixture are proposed in the ADR, for the lead.
- **Recovery over a changed file** (VSC-17; ADR 1115). Restore applies the snapshot as one undoable edit, cursor kept. When the file changed since the snapshot, the tab gets the changed-on-disk banner (Compare, Reload, Keep mine) and a save asks first.
  - ZED-14: a hand-written `iridis-recovery 1` snapshot is pinned by a test.
  - VSC-26: Immune (there are no untitled tabs).
  - ZED-41: Immune (the `mix format` fallback writes a file).
- **Tests that failed on main and pass now:**
  - Journey `reload-keeps-undo`. Main: "the reload moved the cursor: line Some(1), want 33".
  - Journey `crlf-line-endings`. Main: the pasted lines stayed LF.
  - Crash case `mid-edit-changed-on-disk`. Main: no conflict banner, so a save would have overwritten the change.
  - `vim::tests::crlf_files_keep_their_line_endings`. Main: at least 47 of 84 runs wrong.
  - `ide-search` `a_multi_line_replacement_takes_each_files_line_ending`, `ide-refactor` `extract_function_in_a_crlf_file_keeps_crlf` and `ide-mix` `a_generator_edit_of_a_crlf_file_adds_crlf_lines`. Each left bare LFs on main.
  - Perf: Compare on a 1 MB line stalled the UI thread for 903 ms on main.
  - Per-class verdicts: `docs/testing/issue-mining/README.md`.
- **Perf:**
  - **`edit.input`, plain.** Paired and alternating release runs of main a16dc59 and the branch: 10k lines, llvmpipe under Xvfb in `iridis-linux-run:spike`. `input_work_frames_p95` was 0.40 / 0.39 / 0.39 on main and 0.40 / 0.39 / 0.38 on the branch, at load 3.6–12.0. 0 lost frames.
  - **A 1 MB line.** 16.60 / 16.79 ms on main and 16.64 / 16.22 ms on the branch, at load 1.3–3.0; with Vim on, 16.86 / 15.37 against 16.40 / 16.15.
- **Checks** (Linux):
  - fmt; `perf check-budgets` (46); xtask tests (81); `check-hot`; `known-limitations` (regenerated, `--check`); `cargo deny check`.
  - Workspace tests without ide-ui: 1,229 passed, 0 failed, 132 ignored (main 1,218).
  - Gated Elixir suites: `ide-refactor --test mix` (4) and `ide-mix --test generators` (3).
  - ide-ui clippy, with and without the driver feature, and tests in Docker: 319 passed, 2 ignored (main 310).
  - Journeys 17/17 (with `reload-keeps-undo` and `crlf-line-endings`), at load 6.5–8.2. In an earlier full run, `new-project` timed out waiting for the editor's focus after Go to File while release builds ran beside it; alone it passed 2 of 2.
  - Crash cases 10/10 (with `mid-edit-changed-on-disk`). Redaction passes in both.
  - The three text-model GUI checks, `vim-mode` and `mid-edit` ran again on the final binary.
  - `check-macos`, and Windows xwin clippy with `--all-targets` for ide-doc, ide-search, ide-refactor, ide-mix, ide-ui and xtask.
- **ADRs:** 1110 (reload as an edit), 1112 (line endings), 1113 (encodings), 1114 (long lines; budget and fixture proposed), 1115 (restore over a changed file). 1111 is unused. No protected files changed.
- **B-02 open items after hardening K1** (the text model):
  - **Not done:**
    - Typing at the end of a line of 2 MB or more takes a little over a frame. gpui-base re-indexes the whole line on each edit to it.
    - In the diff view, a change past the 10,000th character of a line isn't visible; Copy as Patch has it.
    - There is no command to change a file's line endings, and no line-ending indicator in the status bar.
    - Files that aren't UTF-8 open read-only; there is no Reopen with Encoding. A UTF-16 file without a BOM opens editable, as text with NUL bytes, with a "may be binary" notice.
    - A reload of a file over 32 MiB (old and new text together) replaces the text whole: Undo can't go back past it.
- **Mac and Windows checks for the founder:** "Line endings, reloads and recovery" in `docs/demo/README-windows.md` (`core.autocrlf=true` with Enter, paste and Vim keys; reload; restore over a changed file; a UTF-16 file) and `README-macos.md` (reload with Cmd+Z and Cmd+Shift+Z; a CRLF file; restore over a changed file).

## 2026-12-24 — Lead: hardening batch K1 merged

- **Merged `ticket/hardening-k1`** (ADRs 1110–1115) on top of batch L. Only docs conflicted; both sides were kept. The crash and journey lists merged automatically and hold both batches' cases.
- **Checks on the combined tree (main + L + K1), all pass:**
  - fmt; check-budgets (46); xtask tests (81); check-hot; known-limitations `--check`; deny; helper `--check`.
  - Workspace tests without ide-ui: 1,251 passed, 0 failed, 136 ignored.
  - ide-ui clippy, with and without `driver`: clean. ide-ui tests: 319 passed, 2 ignored.
  - Journeys 17/17 and crash cases 11/11, redaction passing in both.
- check-macos and Windows clippy are the two batches' own runs. The code they touched does not overlap.
- The first K1 commit, `1ddd11b`, keeps its "WIP hardening K1" title, and it builds. It holds the reload, ide-doc, Vim and editor line-ending work.
- **Lead: long-line budgets applied** (ADR 1114's proposal): `edit.input` on `long-line-1mb` at 1.5 frames and `diff.open_stall` on `long-line-1mb` at 100 ms. Budgets are now 48. The fixture entry is kind `harness` because the benchmark builds it in memory. xtask tests: 81 passed.

## 2026-12-24 — Hardening batch K2: Vim mode, keyboard decoding and HEEx comments (ADRs 1130–1139)

- **Macros** (VIM-01, VIM-02; ADR 1130). A macro run is one undo step. Long runs collapse every 400 changes, so the editor's 1,000-step undo never loses the text from before the run (a 2,800-change run is one `u`). A failing command (a search with no match, `j` on the last line, `f` that finds nothing, a missing text object, a motion that beeps) drops the rest of the macro, `.` or mapping, as `:help map-error` says. `100@q` on five lines does five; the recursive-macro idiom ends at the last line.
- **What replays put in** (VIM-07, VIM-08, VIM-18; ADR 1131). The register keeps the typed keys. While recording, each insert session's result is stored with the register, and a replay of the unchanged register puts that in. Auto-paired `)` and accepted completions come back as recorded. `.` already repeated the inserted text (Covered). A key held for an insert mapping is recorded once, and a count after an auto-pair repeats `()` whole.
- **Option and AltGr** (VIM-03, VSC-09, JB-09, ZED-05; ADR 1132). A character the layout composes (macOS Option, Windows AltGr reported as Ctrl+Alt) is that character in Vim normal and visual mode and in the terminal: `f{`, `r@`, `ci[`, and `%{}` in IEx, with no ESC prefix. Alt as Meta (key and `key_char` the same) stays Meta. This is Vim's `'macmeta'` off.
- **Dead keys and input methods outside insert mode** (VIM-04, part of VIM-09; ADR 1133). A routing input handler registered after the editor's, only outside insert mode, feeds committed text to Vim as keys, drops preedit, and tells macOS not to prefer the input method for printable keys in normal mode.
- **Mappings and keys** (VIM-06, VIM-12, VIM-22, VIM-15; ADR 1134). Every mapping prefix times out into its keys (`vmap jk <Esc>` no longer blocks `j`), except the leader and `g z [ ] Z`. Ctrl keys bound to an action in keymap.txt stay the IDE's in Vim mode, unless a Vim mapping takes them. The completion menu keeps the arrow keys (VIM-15 Covered by `completion_menu_keys`).
- **Graphemes and columns** (VIM-11; ADR 1135). The cursor, `x`, `r` and `dl` step over grapheme clusters (combining accents, emoji with skin tones, ZWJ sequences, flags). `j`/`k` keep the screen column across CJK text and tabs. `~` maps one character to one. unicode-segmentation and unicode-width were already in Cargo.lock.
- **Insert-mode undo** (VIM-13; ADR 1136). Arrow keys, Home and End in insert mode start a new undo step and a new `.` record (`:help ins-special-special`). A key held for a mapping is typed before the arrow moves (VIM-22).
- **Search** (VIM-20, VIM-17; ADR 1139). `\<`/`\>` know Elixir's `?` and `!`, so `*` on `valid?` and `save!` works and `*` on `valid` skips `valid?`. `*` searches from the keyword's start, so on `@doc` or `:ok` it goes to the next `doc`/`ok`. Very magic `\a \l \u \x` work in `:s`. `/` after a failed `/` was already right.
- **Covered, now tested:** VIM-16 (visual `p`/`P`, `"ap`), VIM-19 (text objects and motions at the buffer's edges), VIM-21 (one `u` after `:%s`, `3J` and a block insert), VIM-18 (counts).
- **HEEx comments** (ZED-06; ADR 1137). Toggle Comment and `gc` use `<%!-- … --%>` in `.heex` files and inside `~H` sigils, and `#` in Elixir code. Toggle Comment now works in `.heex` tabs.
- **Gutter markers under line-ending conversion** (batch L's open item, ADR 1120; ADR 1138). Where git's pipeline converts a path's endings, the markers treat `\r\n` and `\n` alike. They agree with `git diff --numstat` in all 52 cells of a matrix of `core.autocrlf` × attributes × committed endings × endings on disk. On main, 16 cells marked every line.
- **Tests that failed on main and pass now** (`crates/ide-ui/src/vim/tests/k2.rs` unless named):
  - `a_macro_run_is_one_undo_step`. Main: one `u` after `4@a` undid one line.
  - `a_long_macro_run_undoes_past_the_editor_undo_cap`. Main: the text before `1400@a` was out of reach.
  - `a_macro_stops_at_the_first_failure`. Main: 5 of 6 cases wrong; the recursive macro ran to the 200,000-step guard.
  - `a_macro_puts_in_what_its_recording_put_in`. Main: `y(foo`.
  - `keys_held_for_a_mapping_are_recorded_once`. Main: `Ajxjx<Esc>j`.
  - `a_count_repeats_what_auto_pairs_put_in`. Before the fix: `a(())`.
  - `a_mapping_prefix_times_out_into_its_keys`, `ctrl_keys_the_keymap_binds_stay_the_ides`, `mapping_counts_noremap_and_held_keys`. Main: no timeout; Ctrl keys always Vim's; `aj¦xb`.
  - `text_committed_in_normal_mode_is_keys`. Main: no path for committed text to reach Vim.
  - `graphemes_wide_characters_and_tabs`. Main: 14 of 14 wrong.
  - `arrow_keys_in_insert_mode_break_undo`. Main: one `u` removed the whole session.
  - `searches_and_star_on_elixir_names` (main: 5 of 8) and `substitute_escapes` (main: 1 of 14).
  - `ide-term` `keys::tests::option_and_altgr_characters_are_sent_as_typed`. Main: `ESC {` for a German Mac `{`.
  - `ide-git` `writes.rs::gutter_markers_agree_with_git_diff_under_every_eol_setting`. Main: 16 of 52 cells.
  - `ide-index` HEEx comment tests and `heex_lines_comment_with_heex_comments`. Main: `# <div>x</div>` only.
  - Per-class verdicts: `docs/testing/issue-mining/README.md`.
- **Perf:** `edit.input` (10k lines, 200 keys), release builds of main c14d264 and the branch, llvmpipe under Xvfb in `iridis-linux-run:spike`. Three rounds, alternating order, Vim off and on. Load average 16–28 (other batches building beside it), so the work numbers are noisy.

  | `input_handled_ms` p95, runs 1 / 2 / 3 | Vim off | Vim on |
  |---|---|---|
  | main | 1.97 / 1.60 / 1.15 | 1.25 / 1.73 / 1.54 |
  | branch | 1.55 / 1.71 / 2.03 | 1.41 / 1.65 / 2.07 |

  The medians are 1.60 against 1.71 with Vim off and 1.54 against 1.65 with Vim on, inside the run-to-run spread of ±0.4 ms. `input_work_ms` p95 medians are 7.85 / 7.72 (off) and 7.67 / 6.95 (on). No keystroke was lost. Vim key handling adds nothing measurable.
- **Checks** (Linux):
  - fmt; `perf check-budgets` (48); xtask tests (81); `check-hot`; `known-limitations` (regenerated, `--check`); `cargo deny check`.
  - Workspace tests without ide-ui: 1,256 passed, 0 failed, 136 ignored (main 1,251).
  - Gated: `ide-term --test g4`.
  - ide-ui clippy, with and without the driver feature, and ide-ui tests in Docker: 344 passed, 2 ignored (main 319).
  - Journeys 17/17 and crash cases 11/11, redaction passing in both.
  - `check-macos`, and Windows xwin clippy with `--all-targets` for ide-git, ide-index, ide-term and ide-ui.
- **ADRs:** 1130 (macro undo and failures), 1131 (what replays put in), 1132 (Option and AltGr), 1133 (text input outside insert mode), 1134 (timeouts and Ctrl keys), 1135 (graphemes and columns), 1136 (insert-mode arrows), 1137 (HEEx comments), 1138 (gutter markers and line endings), 1139 (word edges and `*`). No protected files changed. Outside Vim: `ide-git` (markers), `ide-index` (comments), `ide-term` (key encoding); nothing in batch M's area.
- **V-01 open items after hardening K2** (Vim mode):
  - **Not done:**
    - The `:s` preview shows matches and a count, not the replaced text. The `c` flag is ignored.
    - No search offsets (`/foo/e`), `\zs`/`\ze`/`\%V`, or back-references in patterns.
    - No `:normal`, `:g` or `:sort`. No `za`/`zc`/`zo` (only `zR`/`zM`).
    - No cursor movement inside the command line.
    - `<C-o>` in insert mode splits that insert into two undo steps.
    - `d%` backward from an `end` leaves part of the token.
    - The block cursor does not show on an empty line, and covers only the first character of a ligature such as `|>` (VIM-10).
    - No relative line numbers (VIM-10): gpui-kit draws absolute numbers only.
    - Vim mode covers the editor only: `j`/`k` in the file tree are not Vim keys.
    - On macOS, Option types the layout's character, so `<M-j>`/`<A-j>` mappings don't fire there. There is no setting for Option as Meta (ticket: "Vim: an Option-as-Meta setting on macOS, default off").
    - With a Windows or Linux input method on, normal-mode keys can still open its composition window; what it commits is taken as keys (VIM-09; GPUI has no way to turn the input method off per mode).
    - A `ctrl-alt-<key>` binding in keymap.txt is matched before Vim or the terminal sees an AltGr character on Windows.
    - A macro replay puts in the recorded insert text as it was; in another indentation it is not re-indented.
    - `:s` with `\<`/`\>` uses `regex`'s word edges, so `?` and `!` names don't match at a word end there (searches and `*` do).
- **Mac and Windows checks for the founder:** "Vim keys, keyboards and HEEx comments" in `docs/demo/README-macos.md` (German, French and ABC Extended layouts, dead keys, the terminal, Pinyin, macros, HEEx comments, the block cursor) and `README-windows.md` (German, French AZERTY, Swiss, Polish and US-International layouts, the terminal, Microsoft Pinyin, keymap Ctrl keys, HEEx comments, gutter markers under `core.autocrlf=true`).

## 2026-12-24 — Lead: hardening batch K2 merged

- **Merged `ticket/hardening-k2`** (ADRs 1130–1139) onto main c14d264. The branch was based on that commit and the merged tree equals the branch, so the batch's checks stand:
  - workspace tests: 1,256 passed, 0 failed, 136 ignored;
  - ide-ui tests: 344 passed, 2 ignored;
  - journeys 17/17 and crash cases 11/11;
  - check-macos and Windows clippy clean.
- **Lead review:**
  - The new ide-ui dependencies, `unicode-segmentation` and `unicode-width`, were already in Cargo.lock at the same versions. `cargo deny` passes.
  - The Vim tests cite `:help` tags for the behaviour they expect. No Vim, Neovim, IdeaVim, Zed or VSCodeVim code was used.
- **Decision for the founder to confirm:** on macOS, Option now types the layout's character, as Vim does by default (`'macmeta'` off). Imported `<A-…>`/`<M-…>` mappings (LazyVim's line moves, for example) no longer fire there.
  - An Option-as-Meta setting is recorded as a ticket under V-01's open items.
  - This matters for the alpha tester who uses Neovim, if they use a Mac.

## 2026-12-24 — Hardening batch M: the debugger, the test runner and run output (ADRs 1140–1146)

- **Hardening batch M done on Linux** (ADRs 1140–1146), on branch `ticket/hardening-m`. No new features (ADR 0711). Each class below has its verdict and test. "Failed on main" means the test was run against main's code (the formatter, helper beam or source file swapped back for the run), or the main behaviour was recorded by the same gated test.
- **Fixed (the test failed on main):**
  - IEX-16: `mix test file:line` that matched no test (stale after an edit) exits 0 with everything excluded, and the run showed as passed. It is now `NothingRan`, "No tests ran (the selection matched none)" (ADR 1140). `rerun.rs` `a_finished_suite_where_nothing_ran_is_not_a_pass`: on main `left: Passed`.
  - IEX-15: failures the formatter could not encode (a hand-built stacktrace with a binary file, a location that is not a keyword list) lost the test's finish, and the run still passed. Frames are now encoded whatever their shape, and a finish that still cannot be encoded is sent with a note. A lost finish, an unknown state or a formatter error is `Incomplete`, and a failed `setup_all` with no tests is a failure (ADR 1140). `lost_unknown_or_module_failures_are_never_a_pass`: on main `left: Passed`. In the gated `truth.rs` with main's formatter, one exotic failure was interrupted, with `** (FunctionClauseError) no function clause matches`.
  - JB-29: after lines were inserted above a test, Rerun Test ran the test now on the old line. With the old command, `Odd.FirstTest "test added 2"` ran. Rerun Test is now rebuilt from the catalog at click time, and a renamed test is refused. Pending re-discovery is applied before any command is built (ADR 1141). `catalog.rs::rerun_test_follows_edits_and_refuses_a_renamed_test`.
  - ELS-08: with two test modules in one file, `file:line` also ran the other module's closest test, and nothing said so. A test is now selected by location only when that is unambiguous, else by name, with a note when names repeat (ADR 1141). `catalog.rs::several_modules_in_one_file_select_exactly_or_say_so`; gated `truth.rs`: 50 exact, 3 wider with a note.
  - JB-31: an endless line grew without bound (on main 12 MiB of dots kept 12,582,912 bytes, three times the 4 MiB cap). Cursor-up redraws appended a copy per frame (on main 2,002 lines for 4). Lines are now capped at 64 KiB, and cursor-up rewrites its lines within a 100-line screen (ADR 1142). `runtime_ui/log.rs` `hardening_m::*`; `ide-output` `clean.rs` `hardening_m::an_endless_line_is_cut_into_bounded_lines`.
  - IEX-11: the run form lost arguments. On main `C:\Users\me\.iex.exs` round-tripped to `C:Usersme.iex.exs`; an apostrophe swallowed the rest of the line; a typed `priv\seeds.exs` became `privseeds.exs`. IEx options before `-S mix` ran as a Mix task. Words are now quoted fully, backslashes are kept unless they escape, and IEx options are refused with the way out (a Custom configuration) (ADR 1146). `run_ui.rs` `every_argument_survives_the_form_unchanged`, `iex_options_before_s_mix_are_refused_with_the_way_out`; `workspace_tests.rs` `backslashes_are_kept_unless_they_escape`.
  - IEX-13, IEX-03: breakpoints in Elixir's own modules were instrumented (on main `Elixir.Enum:716` and `Elixir.Logger:650` were verified). They are now refused as `elixir_module` (ADR 1143).
  - IEX-02: setting a breakpoint reloaded an `@on_load` module and ran its on_load again (on main loads went to 2, `load_failed`). Such modules, and modules with NIFs, are now refused as `on_load` before any reload (ADR 1143). Gated `ide-runtime/tests/debug_rules_elixir.rs::what_is_instrumented_and_stale_state`.
- **Immune or Covered, now with a test:**
  - IEX-14: a cleared breakpoint never stops again; after a recompile and a reload, the breakpoint stops on the new code (result 200). Same gated test.
  - Mocks (IEX-13): a module replaced in memory is `no_beam_file` and keeps answering `:mock`. Same gated test.
  - IEX-12: Immune (no distribution). Gated `debug_rules_elixir.rs::named_nodes_with_their_own_epmd_debug_five_times_in_a_row`: `--sname`, a scratch cookie and an epmd of the test's own on a free port, never the host's. A node killed while paused fails the next request in 12–17 ms.
  - ELS-04: gated `ide-debug/tests/session_elixir.rs::five_debug_runs_in_a_row_each_stop_on_phoenix`. Five Phoenix runs each stop, resume (HTTP 200) and leave no process; 9.4 s for the first (compiling), 0.6–0.7 s after (ADR 1144).
  - IEX-19: decided, watches re-evaluate once per stop, only while the user keeps them (ADR 1145). `values.rs::a_watch_runs_once_per_stop_and_only_while_it_exists`.
  - JB-30: `rerun.rs` `overlapping_tests_are_never_given_each_others_output_as_their_own`.
  - Stdin in pipe-mode runs: gated `ide-proc/tests/elixir.rs::a_pipe_mode_program_reading_stdin_sees_end_of_file_and_finishes`.
  - IEX-08: Immune on Unix; gated `truth.rs::every_target_and_rerun_selects_exactly_on_odd_names_and_shapes`. ELS-09 (test routing): gated `truth.rs::umbrella_apps_with_a_shared_prefix_route_to_their_app`.
  - The protocol: `event.rs` `new_methods_states_and_keys_decode_without_loss_of_the_rest`.
- **Perf, paired and alternating** (base 155032f against this branch; `perf-e2e --exe`, 5 runs and a warm-up per scenario, llvmpipe in the run container; load beside each):
  - Pairs 1–2 (load 7.7–8.9): `s2f.test.ide` p50 base 166.6 / 162.8 ms, head 162.9 / 166.2 ms (budget 200). `debug.break_shown` p50 base 20.8 / 21.5 ms, head 26.7 / 21.6 ms. `debug.step_shown` p50 32.0 ms on both. `log.flood.latency` p95 base 56.9 / 57.0 ms, head 94.6 / 88.9 ms.
  - These pairs found a regression. With a per-character line-cap check, `log.flood.frame` p95 was 10.8 / 4.5 ms on head against 4.6 / 1.5 ms on base (budget 8), and the append per 4 KiB chunk was 14–30 µs against 12.2 µs. On the flood sample, the check cost 14.7 % more instructions in `LogBuf` and 2.8 % in `Splitter` (`perf stat`, standalone builds of both versions). Checked once per chunk instead, `LogBuf` uses 4 % fewer instructions than base and `Splitter` 7 % fewer.
  - Pairs 3–4, after the fix (load 28–36 from other sessions on the host; base and head over the flood budgets alike): `log.flood.frame` p95 base 8.5 / 4.4 ms, head 3.8 / 6.7 ms. `log.flood.latency` p95 base 126.0 / 128.9 ms, head 114.6 / 124.4 ms. Append p50 per chunk is level (base 20–28 µs, head 19–28 µs).
  - `debug.idle_overhead` (gated `running_app_elixir.rs`, load 10–15): 0.941 x-floor (budget 1.05). The helper's new checks run only when a breakpoint is set.
  - No budget changes are proposed.
- **Checks:**
  - fmt; `perf check-budgets` (46, valid); xtask tests (81); `check-hot`; `cargo deny`; `helper --check` (OTP 27 erlc, the rebuilt `iridis_dbg_compile.beam` committed); known-limitations and `--check`.
  - Workspace tests without ide-ui: 1,248 passed, 0 failed, 143 ignored (main 1,240 and 136; the 7 new ignored are this batch's gated tests).
  - ide-ui in Docker: clippy with and without `--features driver`; tests 315 passed, 2 ignored (main 310); journeys 15/15 and redaction; crash cases 10/10 and redaction.
  - Gated suites (release, Elixir 1.20.5 / OTP 29.2, `HEX_OFFLINE=1`): ide-exunit 18, ide-output 1, ide-proc 10, ide-runtime 36, ide-debug 20, all passed. Two need a prepared environment and returned at once: the Phoenix process-tree test in `ide-proc/tests/elixir.rs` (`IRIDIS_PHOENIX_FIXTURE`) and `ide-runtime/tests/macro_elixir.rs`. Neither touches this batch's code.
  - check-macos; Windows clippy (`cargo xwin clippy --all-targets`) for ide-exunit, ide-output, ide-runtime, ide-ui, ide-debug and ide-proc.
- **O-01 open items after hardening M** (readable output):
  - **Not done:**
    - **Show Process** searches the process table by the crash's registered name. A crash of an unnamed process has no Show Process.
    - The explanation card under an error is mouse-only. Its text is also in the problem popover and in TEST RESULTS.
    - Test logs open in a readable tab in the editor area, not inline in TEST RESULTS.
    - The terminal is not recognised continuously: it has links and **Open Last Error in Readable View** only, as the ticket says.
    - Pasted text and the dock classify frames by the folder's own apps (`apps/*`, the folder name) only.
    - Events 0x04E0–0x04EF are reserved but unused: records are polled with LOG_READ.
    - Multi-line progress that redraws with cursor movement shows each frame in the readable view (the run console keeps only the last frame). Its lines are bounded at 64 KiB.
- **C-06 open items after hardening M** (run dock and configurations):
  - **Not done:**
    - An IEx configuration cannot keep IEx's own options (`--sname`, `--dot-iex`, `--erl`). Use a Custom configuration with the program `iex`; the form says so.
    - In a run's console, a program that moves the cursor up to redraw and then down again (`ESC [ B`) to keep the lines below loses those lines. A cursor-up never reaches more than 100 lines above the end.
- **D-02 open items after hardening M** (runner and reruns):
  - **Not done:**
    - Run Without Saving runs the file on disk while the selection comes from the editor's text. After an unsaved edit above a test, a location can select a neighbouring test.
    - With two test modules in one file that both have a test of the same name, Run Test on one runs both. The note says so.
- **DBG-02 open items after hardening M** (breakpoints):
  - **Not done:**
    - No line breakpoints in Elixir's own modules (Enum, Logger, ExUnit, IEx, Mix), or in modules with `@on_load` or NIFs. The breakpoint says why.
- **Not done (batch M):**
  - The call-history soak (200 Phoenix requests with history on, RSS bounded) was not run.
  - Pausing a Phoenix request past its client's timeout is not tested.
  - The Mac and Windows checks are the founder's ("Debugger, test runner and run output (hardening M)" in `docs/demo/README-macos.md` and `README-windows.md`), including `mix.bat` quoting of odd test names.

## 2026-12-24 — Lead: hardening batch M merged

- **Merged `ticket/hardening-m`** (ADRs 1140–1146) on top of K1, the long-line budgets and K2. Only docs conflicted; both sides were kept. M's code shares no file with K1 or K2.
- **Checks on the combined tree, all pass:**
  - fmt; check-budgets (48); xtask tests (81); check-hot; known-limitations `--check`; deny; helper `--check` (M's rebuilt `iridis_dbg_compile.beam`).
  - Workspace tests without ide-ui: 1,264 passed, 0 failed, 143 ignored.
  - ide-ui clippy, with and without `driver`: clean. ide-ui tests: 349 passed, 2 ignored.
  - Journeys 17/17 and crash cases 11/11, redaction passing in both.
- **Flaky test fixed (lead):** `recovery::tests::a_running_instance_keeps_its_snapshots` (batch H) failed once in the first full ide-ui run, then passed 8/8 alone and 3/3 in the suite.
  - Cause: another test's process spawn holds a copy of the lock's descriptor between fork and exec. Close-on-exec closes it only at the exec.
  - Fix: the test now retries the next start for up to 2 s. In the app a next start comes far later, and children never keep the lock past their exec.
  - After the fix, 3/3 full runs pass.
- M's gated Elixir suites (ide-exunit, ide-output, ide-proc, ide-runtime, ide-debug) are its own runs. K1 and K2 touched none of those crates.

## 2026-12-24 — Hardening batch N: files and watching, index and search, language-server edges, terminal output, platforms, resource use (ADRs 1150–1159)

- **Branch** `ticket/hardening-n` from main c14d264. Per-class verdicts: `docs/testing/issue-mining/README.md` ("Batch N, per class").
- **Files and watching** (ADRs 1150–1154):
  - A watch limit (inotify watches or instances, open files) is a lasting state: the status item **File watching limited**, a rescan when the window gains focus, and a click that copies the `sysctl` command. Iridis never changes system settings itself.
  - A root that is deleted and made again is watched again.
  - A kept link to a file outside the project reports changes to its target, and a linked folder loads when opened.
  - Stale temp files of interrupted saves are swept once their name, age and dead pid prove them Iridis's. Identical copies are removed; others go to the trash.
  - The session and pin files go through the safe writer.
  - The soft open-file limit is raised to 10,240.
  - A home-folder root opens with `Library`, `Downloads`, caches and the like unloaded.
  - A file that comes back on disk clears its "deleted" mark.
  - The idle debounce thread blocks instead of polling.
- **Trust and links:** trust is decided on the real path, even below a link to a path that does not exist yet.
- **Odd names (ZED-32):** terminal links take spaces, brackets and `#`, and stay linear. `iridis path:line[:col]` opens at the position.
- **Index and search** (ADR 1155):
  - Dependencies the project no longer uses leave the index.
  - Pathological source has fixed-seed tests (all linear, on a 512 KiB stack).
  - `~H` templates over 64 KiB keep the sigil's colouring: 3.2 ms per keystroke at 10,000 lines, was 35 ms.
  - Find in Files counts binary or UTF-16, too-large and unreadable files in its status line.
- **Language server (ZED-39, ADR 1156):** editor rows and LSP lines are translated separately, so a lone CR no longer shifts every later position sent to Expert. Expert's encoding (UTF-16, by default) was checked against its `Forge.Document.LineParser`.
- **Terminal output (ADR 1159):** flood and grapheme tests. A 32 MiB random flood parses at 43.7 MiB/s with the worst 16 KiB slice at 1.5 ms.
- **Platforms (ADR 1157):**
  - The window's place is remembered at close and clamped to the screens there are at start. Without screen information the first window is 1280 × 720.
  - Fonts that are not installed fall back (journey `save-then-quit`).
  - Clipboard reads happen only on an explicit paste. GPUI's X11 read can block for up to 4 s; that is upstream.
  - Neovim's Windows and macOS places are tested on Linux, with more install folders.
- **Failing on main, passing now:**
  - Idle test: main "ide-fs threads woke 20 times in 2 s".
  - Remount: main "a file created in the returned root was not seen".
  - Link target: main "change 1 of the real file was not reported for the link".
  - Concurrent session saves: main 445 of 800 failed.
  - Linked folder: main "loading the link did not walk it".
  - Terminal odd names: main failed at the first case.
  - Removed dependency: main "the removed dependency is indexed".
  - Trust below a link: main trusted `trusted/vendor/sub`.
  - Lone CR: main gave `TextPos { line: 2 }` for row 1.
  - The watch-limit state, `rescan`, the open-file limit, the window place and `file:line` are new APIs, so their tests cannot run on main.
- **Perf** (release, llvmpipe under Xvfb, paired and alternating, load 9–24 from other work on the host):
  - `edit.input` 10k: `input_work_frames_p95` main 0.39 / 0.42 / 0.26, branch 0.21 / 0.19 / 0.42. No regression.
  - Idle with `phoenix-with-deps` open: wakeups 92.0 / 91.8 / 90.0 per second on main, 69.8 / 70.1 / 71.9 on the branch. 64 per second are GPUI's X11 refresh loop (upstream). CPU 3–10 ticks per 20 s on both; 0 bytes written.
- **Checks** (Linux):
  - fmt; `perf check-budgets` (48); xtask tests (81); `check-hot`; `known-limitations` (regenerated, `--check`); `cargo deny check`.
  - Workspace tests without ide-ui: 1,278 passed, 0 failed, 136 ignored (main 1,251).
  - Gated Elixir suites: `ide-lsp --test format` (1), `ide-term --test g4` (1), `ide-proc --test elixir` (6), `ide-mix --test odd_paths` (1) and `--test warm` (3).
  - ide-ui clippy, with and without the driver feature, and tests in Docker: 327 passed, 2 ignored (main 319). Once in four runs, `recovery::tests::a_running_instance_keeps_its_snapshots` failed under parallel load; it passed alone three times and in the next full run. It is untouched by this batch.
  - Journeys 17/17, `save-then-quit` now starting with missing fonts, at load 10–25. Crash cases 11/11, and `mid-save` again after it began planting stale temp files. Redaction passes in both.
  - `check-macos`, and Windows xwin clippy with `--all-targets` for ide-fs, ide-proc, ide-term, ide-index, ide-mix, ide-search, ide-lsp, ide-nvim, ide-ui and xtask.
- **ADRs:** 1150 (watch limits, remount, open files, home root), 1151 (temp sweep), 1152 (links and trust), 1153 (odd names, `file:line`), 1154 (state files through the safe writer), 1155 (index, templates, search counts), 1156 (rows and LSP lines), 1157 (window place, platform checks), 1158 (idle, typing, soak coverage), 1159 (terminal output). No protected files changed.
- **B-06 open items after hardening N** (watchers, saving and external changes; batch H's items carried over, JB-17's sweep now done):
  - **Not done:**
    - Changes in folders past the watch limit show only when the window regains focus.
    - X11 with several monitors: the window is clamped to the whole root window, not to one monitor. GPUI reports one display.
    - A file in a folder Iridis can't create files in is not saved (it would have to be written in place with no full copy elsewhere); Vim writes such files in place.
    - On macOS a file's ACL is not carried over by a save; on Windows its ACL, alternate data streams and hidden or system attribute are not either.
    - A settings change is not saved while `settings.txt` has a header this build can't read.
    - A file over 64 MiB opens whole after Open Anyway; there is no paged read-only view.
    - Two windows started at the same moment after a crash can both offer the same held snapshot.
- **B-02 open items after hardening N** (the editor; batch K1's items carried over):
  - **Not done:**
    - `~H` templates over 64 KiB are coloured as a string, without tag colours. An incremental HEEx reparse would lift the cap.
    - Emoji ZWJ sequences in the terminal draw as their parts, in the cells `wcwidth` gives them.
    - Typing at the end of a line of 2 MB or more takes a little over a frame. gpui-base re-indexes the whole line on each edit to it.
    - In the diff view, a change past the 10,000th character of a line isn't visible; Copy as Patch has it.
    - There is no command to change a file's line endings, and no line-ending indicator in the status bar.
    - Files that aren't UTF-8 open read-only; there is no Reopen with Encoding. A UTF-16 file without a BOM opens editable, as text with NUL bytes, with a "may be binary" notice.
    - A reload of a file over 32 MiB (old and new text together) replaces the text whole: Undo can't go back past it.
- **B-05 open items after hardening N** (search):
  - **Not done:** UTF-16 files are counted as skipped, not searched.
- **Upstream, worth filing (not filed):**
  - GPUI X11: the refresh loop wakes the UI thread at the display rate while nothing is dirty.
  - GPUI X11: the clipboard read blocks the UI thread for up to 4 s.
- **Mac and Windows checks for the founder:**
  - `README-macos.md`, "Files, windows and idle use (hardening N)": `~` prompts, the open-file limit, iCloud saves, linked configs, window place across displays, sleep and wake, idle energy, clipboard privacy, variable fonts, Neovim from the Dock, scaled displays.
  - `README-windows.md`, "Files, windows and the terminal (hardening N)": folder renames and error 1175, ConPTY (first key, `cls`, resize, Ctrl+C), a binary flood, window place, mixed DPI, minimise and Remote Desktop, fonts, Neovim, long paths.

## 2026-12-24 — Lead: hardening batch N merged

- **Merged `ticket/hardening-n`** (ADRs 1150–1159) on top of K2 and M. Docs conflicted and both sides were kept. Two code files changed in both N and K2, `ide-index/src/lib.rs` and `editor/mod.rs`; both merged without conflict.
- **Lead review of the sensitive changes:**
  - **The temp-file sweep (JB-17).** It touches a file only when all of these hold:
    - the name has Iridis's exact temp-name form;
    - it is a regular file;
    - it is at least 10 minutes old;
    - its writer's pid is dead on Unix, or the file is 24 h old on Windows.
    Copies identical to their file are removed. Any other copy goes to the trash.
  - **Trust (VSC-24, JB-32).** A path that doesn't exist yet is resolved through its deepest existing folder, so a link into an untrusted folder never inherits trust. This is stricter than before.
- **Checks on the combined tree, all pass:**
  - fmt; check-budgets (48); xtask tests (81); check-hot; known-limitations `--check`; deny; helper `--check`.
  - Workspace tests without ide-ui: 1,291 passed, 0 failed, 143 ignored.
  - ide-ui clippy, with and without `driver`: clean. ide-ui tests: 357 passed, 2 ignored.
  - Journeys 17/17 and crash cases 11/11, redaction passing in both.
  - Windows xwin clippy `--all-targets` for ide-ui, ide-term, ide-index, ide-fs and ide-mix: clean.
- The flaky recovery test that N reported is the one fixed in the batch M merge.
- **Issue mining:** every class in the three catalogues now has a verdict. What is left is batch O's follow-ups and the founder's Mac and Windows checks.

## 2026-12-24 — Hardening batch O: follow-ups of batches L and M, and six U-01 polish items (ADRs 1160–1169)

- **Hardening batch O done on Linux** (ADRs 1160–1169), on branch `ticket/hardening-o`. No new features (ADR 0711). "Failed on main" means the test was run against main's code (the source files swapped back for the run), or main's behaviour was recorded by the same gated test.
- **Fixed (the test failed on main):**
  - **Run Without Saving** (D-02, JB-29). The selection came from the editor's text while Mix ran the file on disk. With one unsaved comment line above three tests and the cursor in `test b`, main ran `mix test test/demo_test.exs:5`, and real Mix ran `test c`. Tests in files with unsaved changes are now selected by name, with a note. A line in no test is refused. `--only` that matches nothing is Nothing Ran, not Failed (ADR 1160).
    - `ide-exunit/tests/catalog.rs::run_without_saving_selects_the_test_the_cursor_is_in` records main's command.
    - Gated `truth.rs::run_without_saving_runs_the_test_the_cursor_is_in`: main's command ran `test c`, the new one runs `test b`. A test only in the editor gives `NothingRan`.
  - **Cursor down after a redraw** (C-06, JB-31). On main, lines below a cursor-up were dropped, so a program that redrew one line and went back down with `ESC [ B` lost them, and the rewritten line too: `["Resolving", "fetch a ...", "next"]` for five lines. They are now kept until written. `ESC [ B`, `ESC [ E` and line feeds move back over them, within ADR 1142's bounds (64 KiB lines, a 100-line screen) (ADR 1161). `runtime_ui/log.rs` `hardening_o::*`.
  - **The readable view and redraws** (O-01). It took every frame. On main it kept the first frame and never the last (`["Fetching", "a 0%", "b 0%", "done"]`). It now takes only settled lines, and takes a rewritten line's final text again. A progress display shows its first and last frame, not every frame (ADR 1161). `readable/feed.rs::the_log_feed_takes_the_last_frame_of_a_redraw`.
  - **Folders holding only nested repositories** (C-09b, JB-25). On main, `.worktrees/b`, `outer/deeper/inner`, `pair/one` and `pair/two` were listed, and `mixed/notes.txt` with `mixed/repo`. Git lists `.worktrees/`, `outer/`, `pair/` and `mixed/`. Untracked entries now collapse to their highest folder without index entries, as git does, in full and partial refreshes (ADR 1162). `ide-git/tests/status_parity.rs::folders_holding_only_nested_repositories_collapse_as_git_does` compares with `git status --porcelain` in `-unormal` and `-uall`.
  - **Two projects building the shared PLTs** (C-22, ELS-10). Dialyxir copies PLTs with `File.cp!`, and OTP writes them in place (`dialyzer_iplt:to_file` and `dialyzer_cplt:to_file` call `file:write_file`). A run without its own PLT also checks and can rewrite the shared ones. Gated `ide-mix/tests/lint.rs::two_first_runs_build_the_shared_plts_once`:
    - run main's way, two first runs on one fresh core folder both built the Erlang and Elixir PLTs, at the same time (0.0–58.8 s and 0.0–59.5 s);
    - a second project's first run still rewrote the existing Elixir PLT (`Removing 6 modules`, `Adding 6 modules`).
    Iridis's runs now take a per-user lock in the cache folder before they start. They let go once Dialyxir works on the project's own PLT. With the lock, the shared steps ran 0–29.1 s and 29.3–74.4 s, and the Erlang PLT was built once. A waiting run says so in the toolbar, and Cancel ends the wait (ADR 1163). `lint::tests::the_shared_plts_are_done_once_the_project_plt_is_worked_on` and `the_plt_lock_has_one_holder_at_a_time`.
- **U-01 polish** (before and after in `docs/demo/img/ho-*-{before,after}.png`; every item was shot at 1280×720 and 1440×900, light and dark, with main's and this branch's driver builds):
  - The Runtime header's "…" sits right after the last field shown: "OTP 29 …" at 1280×720, "up 12s …" at 1440×900 (ADR 1164; `ho-runtime-header`).
  - A long breakpoint location is cut in the middle of its path: `lib/shop_web/controllers/pro…ontroller.ex:7` (ADR 1165; `ho-breakpoints`).
  - A Packages row shows its lock first and whole ("phoenix_live_reload locked 1.7.0"). The requirement and the umbrella app give way whole (ADR 1166; `ho-packages`; `hex_ui::tests::installed_rows_put_the_lock_first`).
  - Generate's "Array items" hint wraps onto its own line under Add Field and is built once (ADR 1167; `ho-generate-hint`).
  - The Keys sheet with no view focused is "Keyboard Shortcuts". A note says to click a panel or the editor for its own keys (ADR 1168; `ho-keys-sheet`; `keys::tests::with_no_view_focused_the_sheet_is_keyboard_shortcuts`).
  - The graph's minimap moves to the corner with no cards under it, and stays while that corner is clear (ADR 1169; `ho-minimap`). `scene::tests::the_minimap_sits_where_no_card_is`: main is always bottom right. `steady_frames_allocate_nothing` now includes the corner choice and still allocates nothing.
- **Perf, paired and alternating** (`log-flood-50k`, `cargo xtask perf-e2e --exe`, release builds of main d518b31 and this branch, 3 rounds of 5 runs, llvmpipe in the run container):
  - Round 1 (load 4.9–8.2): `log.flood.frame` p95 main 2.7 ms, branch 12.2 ms. `log.flood.latency` p95 89.2 and 88.0 ms. The 12.2 ms was one frame of 9 in one run, and main had a 10.9 ms frame in the same round. With 8 frames a run, the p95 is the worst frame.
  - Round 2 (load 8.2–8.6): frame 3.1 and 4.1 ms; latency 58.6 and 59.1 ms.
  - Round 3 (load 7.0–8.0): frame 2.3 and 2.8 ms; latency 58.1 and 57.9 ms.
  - The append per 4 KiB chunk is level (p50 12–26 µs on both). Budgets 8 and 100 ms. No budget change.
  - The graph's corner choice is one pass over the visible cards per frame, only while the minimap is drawn, with no allocation.
- **Checks:**
  - fmt; `perf check-budgets` (48, valid); xtask tests (81); `check-hot`; `cargo deny`; known-limitations, then `--check`.
  - Workspace tests without ide-ui: 1,268 passed, 0 failed, 145 ignored (main 1,264 and 143; the 2 new ignored are this batch's gated tests).
  - ide-ui in Docker: clippy with and without `--features driver`; tests 356 passed, 2 ignored (main 349); journeys 17/17 and redaction; crash cases 11/11 and redaction.
  - Gated suites (release, Elixir 1.20.5 / OTP 29.2, `HEX_OFFLINE=1`): ide-exunit `elixir` 7, `phase_d` 8 and `truth` 4; ide-mix `lint` 7. All passed.
  - check-macos; Windows clippy (`cargo xwin clippy --all-targets`) for ide-exunit, ide-git, ide-mix and ide-ui.
- **O-01 open items after hardening O** (readable output):
  - **Not done:**
    - **Show Process** searches the process table by the crash's registered name. A crash of an unnamed process has no Show Process.
    - The explanation card under an error is mouse-only. Its text is also in the problem popover and in TEST RESULTS.
    - Test logs open in a readable tab in the editor area, not inline in TEST RESULTS.
    - The terminal is not recognised continuously: it has links and **Open Last Error in Readable View** only, as the ticket says.
    - Pasted text and the dock classify frames by the folder's own apps (`apps/*`, the folder name) only.
    - Events 0x04E0–0x04EF are reserved but unused: records are polled with LOG_READ.
    - A multi-line progress display that redraws with cursor movement shows its first and its last frame in the readable view (the model is append-only); the run console shows only the last.
- **C-06 open items after hardening O** (run dock and configurations):
  - **Not done:**
    - An IEx configuration cannot keep IEx's own options (`--sname`, `--dot-iex`, `--erl`). Use a Custom configuration with the program `iex`; the form says so.
    - A run's console redraws within a 100-line screen: a cursor-up never reaches further than 100 lines above the end.
- **D-02 open items after hardening O** (runner and reruns):
  - **Not done:**
    - With two test modules in one file that both have a test of the same name, Run Test on one runs both. The note says so.
    - Run Without Saving selects a test in an unsaved file by its name: a test renamed or added only in the editor is not on disk, so the run says No tests ran.
- **C-09b open items after hardening O** (git; batch L's list without the nested-repository item, fixed here, and the gutter-marker item, fixed by batch K2, ADR 1138):
  - **Not done:**
    - On a case-insensitive file system (macOS by default) git does not see a case-only rename made in Files (`core.ignorecase`); use `git mv` in the terminal.
    - Files edited inside a submodule don't mark the submodule as modified (ADR 0223); a new commit in it does.
    - No inline end-of-line blame: blame is the gutter column only (the editor has no end-of-line text yet).
    - Blame Line opens the commit view, not a popup.
    - Lines edited since the blame show "Not Committed Yet" until the next save.
    - Unstage Hunk at the cursor maps editor rows to the staged text approximately when staged and unstaged changes overlap.
    - The UI finds `git` once per run on `PATH` and the install locations; it does not skip `PATH` entries inside the project.
    - A push sets an upstream only when the repository has exactly one remote.
    - No commit graph or log tool window: Git Log is a picker of the last 500 commits.
- **C-22 open items after hardening O** (Dialyzer):
  - **Not done:**
    - A `mix dialyzer` started outside Iridis (a terminal, a script) does not take Iridis's PLT lock, so it can still race an Iridis run on the shared PLTs. Only Dialyxir or OTP writing PLTs atomically fixes that.
    - Dialyzer on save (on demand only, as specified).
    - A UI override of Credo's `strict:` (`.credo.exs` decides).
    - Disable for several lines or for the file.
    - Persisted Problems filters.
    - An IDE perf scenario for Credo on save (`perf/*.toml` is lead-only).
    - A save during a run can leave the next result's positions one save behind until the coalesced follow-up run lands.
    - A diagnostic popover stays open when the pointer leaves the editor straight from a squiggle (gpui-kit closes it on the next move over the text). This is not new: N-01's explained popovers do the same.
- **U-01 open items after hardening O** (the design pass):
  - **Not done:**
    - At 1280×720 with the Files sidebar, the Console dock and the inspector open, the Supervision graph opens with the application cards cut at the canvas's left edge (its first view keeps reading distance from the graph's start).
    - Packages rows put the lock before the requirement, unlike `mix.exs`; the tooltip has the whole line.
- **Not done (batch O):**
  - The Mac and Windows checks are the founder's ("Follow-ups and polish (hardening O)" in `docs/demo/README-macos.md` and `README-windows.md`).
  - Upstream reports worth filing (not filed; GitHub is read-only here): Dialyxir building each PLT into a temp file and renaming it, and OTP Dialyzer writing PLTs atomically.

## 2026-12-24 — Lead: hardening batch O merged

- **Merged `ticket/hardening-o`** (ADRs 1160–1169) on top of N and the upstream list. Docs conflicted and both sides were kept. Two files changed in both O and N, `workspace.rs` and the alpha journeys; both merged without conflict.
- **Lead review:**
  - Two of the twelve screenshots were opened (Packages, Supervision graph); neither shows personal details.
  - The minimap now sits in the empty top-left corner.
  - Packages rows now read "locked 1.7.0 · ~> 1.2". I accept that order (ADR 1166): the lock text is never cut.
- **Flaky test fixed (lead):** N's new `paths::tests::command_line_names_and_positions_open` failed in one of three full ide-ui runs. It shared the temp folder `iridis-paths-<pid>` with the older `startup_takes_folder_and_files_from_arguments`, which removes that folder when it ends.
  - The new test now has its own folder.
  - 5/5 full runs pass.
  - No other tests share a temp folder name: a scan of `temp_dir().join(format!(…))` found only tagged names.
- **Checks on the combined tree, all pass:**
  - fmt; check-budgets (48); xtask tests (81); check-hot; known-limitations `--check`; deny; helper `--check`.
  - Workspace tests without ide-ui: 1,295 passed, 0 failed, 145 ignored.
  - ide-ui clippy, with and without `driver`: clean. ide-ui tests: 364 passed, 2 ignored.
  - Journeys 17/17 and crash cases 11/11, redaction passing in both.
  - Windows xwin clippy `--all-targets` for ide-ui, ide-mix, ide-git and ide-exunit: clean.
- Commit `f42274c`'s message says the readable view shows "only a redraw's last frame". It shows the first frame and the last; ADR 1161 has it right.

## 2026-12-24 — Lead: hotfix, typing next to a multi-byte character crashed the editor

- **Found by an independent read-only review** of the code since 0f1d8de.
- **The bug:** `editor/line_endings.rs` `needs_converting` runs on every edit of an editable file. It sliced the rope one byte either side of the insertion, and ropey 2's byte slices panic inside a character. Typing next to `é`, an emoji or CJK, or pressing Enter there, crashed the editor in any file, Vim on or off.
  - It came in with batch K1 (ADR 1112), merged as f2725a5.
  - The journeys type only ASCII.
- **Fix:** the window is widened to whole characters (`floor_char_boundary` / `ceil_char_boundary`). A neighbour's last byte is never `\r`, so the line-break logic is unchanged.
- **Test:** `line_endings::tests::edits_next_to_multi_byte_characters_are_checked_without_panicking`. Without the fix it panics with "byte index is not on a char boundary"; with it, it passes. ide-ui clippy (both) clean; ide-ui tests 365 passed, 2 ignored.
- The review's other text-model and Vim findings go to a hardening batch. They include more CRLF corruption from Vim commands, two Vim engine panics on grapheme clusters, and an LSP desync when an edit splits `\r\n`.
## 2026-12-24 — Hardening batch Q: data-safety findings of an independent review (ADRs 1180–1188)

- **Hardening batch Q done on Linux** (ADRs 1180–1188), on branch `ticket/hardening-q`. No new features (ADR 0711). A read-only review of batches H–O listed nine ways to lose or corrupt a user's files or unsaved text. Each was verified before it was fixed, and each was Exposed. "Failed on main" means the test was run against main's code (the fixed lines swapped back for the run where the test needs this branch's hooks).
- **Fixed (the test failed on main):**
  - **Q-1, unsaved text in kept tabs** (ADR 1180). A tab closed by Move to Trash, or by a Git Discard of untracked work, keeps its document for Undo. Its unsaved text was dropped in three ways: at quit (the prompt counted open tabs only, and shutdown deleted the snapshot), at the end of the 10-minute Undo window, and through Git Discard's guard, which compared whole paths, so a dirty `new/a.ex` did not stop the Discard of `new/`.
    - A kept document that closes for good now writes its text to a snapshot of its own in `held/` (`DocStore::close_keeping`, `recovery::kept_path`). Restore Unsaved Changes… and the next start offer it. The window's end says "Kept the unsaved changes to money.ex: Restore Unsaved Changes… brings them back".
    - The quit prompt counts kept tabs when it asks about open ones, and its detail says their text is kept. With only kept tabs unsaved, nothing is lost by quitting, so nothing is asked.
    - Git Discard refuses while a file at or under a discarded path has unsaved edits.
    - Journey `trash-undo` steps 6 and 7 (main: "the Undo window ended and the unsaved text was dropped (held: 0, …)"; "after quitting with a kept tab's unsaved text, the next start offered nothing"). `ide-doc/tests/recovery.rs::close_keeping_keeps_the_unsaved_text`. `editor/git_marks.rs::files_under_a_discarded_folder_count` (main's comparison: "assertion failed: is_under("/p/new/a.ex", "/p/new")").
  - **Q-2, held snapshots replaced** (ADR 1181). Triage deleted a held snapshot of the same file before moving another in. Two windows dying with one file dirty kept one text. Decide Later, then a new edit and a crash, deleted the text kept for later. Now a move never replaces (a hard link that fails on a taken name, then the next free `-<n>` name). Same text is a duplicate. Each file's newest snapshot is offered, and the row says "· 1 older version kept for later". `recovery.rs::held_snapshots_of_one_file_are_all_kept` (main: "a held text was deleted").
  - **Q-3, a failed Undo of Move to Trash** (ADR 1182). The entry went even when a restore failed, and its kept tabs stayed kept with no expiry. The items that fail now stay undoable with their tabs and a fresh window ("… Undo tries again"). Tabs that can't come back close with their text kept. Journey `trash-undo` step 5, a read-only folder (main: "a failed restore lost its Undo: undoable 0, parked [money.ex, dirty]").
  - **Q-4, a recovery folder being claimed** (ADR 1183). Triage took a `run-*` folder without `owner.lock` as dead and removed it, while a starting Iridis was between making the folder and locking it. Triage now creates and locks a missing lock file itself, and a claim that finds the lock taken, or its folder gone, moves to the next name. `recovery.rs::a_folder_being_claimed_is_not_taken` (main: the claim failed with `NotFound`).
  - **Q-5, long file names** (ADR 1184). The temporary name added about 23 bytes, so a 230-byte name could not be saved. Past 255 bytes the name part is now cut to a prefix plus `~` and a hash, and the sweep matches it to its file. `ide-write/tests/faults.rs::a_file_with_a_long_name_can_be_saved` (main: "230-byte name: … File name too long (os error 36)"). `sweep::tests::shortened_copies_of_long_names_are_matched_to_their_file` (without the lookup, the identical copy went to the trash).
  - **Q-6, a git the process scan can't see** (ADR 1185). Removing a live `index.lock` can corrupt the index, and a scan misses gits on other machines, in WSL, in Docker Desktop's VM, or outside Iridis's own sandbox. Iridis now never removes the lock where that may be so (network, FUSE and 9P file systems; UNC, WSL and network drives on Windows; network file systems on macOS; a dev container on macOS and Windows; Iridis in a Flatpak or a container). The message says why and names the file. The run container is a container, so the crash case `mid-commit` now expects the lock kept (main: "removed the lock from inside a container, where a git outside it cannot be seen"). `lock::removal_tests::a_lock_a_git_could_hold_unseen_is_kept`.
  - **Q-7, Windows hard links** (ADR 1186). The Windows writer never checked links and always renamed, which splits them. The link count now comes from the handle (`GetFileInformationByHandle`), and a linked file is written in place. `hard_links_stay_one_file` now runs on Windows too: a founder check. xwin clippy is clean.
  - **Q-8, keys typed during a reload** (ADR 1187). A reload whose buffer moved on replaced the whole text. If the buffer now differs from its saved text, nothing is applied, and the changed-on-disk banner asks again. Journey `reload-keeps-undo` step 7, with a driver-build gate that holds the read (main: "the reload threw away text typed while it read: dirty false notice Null").
  - **Q-9, the settings lock** (ADR 1188). Open Settings' key-list append and starting files, and the Neovim import's keymap write, now run under `settings.lock`, as `update_in` does. `workspace_chrome.rs::the_key_list_waits_for_the_settings_lock` (main: "the key list was lost") and `nvim_import/view.rs::the_keymap_import_waits_for_the_settings_lock` (main: "the import was lost").
- **Test hooks, driver builds only:** `IRIDIS_JOURNEY_UNDO_WINDOW_SECS` (`workspace_trash.rs`) and `IRIDIS_JOURNEY_RELOAD_GATE` (`editor/reload.rs`). Batch P's driver command files are untouched.
- **Perf:** no hot path changed beyond a name-length check in `ide_write::temp_path`. `ide_write::write` of 1 KiB, 2,000 times, median of 5, release build, main and branch alternating: 5,380 / 3,389 µs (load 17.0 / 15.6), 4,541 / 4,056 µs (20.3 / 42.3), 3,696 / 4,189 µs (27.4 / 41.7). fsync dominates, and the difference flips between rounds, so none can be put down to the change. The host was shared with other agents' builds.
- **Checks, all pass:**
  - fmt; check-budgets (48); xtask tests (81); check-hot; known-limitations `--check`; deny.
  - Workspace tests without ide-ui: 1,302 passed, 0 failed, 145 ignored (main 1,295).
  - ide-ui clippy, with and without `driver`: clean. ide-ui tests: 369 passed, 2 ignored (main 364).
  - Journeys 17/17 with redaction passing. Crash cases: the first full run failed `mid-commit` only, on the test reading the wrong field, fixed. The second full run passed 10/11, with redaction passing: `mid-credo` failed once with a killed Credo run leaving `erl_crash.dump` in the project. The host load was about 27 and the macOS check ran beside it. Alone it passed 3/3, and it had passed in the first full run.
  - Windows xwin clippy `--all-targets` for ide-write, ide-fs, ide-git, ide-doc, ide-ui and xtask: clean. check-macos: type-checks and clippy-clean.
- **Not done (batch Q):**
  - Founder checks: on Windows, `hard_links_stay_one_file` and the WSL and network-drive refusals; on macOS, an SMB share's lock and a dev container's (steps in `docs/demo/README-windows.md` and `README-macos.md`, "Data safety (hardening Q)").
  - Older held versions of one file are offered one at a time: the newest first, the next at the following start or Restore Unsaved Changes….
  - With only kept tabs unsaved, quitting asks nothing, because their text is kept.
  - In a container or a Flatpak, Remove Stale Index Lock never removes the lock; the user deletes it. Dev-container detection is a heuristic (a `.devcontainer` folder or file within four levels, macOS and Windows only). WSL1's drvfs is not detected from inside WSL.
  - On Windows a file that cannot be opened to read its link count counts as one link, as before.
  - Open finding, not batch Q's (its code is untouched here): under heavy load a killed Credo run can still leave `erl_crash.dump` in the project. It looks like the reaper's ordering (ADR 0210): the VM's `erl_child_setup` goes before the VM. Seen once in four `mid-credo` runs.
  - Upstream, worth filing (not filed): GPUI's fallback prompt on Linux has no accessible labels or keys, so neither a test driver nor a screen reader can answer it.

## 2026-12-24 — Lead: batch Q merged (b1c2b97), and a snapshot-key clash fixed at the merge (ADR 1189)

- **Merge review:** I read the recovery changes (claim and triage locking, `hold`/`place`, `close_keeping`, quit and shutdown). The claim/triage race has no order in which both win. A held snapshot is never replaced. Shutdown's `drop(store)` waits for the kept-text writes.
- **Found at the review, fixed (ADR 1189):** a snapshot's name is its path's hash, and the editor opens every tab as a new document. A tab kept after Move to Trash and a new tab of a file made again at that path shared one snapshot file: a crash kept one text, and closing the kept tab (Q's `close_keeping`, or `close` before) deleted the open tab's snapshot. A document whose path key is taken now gets a unique key. `ide-doc/tests/recovery.rs::two_documents_of_one_path_keep_their_own_snapshots` fails without the fix ("one snapshot overwrote the other") and passes with it.

## 2026-12-24 — Lead: three fixes from the independent review of batch Q (ADR 1147)

- **Review:** a read-only reviewer audited batch Q's code (d282c61..78a8f66). Its three most severe findings were confirmed by reading and fixed here; the rest go to hardening batch S.
- **Fixed:**
  - With recovery off (no data folder, or the claim failed), a kept tab's text was dropped while the app said "Kept…", and quit asked nothing. Now nothing claims to be kept without a snapshot writer: a dirty kept tab stays in memory until quit, which asks about it and says its text would be lost. `editor/parked.rs::tests::without_recovery_unsaved_text_is_not_reported_kept`.
  - When `held/` could not be written, the keep job wrote nothing. It now falls back to the instance folder (`kept-<key>-<n>.snap`), which triage offers next start. `ide-doc/tests/recovery.rs::a_kept_text_survives_an_unwritable_target` fails without the fallback ("the kept text was lost").
  - On Windows, opening a delete-pending `owner.lock` is refused with `PermissionDenied`, which aborted the claim (recovery off). The claim now moves to the next name. A founder check by nature.
- **To batch S:** a reload that marks stale text clean after a save during the read; Open Settings blocking the UI thread on `settings.lock`; `place`'s check-then-rename without hard links; `unseen.rs` gaps (WSL2 interop, vboxsf, WSL1 drvfs); and the `mid-credo` crash-dump flake.

## 2026-12-24 — Hardening batch R: text model, Vim and LSP positions, from an independent review (ADRs 1190–1198)

- **Hardening batch R done on Linux** (ADRs 1190–1198), on branch `ticket/hardening-r`, from main 68c4638. No new features (ADR 0711). An independent read-only review reported 13 findings. Each was confirmed by a test that failed on main, then fixed. None was wrong. "Failed on main" means the test was run against main's code, with the new test files and the simulator's helpers copied over. The Vim tests cite the `:help` tags they follow. No Vim, Neovim, IdeaVim, Zed or VSCodeVim code was used.
- **Fixed (the test failed on main):**
  1. **Esc after a combining mark or a skin tone** stepped back into the cluster, and the next key panicked (`is_char_boundary` assertion). Esc now steps back over a whole cluster (`:help i_<Esc>`; ADR 1191). `vim::tests::hr::leaving_insert_mode_steps_back_over_a_whole_cluster` (main: panicked).
  2. **The line-ending check left the last break an edit made LF**: `=G` in a CRLF file gave `  end\nend`, and pasting `c\n` over the line `a\r\n` gave `c\nb\r\n`. The converted span now takes every break the edit made (ADR 1192). `editor::line_endings::tests::the_converted_span_covers_every_break_the_edit_made`; `reindenting_a_crlf_file_keeps_crlf` (main: `…  end\nend`).
  3. **Vim positions between `\r` and `\n`.** Empty CRLF lines looked like a line holding `\r`, so `vd`, `vy$p`, `ylvp`, `vipy` then `x`, `i!` or `dw`, `E` and `<Space>` gave other results than on LF text. `\r\n` is now one unit, boundaries are exact over the rope, and the caret is moved to a cluster's start where it enters the engine and after each run of keys (ADR 1190). `crlf_empty_lines_are_one_line_break` and the CRLF table rerun (main: 12 of 478 runs failed).
  4. **Insert `<C-w>`, `<C-u>` and `<C-h>` at a line start** left a lone CR (`ab\rcd`). They take the whole break (ADR 1192). `insert_deletes_at_a_line_start_take_the_whole_break` (main: 10 failed).
  5. **A linewise put after a last line with no break** left `\r`: `ddp` on `a\r\nb` gave `b\r\na\r`; `yjGp`, `Vyjp`, `:y` then `p`, `"2p` and `:d` then `gp` too. The register's own break goes first (ADR 1192). `a_linewise_put_after_the_last_line_leaves_no_cr` (main: 12 failed).
  6. **The language server's text drifted** when an edit started or ended between `\r` and `\n`: an insert there, or a reload from CRLF to LF (an empty LSP range, so the server kept its `\r`). The range is widened over the pair (ADR 1196). `ide-lsp` `pos::tests::the_servers_text_follows_every_edit` (a proptest against a model server; main: server `…€a\r\na`, editor `…€\ra\na`) and `a_change_between_cr_and_lf_is_widened`.
  7. **A recursive macro that never fails** kept its replay queued past the step cap, with no message: keys typed next ran behind it, and the undo group stayed open. At the cap the replay is dropped, the group closes and the status bar says "Macro stopped after 200,000 steps: nothing in it failed, so it would not end". Esc, `<C-[>` or Ctrl-C typed during a replay interrupts it (ADR 1195). `a_runaway_macro_stops_and_gives_the_keys_back` (main: no error) and `esc_or_ctrl_c_interrupts_a_running_macro` (main: `a!\nb!\nc!\nd!\ne!`, the replay ran to the end).
  8. **Replace-mode Backspace** put back one code point: `Rz<BS><Esc>` on a decomposed `é` gave `ex`, on `👍🏽` gave `👍`. It puts back the whole cluster (ADR 1191). `replace_mode_backspace_puts_back_the_whole_cluster` (main: 3 of 3 failed).
  9. **Visual `r`** replaced code points: `vr-` on a ZWJ family gave five dashes. It maps clusters (ADR 1191). `replace_put_and_case_work_on_clusters` (main: 7 of 7 failed, with item 11).
  10. **HEEx `gc` nested comments**: `<%!-- a --%>` and `b` became `<%!-- <%!-- a --%> --%>`, and the unit test asserted a wrong output. A line holding `--%>` is left alone, a commented line is not wrapped again, and a notice says how many lines stayed (ADR 1198). The `ide-index` `editing::tests` HEEx cases, corrected.
  11. **Charwise `p`, counted `r` and `~`** left the cursor inside a cluster (`2r🇩` gave `🇩¦🇩c`). The cursor goes to the start of the last cluster put, segmented with its neighbours (ADR 1191). `replace_put_and_case_work_on_clusters`.
  12. **Windows Alt+Shift+digit and Alt+punctuation** were taken as composed characters, so the terminal sent `*` instead of `ESC *` and Vim saw `*` instead of `<M-*>`. Only Ctrl+Alt (AltGr) composes on Windows, Option on macOS, nothing on Linux (ADR 1197). `ide-term` `keys::tests::alt_shift_digits_and_punctuation_stay_meta` (main: `[42]`, want `[27, 42]`); the `vim::keys` Meta test also checks `nmap <M-*>` matches.
  13. **`gv` after an edit** panicked ("byte index is not on a char boundary"): the saved selection did not move with edits. It moves as marks do (ADR 1193). `gv_after_an_edit_follows_the_text` (main: panicked).
- **Standing defences** (ADR 1194):
  - `every_case_table_gives_the_same_result_on_crlf_text`: every case of the 16 Vim case tables reruns on CRLF text with the editor's line-ending check. The result must be the CRLF copy of the LF result. No case is exempt.
  - `random_keys_over_hard_texts_never_panic_or_split_a_cluster`: 24 fixed seeds × native and simulated insert × 8 texts (CRLF, lone CR, combining marks, ZWJ, flags, an 80-mark cluster, CJK with tabs, empty) × 40 commands drawn from 108. No panic, no caret inside a character after any step, and a caret on a grapheme boundary when the keys have run. Failures print a minimised key list. Main: 312 of 384 runs failed. After the 13 fixes it still found slips, now fixed: linewise put and `:t` read the last byte of a multi-byte text as a character, visual `p` of a text ending in `\r\n` left the caret inside the pair, a delete that joined two regional indicators left the caret inside the new flag.
  - The **`crlf-line-endings` journey** now types `é e\u{301} 👍🏽 漢字` with Vim off, then Left and Enter between `漢` and `字`. With Vim on it types `# vim ñ🇫🇷中`, then Esc (onto `中`), `i` Enter and `k$x` (the whole flag). The saved file must hold both splits, CRLF only. Run against d282c61 (main before the hotfix 68c4638), the step crashes the app at its first non-ASCII character: `line_endings.rs:42:27`, "byte index is not on a char boundary". So the journeys would have caught that bug.
- **Perf:** `edit.input` (the in-app driver, a 10k-line file, 200 keys), release builds of main 68c4638 and this branch, llvmpipe under Xvfb in `iridis-linux-run:spike`. Four rounds, alternating order, Vim off and on (16 runs). The 1-minute load was 5.7–36.5 (batches P and Q were building), so single runs are noisy.

  | p95, rounds 1 / 2 / 3 / 4 | Vim off | Vim on |
  |---|---|---|
  | `input_handled_ms`, main | 2.10 / 2.09 / 1.18 / 1.26 | 2.20 / 2.11 / 1.55 / 2.02 |
  | `input_handled_ms`, branch | 2.16 / 1.73 / 2.47 / 1.32 | 1.52 / 2.73 / 1.70 / 1.52 |
  | `input_work_frames_p95`, main | 0.42 / 0.43 / 0.24 / 0.28 | 0.43 / 0.60 / 0.34 / 0.42 |
  | `input_work_frames_p95`, branch | 0.43 / 0.38 / 0.61 / 0.32 | 0.36 / 0.62 / 0.42 / 0.29 |

  Paired medians (branch − main): Vim off +0.06 ms handled and +0.03 frames of work; Vim on −0.18 ms and −0.03 frames. Both are inside the run-to-run spread (±0.6 ms), and every run is under the 1.0-frame budget. With Vim off, typing ASCII runs no new code (the line-ending check's first test is unchanged). With Vim on, the caret checks are two byte reads per step and one after the run. 0 lost keystrokes, and every run typed the same text (one text hash).
- **Checks:**
  - fmt; `perf check-budgets` (48, valid); xtask tests (81); `check-hot`; `cargo deny check`; known-limitations regenerated (one new line, the step cap), then `--check`.
  - Workspace tests without ide-ui: 1,298 passed, 0 failed, 145 ignored (main 1,295 and 145).
  - Gated: `ide-term --test g4` (Elixir 1.20.5 / OTP 29.2). ide-index's gated suites need a downloaded corpus and ide-lsp's need Expert and Hex, so they were not run.
  - ide-ui in Docker: clippy with and without `--features driver`; tests 379 passed, 2 ignored (main 365); journeys 17/17 and redaction; crash cases 11/11 and redaction.
  - `check-macos`; Windows clippy (`cargo xwin clippy --all-targets`) for ide-lsp, ide-term, ide-index, ide-ui and xtask.
- **ADRs:** 1190 (grapheme boundaries, `\r\n` as one unit, the caret normalised), 1191 (Esc, put, `r`, `~`, Replace Backspace), 1192 (line-ending span, linewise put, insert deletes, insert start), 1193 (`gv`), 1194 (standing defences), 1195 (runaway macros), 1196 (LSP widening), 1197 (Alt as Meta by platform), 1198 (HEEx comments don't nest). 1199 is unused. No protected files changed.
- **Outside Vim:** `ide-lsp` (`pos.rs`, `actor.rs`), `ide-term` (`keys.rs`), `ide-index` (`editing.rs`), `editor/line_endings.rs`, and in `editor/mod.rs` only the Toggle Comment action and an export; none of batch Q's reload paths. Shared with batch P: `xtask/src/journeys/text_model.rs`, the `crlf-line-endings` journey only (two steps and a helper; no soak code, no driver commands).
- **V-01 open items after hardening R** (Vim mode; batch K2's list, plus the step cap):
  - **Not done:**
    - The `:s` preview shows matches and a count, not the replaced text. The `c` flag is ignored.
    - No search offsets (`/foo/e`), `\zs`/`\ze`/`\%V`, or back-references in patterns.
    - No `:normal`, `:g` or `:sort`. No `za`/`zc`/`zo` (only `zR`/`zM`).
    - No cursor movement inside the command line.
    - `<C-o>` in insert mode splits that insert into two undo steps.
    - `d%` backward from an `end` leaves part of the token.
    - The block cursor does not show on an empty line, and covers only the first character of a ligature such as `|>` (VIM-10).
    - No relative line numbers (VIM-10): gpui-kit draws absolute numbers only.
    - Vim mode covers the editor only: `j`/`k` in the file tree are not Vim keys.
    - On macOS, Option types the layout's character, so `<M-j>`/`<A-j>` mappings don't fire there. There is no setting for Option as Meta (ticket: "Vim: an Option-as-Meta setting on macOS, default off").
    - With a Windows or Linux input method on, normal-mode keys can still open its composition window; what it commits is taken as keys (VIM-09; GPUI has no way to turn the input method off per mode).
    - A `ctrl-alt-<key>` binding in keymap.txt is matched before Vim or the terminal sees an AltGr character on Windows.
    - A macro replay puts in the recorded insert text as it was; in another indentation it is not re-indented.
    - `:s` with `\<`/`\>` uses `regex`'s word edges, so `?` and `!` names don't match at a word end there (searches and `*` do).
    - A macro or mapping that needs more than 200,000 steps for one batch of keys is stopped with a message, even one that would end later.
- **Not done (batch R):**
  - The Mac and Windows checks are the founder's ("Text model, Vim and LSP positions (hardening R)" in `docs/demo/README-macos.md` and `README-windows.md`).
  - The gated Expert suite (`IRIDIS_EXPERT_TESTS`) was not run: it downloads Expert. The LSP change is covered by the proptest against a model server.
  - Upstream report worth filing (not filed; GitHub is read-only here): GPUI on Windows reports Alt+Shift+8 as key `8` with Shift and `key_char` `*`, the same shape as an AltGr character, so a client cannot tell Meta from a composed character without the platform.

## 2026-12-24 — Lead: batch R merged (03d09a9)

- **Merge:** the code merged without conflicts; the docs conflicts kept both sides. Overlap with batch Q was `editor/mod.rs` (different functions) and `xtask/src/journeys/text_model.rs` (different journeys).
- **Combined-tree checks (main c9ba1eb + R):** fmt, check-budgets (48), xtask tests (81), check-hot, known-limitations `--check`, deny and helper `--check` pass. Workspace 1,307 passed, 0 failed, 145 ignored. ide-ui clippy, both, clean; ide-ui 385 passed, 2 ignored. Crash cases 11/11. Windows xwin clippy for ide-ui, ide-term, ide-lsp, ide-index and xtask clean.
- **Journeys 16/17:** `new-project` timed out at load 54 waiting for the editor's focus after Go to File (the file was active, focus on the workspace, the fetch panel just closed). Rerun alone at load 44–48: 2 of 3 passed. The same timeout is recorded for an earlier batch under release builds, so it isn't R's. It may be a real race: the fetch panel closing as Go to File opens the file could take the focus from the editor. Queued for the next hardening batch.
## 2026-12-24 — Hardening batch P: the soak runs the whole IDE, judged by kind; Stage All with a vanished file; free pages after closes and reloads (ADRs 1170–1173)

- **Branch** `ticket/hardening-p` from main a9933cb. Per-class verdicts: `docs/testing/issue-mining/README.md` ("Batch P, per class").
- **The soak (ADR 1170):**
  - One cycle (about 3 minutes) runs ten areas, each optional with `--only` and `--skip`:
    - in the main IDE on `phoenix-with-deps`: `editor` (ADR 0625's cycle), `terminal`, `vim`, `groups`, `generate`, `git` and `bulk`;
    - in a second "lab" IDE, on a scratch copy of `library` with its own Xvfb and cache folder: `debugger`, `runtime` and `iex`. hex.pm cannot run tests or its app without PostgreSQL and the network.
  - The terminal area covers a long-lived shell, three tabs a cycle, 2.7 MB of output and 200,000 bells.
  - Three driver-only commands (`debug-test-at-cursor`, `close-terminal`, `close-view`) go through a `.cmd` file the probe takes. New probe fields: `terminal`, `console_term_focused`, `debug`, `driver_cmds`.
  - **Readings:** handles by kind (ptys, pipes, sockets, inotify, GPU), inotify watches, threads by name, children by kind (shells, Expert, other BEAMs, git) and the X server's memory. They are taken every 30 s, around each area (`areas.csv`) and at each cycle's end (`cycles.csv`).
  - **Judged:** ptys and watches at cycle ends, and shells, BEAMs and Expert apiece, beside ADR 0625's and 1060's slopes.
- **Fixes:**
  - **Stage All** staged nothing when a listed file had been deleted since the last status ("fatal: pathspec … did not match any files"). Missing paths now go to `git rm --cached --ignore-unmatch` (ADR 1173).
  - **Free pages** are given back after tabs close and files reload, once 15 s pass with no trigger (at most 60 s). Before, this happened only after test runs and the first index (ADR 1172).
- **Findings recorded (ADR 1171):**
  - Refresh Project reopens the folder, so it ends the terminals' shells and a running app without asking.
  - Two Experts starting together on one cache folder race, and one engine build fails (upstream).
  - The console keeps the last IEx session's pty until the next run (bounded, by design).
- **Failing on main, passing now:**
  - Stage All: `ide-git/tests/writes.rs::paths_gone_since_the_status_still_stage_the_rest` (main: "fatal: pathspec 'lib/made.ex' did not match any files"). The soak on main's binary failed on it in cycle 7.
  - The trim deadline (`memory::tests::a_release_waits_for_quiet_but_not_for_ever`) is a new API.
  - Paired soak: anonymous memory at cycle ends was 125.2 MiB on main and 92.0 MiB on the branch.
- **Runs** (debug build with `--features driver`, `iridis-linux-run:spike`, each IDE on its own Xvfb; ADR 1171):
  - **Trial, all areas** (main's binary): 14 minutes, load 2.9. The workload ran. The slopes were the first cycle's caches filling (a 6-minute first cycle against a 2.8-minute warm-up); the cycle ends were flat.
  - **30 minutes on main's binary** (twice; load 6–18):
    - The first stopped at cycle 5: Refresh Project had ended the long-lived shell. The harness now starts a new one.
    - The second stopped at cycle 7 on the Stage All bug. Its main IDE had no Expert engine for cycles 1–4 (the race above). The per-kind check caught that too.
  - **Paired 15 + 15 minutes**, `--only groups,git,bulk`, main's binary then the branch (load 7–16, then 16–3): both passed. Anonymous memory at cycle ends was 125.2 MiB (116.8–130.0) without ADR 1172 and 92.0 MiB (90.5–94.1) with it. The trims took 0.3–7.9 ms on a background thread.
  - **2 hours, all areas, `--hours 2 --keep`, branch**: **passed**. 7,230 s, 37 cycles. Load 4.0 at the start, 10–42 during (other work on the host), 25.8 at the end; the host swapped in the second hour.
    - Main IDE: RSS −44.7 MiB/h, anonymous −21.1 MiB/h, live heap +0.8 MiB/h (142 → 141 MiB at idle), handles −0.4/h, threads −0.3/h.
    - Main IDE at every cycle end: watches 205, ptys 3, and descendants 9 (1 shell, 2 BEAMs, 5 Expert).
    - Lab IDE: RSS −43.9 MiB/h, anonymous −19.1 MiB/h, live heap +0.8 MiB/h (76 → 77 MiB), handles −0.3/h, threads −0.3/h.
    - Lab IDE at every cycle end: watches 8, ptys 2, and descendants 8.
    - Per-area means and the full tables are in ADR 1171. The report and samples are kept for the lead (`report.md`, `samples.csv`, `samples-lab.csv`, `areas.csv`, `cycles.csv`).
- **Checks** (Linux):
  - fmt; `perf check-budgets` (48); xtask tests (89, main 81); `check-hot`; `known-limitations` (regenerated, `--check`); `cargo deny check`.
  - Workspace tests without ide-ui: 1,299 passed, 143 ignored (main 1,291), and one failure caused by the container. `ide-proc --test unix`'s `pty_program_crashing_ends_promptly_with_clean_signal_state` fails in `iridis-linux-run:spike`: the container's shell ignores signal 32. It passes on the host (21 passed). ide-proc is untouched by this batch.
  - The ide-proc and ide-mix priority tests failed once, under `nice -n 19` (they check priorities). They passed when run again without `nice`.
  - ide-ui clippy, with and without the driver feature, and ide-ui tests: 358 passed, 2 ignored (main 357). Once, `paths::tests::command_line_names_and_positions_open` failed under parallel load. It passed alone, and in the next full run. It is untouched by this batch.
  - Gated Elixir suites: none for the touched crates (ide-git, ide-ui, xtask).
  - Journeys 17/17 and crash cases 11/11 on the branch binary, redaction passing in both, at load 10–29.
  - `check-macos`, and Windows xwin clippy with `--all-targets` for ide-git, ide-ui and xtask. The first xwin run found three `/proc`-only helpers unused off Linux; they are now allowed there.
- **ADRs:**
  - 1170: the soak runs the whole IDE.
  - 1171: the runs, the findings, and the proposed budgets `soak.watches_slope`, `soak.pty_slope` and `soak.extra_of_a_kind`. These need `perf/budgets.toml` and `fixtures/manifest.toml`, which are protected, so they are for the lead.
  - 1172: free pages after closes and reloads.
  - 1173: Stage All with vanished paths.
  - ADR 1158's coverage list is updated.
- **F-03a open items after hardening P** (journeys, crash cases and the soak; batch B's items carried over):
  - **Not done:**
    - The fetch panel's "Undo the change" offer does not survive an IDE crash mid-fetch; `mix.exs` keeps the new dependency, unfetched, until Mix: Get Dependencies.
    - On a project whose formatter uses a plugin (Phoenix's HTML formatter) and has no `_build` yet, Format Document only explains why it did not format until Expert has built the project, which can be a while after "Expert: ready" on a large project. The `mix format` fallback never compiles the plugin.
    - Refresh Project reopens the folder: it ends the terminals' shells and stops a running app (IEx included) without asking.
    - Two Experts starting at once (two windows, or Iridis and another editor) can race on the engine build in their shared cache; the one that loses runs without its engine, while the status bar says "Expert: ready", until the project is reopened.
- **Not done in this batch:**
  - The soak does not reach a watch limit or sleep and wake (ADR 1158).
  - Its readings by kind (ptys, watches, threads by name, children by kind) are Linux-only.
  - No real GPU's memory is read.
  - The soak does not run on Windows.
  - ZED-15's IME-composition growth and multi-day runs are still Unknown.
  - The proposed budgets are not applied (protected files).
- **Batch O's areas:** nothing touched. The `iridis-readable` threads (the readable output) appear with the first run and stay at two; no growth.
- **Upstream, worth filing (not filed):**
  - Expert 0.2.6: concurrent engine builds in one cache folder race ("could not read file stats …/consolidated/Elixir.Enumerable.beam").
  - GPUI X11's refresh loop (ADR 1158, unchanged).
- **Mac and Windows checks for the founder:**
  - `README-macos.md`, "A long session (hardening P)": the soak in two runs (`--skip` and `--only` the lab areas), terminals closed, IEx and the runtime five times, and a branch switch with 30 files open.
  - `README-windows.md`, "A long session (hardening P)": terminals, IEx and the runtime, the debugger and a branch switch, each with handle and thread counts from Task Manager.

## 2026-12-24 — Lead: batch P merged (b1ef717), soak budgets applied (51)

- **Merge review:** Stage All's new `git rm --cached --ignore-unmatch` for paths gone from the disk was checked against a file edited, staged and then deleted (it stages the deletion without `-f`, as `git add -A` did). The memory release (ADR 1172) runs off the UI thread.
- **Budgets:** ADR 1171's `soak.watches_slope` (30/h, Linux), `soak.pty_slope` (4/h, Linux) and `soak.extra_of_a_kind` (1) are applied to `perf/budgets.toml` and `phoenix-with-deps` in `fixtures/manifest.toml`: 51 budgets.
- **Combined-tree checks:** fmt, check-budgets (51), xtask tests (89), check-hot, known-limitations `--check`, deny and helper `--check` pass. Workspace 1,316 passed, 0 failed, 145 ignored. ide-ui clippy, both, clean; ide-ui 386 passed, 2 ignored. Journeys 17/17 (with `new-project`, at load 9–18), crash cases 11/11. Windows xwin clippy for ide-ui, ide-git and xtask clean.
- **Next:** batch P left one behaviour unchanged because of the hardening window: Refresh Project ends terminal shells and stops a running app or IEx without asking. That can lose work (an IEx session's state, a long-running command), so it goes to the next batch with an ADR.

## 2026-12-24 — Lead hotfix: Esc after an outside edit in insert mode no longer panics (independent review of batch R)

- **Found by an independent read-only review** of batch R's code (c9ba1eb..03d09a9).
- **The bug:** batch R moves an insert session's start when an edit the engine did not make lands before it (`observed_edit`, ADR 1192), but the session's starting text (`at_start`) stays as it was, and `insert::record_span` reads the start as an offset in that text. An outside edit that grows the text above the caret (format on save with Ctrl+S in insert mode, Format Document, a reload from disk) by a byte count that doesn't match the next character's width put the start inside a character, and Esc or an arrow key panicked in a byte slice.
- **Hotfix:** `record_span` keeps every offset on a character boundary of the text it indexes, so it never panics. The record of such an insert can still be off (its `.` repeat), never the buffer.
- **Test:** `vim::insert::tests::a_start_moved_by_an_outside_edit_never_splits_a_character`. Without the guard it panics in `text.rs`; with it, it passes. ide-ui clippy, both, clean; ide-ui 387 passed, 2 ignored.
- **To the next hardening batch** (the review's other findings, all in the same block): the start and starting text must move together; the line-ending conversion reaches Vim as an Undo and a replace, so `o` then `.` or `3o` in a CRLF file joins lines; a Backspace past the insert start moves the start, so `.` deletes the wrong character; a HEEx line with two comments around markup is unwrapped into broken markup; a repeated block `$A` leaves the caret on the line break; and Esc cannot interrupt a macro in the app (the queue runs in one go), so a runaway macro freezes the UI until the 200,000-step cap. The Vim simulator must send edits as the app does (Undo and replace as two edits), or its tests miss these.
## 2026-12-24 — LX-01: a Linux package that installs with one command (ADRs 1210–1213)

- **Done on Linux**, on branch `ticket/linux-package` from main 03d09a9. Packaging and tooling only: the app's code is unchanged. A tester downloads one file and runs `tar xzf Iridis-demo-linux-x86_64.tar.gz && ./Iridis-demo-linux-x86_64/install.sh`. Iridis is then in the app menu, and `iridis` / `iridis path/to/project` work from a terminal.
- **`cargo xtask demo linux`** (ADR 1210) builds the release binary in a new image, `xtask/docker/linux-package.Dockerfile` (`ubuntu:22.04` plus the build packages; tagged with a hash of the file, built when missing). It mounts the host's `~/.cargo` and `~/.rustup`, checks the binary, and writes `Iridis-demo-linux-x86_64.tar.gz` (37 MB; a reproducible ustar writer, `xtask/src/demo/tar.rs`) and a `.build.txt`. The package holds `iridis`, `install.sh`, `uninstall.sh`, `README.md` (new `docs/demo/README-linux.md`, for testers), `THIRD-PARTY-NOTICES.txt`, `VERSION`, the launcher entry template and `sample_project/`. `docs/demo/build-linux-locally.md` is the lead's guide, with a troubleshooting table.
- **Binary checks** (ADR 1211; `xtask/src/demo/elf.rs`, also `cargo xtask demo linux-check <binary>`): glibc symbol versions ≤ 2.35 (the package build needs 2.35; a host 24.04 build needs 2.39 and fails); the interpreter; no RPATH; every linked library on an allowed list **and** in `install.sh`'s table (the build links only libxcb, libxkbcommon, libxkbcommon-x11, libgcc_s, libm and libc); Vulkan and Wayland loaded with `dlopen`; no `.debug_*` sections. The build fails if the binary's bytes hold the build machine's home folder or user name. `--remap-path-prefix` alone left 13 home paths from tree-sitter's C sources, so `-ffile-prefix-map` is passed to C too. `demo windows`/`demo check` and `demo macos` now print the same scan as a warning.
- **`install.sh`** (ADR 1212; POSIX sh, shellcheck 0.8.0 clean) never uses sudo and writes only under `$HOME`: `~/.local/opt/iridis/<version>/` (the binary in `bin/`, away from any `sample_project`, so the last session opens from the menu), a `current` link, `~/.local/bin/iridis`, and `~/.local/share/applications/dev.iridis.Iridis.desktop`. The entry has `Exec="…" %F` and `StartupWMClass=dev.iridis.Iridis`, which matches GPUI's X11 `WM_CLASS` and Wayland app id. It has no icon (the repository has none) and no MIME types. The script first checks glibc ≥ 2.35, x86-64 and the five libraries (`ldconfig -p`, else `ldd`). If any is missing, it prints the one command for apt, dnf, pacman or zypper (from `/etc/os-release`) and exits without writing. It warns when no Vulkan driver is registered and when `~/.local/bin` is not on `PATH`. It refuses to overwrite files that are not its own. Running it again upgrades or reinstalls in place and removes older versions. `uninstall.sh` removes exactly what `.install-record` lists and keeps `~/.local/state/iridis`, `~/.cache/iridis` and `~/.elixir-install`.
- **Install tests in fresh containers** (ADR 1213; `cargo xtask demo linux --smoke`, or `demo linux-smoke` on a built package). All five passed, as a normal user (on Debian 12 the home folder's name has a space):

  | | Missing libraries → printed | Installed, reinstall, upgrade | `iridis` showed the file | Window class | Screenshot | Uninstall |
  |---|---|---|---|---|---|---|
  | Ubuntu 22.04 | `sudo apt install libxcb1 libxkbcommon0 libxkbcommon-x11-0 libvulkan1 libwayland-client0` | ok (desktop-file-validate clean) | 151 ms | `dev.iridis.Iridis` | black (Mesa 23.2) | clean |
  | Ubuntu 24.04 | same | ok | 115 ms | `dev.iridis.Iridis` | drawn | clean |
  | Debian 12 | same | ok | 92 ms | `dev.iridis.Iridis` | black (Mesa 22.3) | clean |
  | Fedora (latest) | `sudo dnf install libxcb libxkbcommon libxkbcommon-x11 vulkan-loader libwayland-client` | ok | 117 ms | `dev.iridis.Iridis` | drawn | clean |
  | Arch (latest) | `sudo pacman -S --needed libxcb libxkbcommon libxkbcommon-x11 vulkan-icd-loader wayland` | ok | 178 ms | `dev.iridis.Iridis` | drawn | clean |

  Times are `editor.file_visible` after process start, on Mesa's software Vulkan (lavapipe) under Xvfb in containers. The 1-minute load was 5–54 during the runs, as other batches were building. They are not budget numbers. Screenshot: `docs/demo/img/lx-ubuntu-24.04.png`.
- **Found:** under Xvfb, Mesa 22.3 and 23.2's software Vulkan (Debian 12, Ubuntu 22.04) shows Iridis's window black, while the app runs normally and reaches `editor.file_visible`. Newer Mesa (24.04, Fedora, Arch) draws it. A tester in a VM without 3D acceleration on those releases may see the same. README-linux.md says so and asks for reports.
- **Checks:** fmt; `perf check-budgets` (48, valid); xtask tests 97 (main 81; 16 new); `check-hot`; known-limitations regenerated (no change), then `--check`; `cargo deny check`; workspace tests without ide-ui 1,323 passed, 0 failed, 145 ignored (main 1,307: the 16 new xtask tests); `check-macos`, and xtask clippy for `aarch64-apple-darwin`; Windows clippy for xtask (`cargo xwin clippy --all-targets -- -D warnings`, in `iridis-xwin:spike`); shellcheck 0.8.0 on both scripts. ide-ui is untouched, so its clippy, tests, journeys and crash cases were not rerun, and no gated Elixir suite applies (only xtask changed).
- **ADRs:** 1210 (format, glibc baseline, image pulls), 1211 (binary checks, path remaps, privacy scan), 1212 (install and uninstall scripts), 1213 (container install tests).
- **Not done:**
  - aarch64 Linux packages; `.deb` and `.rpm` from the same binary; a signed checksum file; signing.
  - An app icon (none exists; the launcher entry has no `Icon=`), and MIME types for Elixir files.
  - Path remapping in the Windows and macOS builds: their privacy scan only warns.
  - The black window under older Mesa's software Vulkan is not reproduced on a real X server or reported upstream.
  - openSUSE (zypper) package names are from the distribution's naming, not a container run.
  - Publishing: nothing was uploaded. Whether the package goes to the `demo-latest` release is the lead's call with the founder.
## 2026-12-24 — Hardening batch S: the rest of the review of batch Q, and the `mid-credo` crash-dump flake (ADRs 1200–1204)

- **Hardening batch S done on Linux** (ADRs 1200–1204), on branch `ticket/hardening-s`. No new features (ADR 0711). Each finding of the review was verified first, and each was Exposed. "Failed on main" means the test ran against main's code, with only this branch's test hooks where the test needs them.
- **Fixed (the test failed on main):**
  - **S-1, a killed Credo run left `erl_crash.dump` in the project** (ADR 1200). Batch Q's guess (the reaper's kill order, ADR 0210) was wrong: the reaper SIGTERMs only the VM, and SIGSTOPs everything before any SIGKILL, so no order lets a VM write a dump. The cause is the IDE's death itself. The tool's stdout and stderr are pipes the IDE reads, and they close the moment it dies. The reaper's SIGTERM comes after, and the VM's shutdown takes time. If Credo prints its JSON in that window, the write fails, the error report to stderr fails too, and the VM halts "during boot" with a dump in its working directory, the project.
    - Reproduced by hand: `mix credo` with both pipes closed wrote a dump every time; SIGTERM 0.8–1.0 s after the start gave none, SIGTERM at 1.1–1.3 s (within about 0.2 s of Credo's output) gave one each time.
    - The crash case under load (22 CPU-burning loops this batch started and stopped, beside the other batches): main failed 11 of 20 runs (load 51–64), and one passing run had a dump after its check. Each dump's slogan was "Runtime terminating during boot", from a failed write to standard error. With the fix: 0 of 22 failed (load 44–99), and no project had a dump after its run.
    - Fix: Iridis's own tool VMs run with `ERL_CRASH_DUMP_SECONDS=0`, unless the user set `ERL_CRASH_DUMP` or `ERL_CRASH_DUMP_SECONDS` (`child_env::no_crash_dump`, `Toolchain::tool_command`). That covers every Mix job except tests, the project probe, the doctor's probe, the formatter runner, the ExUnit formatter's compile, the docs reader, generator previews, New Project, macro expansion, and Expert. The user's own programs keep OTP's default: Run, IEx, test runs, debug sessions and terminals. Every place Iridis starts a BEAM was checked; the list is in ADR 1200.
    - Tests: `jobs::tests::unix::tool_jobs_write_no_crash_dump_and_test_runs_keep_the_default` (main: `Task("credo")`, left `None`, right `Some(Some("0"))`); `child_env::tests::tool_vms_write_no_crash_dump_unless_the_user_chose`; gated `ide-mix/tests/lint.rs::credo_whose_output_closes_leaves_no_crash_dump`, where real Credo has both pipes dropped at once. Its control, the command as main ran it, leaves the dump.
  - **S-2, Open Settings froze the window on `settings.lock`** (ADR 1201). The locked key-list append and starting file ran on the UI thread. They now run on the background executor, and the tab opens on the UI thread. Journey `reload-keeps-undo` step 8: the harness holds the lock for up to 10 s and runs Open Settings File (main: "the window stopped answering while another holder had the settings lock (10381 ms)"; branch: answered in 1,058 ms, the file opened once the lock was free).
  - **S-3, a reload older than a save put stale text in the buffer, marked clean** (ADR 1204). A clean buffer that moved on since the read now has the read's stamp compared with its last disk stamp. If they differ, the file is read again instead of applied. The driver-only reload gate now holds a reread after it has read, and writes `<gate>.held`. Journey `reload-keeps-undo` step 9: another program writes the file and then writes it back, the user types and saves, then the reread lands. Without the fix: "the buffer is not the saved file: dirty false, has the other program's line true, has the saved line false".
  - **S-4, a held snapshot could be replaced where hard links don't work** (ADR 1203). The fallback was `exists()`, then `rename`, which replaces. It is now a copy into a `create_new` file, `fsync`, then an unlink. `recovery::tests::without_hard_links_a_held_snapshot_taken_meanwhile_is_not_replaced`, with test seams (main: "the other triage's snapshot was replaced", left "mine", right "theirs").
  - **S-5, places with programs Iridis can't see** (ADR 1202). Iridis in WSL 1 or 2 is now one of them. It is detected by `WSL_DISTRO_NAME`, the `WSLInterop` or `WSLInterop-late` handler, or the kernel's name, which also covers WSL 1's drvfs. VirtualBox shared folders (`vboxsf`, 0x786F4256) are another. `unseen::tests::wsl_is_a_place_with_unseen_programs` and `virtualbox_shared_folders_are_shared` (main: "WSL_DISTRO_NAME: not detected"; `vboxsf` unknown).
- **Perf:** no hot path changed. `no_crash_dump` adds 230 ns to building a spawn's command (104–120 ns without it, 331–344 ns with it; 200,000 specs, 5 rounds, release, load 22), against tens of milliseconds for a VM's start. Open Settings now does no file I/O on the UI thread. The reload's extra read happens only when a save landed during a read. `unseen` is called only on a failed write to a locked index.
- **Journey files:** `xtask/src/journeys/text_model.rs` (steps 8 and 9). Batch P's soak code and driver commands are untouched.
- **Checks:**
  - fmt; check-budgets (48); xtask tests (81); check-hot; known-limitations `--check`; deny: all pass.
  - Workspace tests without ide-ui: 1,308 passed, 0 failed, 146 ignored (main 1,304).
  - ide-ui clippy, with and without `driver`: clean. ide-ui tests: 372 passed, 2 ignored (main 371).
  - Journeys, first full run: 16/17 with redaction passing. `new-project` failed once on focus under load ("test/f03a_app_test.exs active and focused: not reached within 60 s", focus on the workspace with the file open); none of this batch's code is on that path. It then passed 3/3 alone, and a second full run passed 17/17 with redaction passing. Crash cases 11/11 with redaction passing, `mid-credo` included.
  - Windows xwin clippy `--all-targets` for ide-mix, ide-fs, ide-lsp, ide-hex, ide-exunit, ide-ui and xtask: clean. check-macos: type-checks and clippy-clean.
  - Gated Elixir suites (release, `--test-threads=1`): ide-mix lint 8, probe 1, format 4, generators 3, jobs 1, cells 3, explain 1, learn 2, odd_paths 1, phoenix_ecto 1, warm 3; ide-exunit elixir 7, phase_d 8, truth 4; ide-hex elixir 4, fetch 8, new_project 6; ide-lsp format 1, expert 7. All pass. ide-hex fetch and new_project fail under `HEX_OFFLINE=1`, because their local Hex repository needs Hex online ("Hex is running in offline mode…"). They passed in a container with no network (`--network none`) and without the variable, so nothing could reach hex.pm. Expert's `library_fixture` timed out once at load 15 ("definition never answered"), then passed alone in 9.6 s at load 7.
- **Not done (batch S):**
  - If Iridis is killed during a test run, a Run, an IEx session or a debug session, that VM can still write `erl_crash.dump` into the project, as when the terminal running `mix test` closes under it. Those are the user's programs, whose own dumps are kept. ADR 1200, option D (the reaper keeps the pipes open) would cover them.
  - Iridis's tool VMs write no crash dump at all, even for a crash of their own (a Dialyzer out of memory). Set `ERL_CRASH_DUMP` to get one.
  - In WSL, Remove Stale Index Lock never removes the lock, even when no Windows program uses the repository: the user deletes it.
  - Founder checks: on macOS, a killed Credo run, Open Settings File under a held lock, and recovery on ExFAT; on Windows, the WSL refusal, a killed Credo run, and Open Settings File under a held lock (steps in `docs/demo/README-macos.md` and `README-windows.md`, "Review of batch Q (hardening S)").
  - Upstream, worth filing (not filed): Elixir's CLI, when stdout and stderr are both closed, halts with `erl_crash.dump` ("Runtime terminating during boot", from printing the error to a closed `standard_error`) instead of exiting non-zero.

## 2026-12-24 — Lead: LX-01 (01df280) and batch S (d57edee) merged

- **LX-01 review:** `install.sh` and `uninstall.sh` read for safety: they never use sudo or write outside `$HOME`, validate the version name, delete only folders they marked as theirs, and never follow a link out of `~/.local/opt/iridis`. Publishing the package to `demo-latest` waits for the founder.
- **Batch S review:** `place`'s no-hard-link fallback (`create_new`, `fsync`, then unlink) never replaces a held snapshot.
- **Combined-tree checks:** fmt, check-budgets (51), xtask tests (105), check-hot, known-limitations `--check`, deny and helper `--check` pass. Workspace 1,336 passed, 0 failed, 146 ignored. ide-ui clippy, both, clean; ide-ui 388 passed, 2 ignored. Journeys 17/17, crash cases 11/11. Windows xwin clippy for ide-ui, ide-mix, ide-fs, ide-lsp, ide-hex, ide-exunit and xtask clean.
- **Independent review of batches P and S** (read-only): one data bug, fixed next by the lead (Stage on an unreadable path staged a deletion); the rest go to hardening batch W (a reload re-read storm under a file that keeps changing; crash dumps turned off for user-chosen Mix tasks such as migrations; Open Settings parking an executor thread on a lock that never frees; Parallels `prl_fs` and `/proc` `hidepid`; unordered settings writes from quick zoom keys).

## 2026-12-24 — Lead fix: Stage never stages a deletion of a file it can't look at (review of batch P)

- **The bug:** batch P (ADR 1173) sends paths missing on disk to `git rm --cached --ignore-unmatch`. "Missing" was any `symlink_metadata` error, so a file in a folder made unreadable since the status (a container chowning it, a chmod) was staged as deleted while still on disk, and the next commit deleted it from the repo; the UI said "Staged 1 file". The reviewer confirmed the git half with git 2.43.
- **Fix:** only `NotFound` and `NotADirectory` mean gone; any other error leaves the path to `git add`, which stages nothing for it, as before batch P.
- **Test:** `ide-git/tests/writes.rs::a_path_that_cannot_be_looked_at_is_not_staged_as_deleted` (Unix; skipped as root). Without the fix: "a file still on disk was staged as deleted: [("d", "??"), ("d/f.txt", "D.")]". ide-git tests 21 passed; clippy and Windows xwin clippy clean.

## 2026-12-24 — Lead: Linux package published to `demo-latest` (founder approved)

- Built with `cargo xtask demo linux` from main b5718ef: `Iridis-demo-linux-x86_64.tar.gz`, 37,503,777 bytes, sha256 `e3794f6165b2cd779a365b9a78cf53a2ef11326ce2d3204e9583289c7b5e6e67`, version `0.0.1-b5718efa3014`. Every binary check passed (glibc ≤ 2.35, allowed libraries only, Vulkan and Wayland by `dlopen`, no debug info, no build-machine paths); a second scan of the package for personal details found only third-party authors' addresses in the notices.
- `demo linux-smoke` on Ubuntu 22.04 and 24.04 passed (library message, install, reinstall and upgrade, start from `~/.local/bin` showing the sample file, uninstall). The 24.04 screenshot draws; 22.04's is black under that Mesa's software Vulkan, as ADR 1213 records.
- Uploaded next to the Windows zip (still the 5cd3cca spike build of Dec 18). The release notes gained a Linux section at the top; the title is now "Iridis demo (Linux b5718ef, Windows 5cd3cca)". A download through `gh release download` matched the checksum.
## 2026-12-24 — Hardening batch W: the review of batches P and S (ADRs 1240–1243)

- **Hardening batch W done on Linux** (ADRs 1240–1243), on branch `ticket/hardening-w`. No new features (ADR 0711). Each finding of the review was verified first, and each was Exposed. "Failed on main" means the test ran against main's code, with only this branch's test hooks where the test needs them.
- **Fixed (the test failed on main):**
  - **W-1, rereads piled up under a file that keeps changing** (ADR 1240). Each watcher batch started a disk check with nothing in flight counted, and a check that lost the race read again (ADR 1204) instead of finishing. Now each tab has at most one check or reread in flight. A check asked for meanwhile runs once after it lands, and results older than the newest read are dropped. A read stuck for 60 s no longer holds the next one back. The probe reports `disk_reads { in_flight, peak, started }`, and a driver-only `IRIDIS_JOURNEY_SLOW_READ` file makes rereads 400 ms slower. Journey `reload-keeps-undo` step 10 rewrites a clean 2,000-line file every 10 ms for 5 s with slow rereads. Main: "6 in flight at once", 53 started, peak 7. Branch: at most 1 in flight, 13 started, and the buffer ends as the file, clean. Resident memory with this small file: main 238,972 → 240,580 KiB, branch 239,248 → 240,364 KiB (load 14 and 4). Steps 7 and 9 (ADRs 1187, 1204) still pass.
  - **W-2, crash dumps turned off for Mix tasks the user picks** (ADR 1241). Only `JobKind::is_tooling()` jobs now get `ERL_CRASH_DUMP_SECONDS=0`: compile, format, the deps tasks, `hex.*`, `local.*`, Credo, Dialyzer, `phx.routes` and `ecto.migrations`. Tests, `run`, migrations, rollbacks, generators, `phx.server` and unknown tasks keep OTP's default. `deps.clean` stays on the tooling side: it is Mix's own code deleting folders, unlike what the review said. `jobs::tests::unix::user_chosen_mix_tasks_keep_the_crash_dump_and_tooling_writes_none` (main: `Task("test")`, left `Some(Some("0"))`, right `None`).
  - **W-3 and W-4, settings changes parked executor threads on `settings.lock` and were written in any order** (ADR 1242). One `settings-writer` thread now runs everything that takes the lock, in the order asked. `Settings::update` queues the change and returns, and each caller now calls it on the UI thread, not through the background executor. Changes waiting together are written once. Open Settings File and the Neovim import use `settings::in_order` and await the result. A repeat Open click while one waits shows "Waiting for another Iridis to finish with the settings: the file opens when it is done" (also after 1 s of waiting) and does nothing else.
    - Journey `reload-keeps-undo` step 8 holds the lock, runs Open Settings File 18 more times (cores + 2), sends 20 quick zoom steps, and then has another program change the open `money.ex`. Main: "background work stopped while Open Settings File and zoom waited for the settings lock … not reached within 30 s". With no extra clicks, the 20 zoom steps alone stopped it too. Branch: the reload came while the lock was held, the file opened once it was free, and the file holds the last zoom (17 and 17).
    - The order bug (W-4) did not show in the journey's one run on main (with the clicks taken out so the step could be reached). A scratch model of main's pipeline did show it: a FIFO pool of 16 threads, the writer mutex, `File::lock`, and 20 steps 2 ms apart. It kept a value other than the last in 200 of 200 rounds with the lock held first, and in 8 of 200 without it (load 1–9).
    - `settings::tests::changes_wait_for_the_lock_on_one_thread_and_land_in_order`: with the lock held, 20 updates and an `in_order` job queue in under 500 ms and write nothing. Once the lock is free, the file holds step 20.
  - **W-5, gaps in the unseen-programs check** (ADR 1243). `prl_fs` (0x7C7C6673, "remote" in coreutils' `stat`) is now a shared file system. A `/proc` mounted with `hidepid` other than `0`/`off` is now a place with unseen programs, unless Iridis runs as root or in the mount's `gid=`. `unseen::tests::parallels_shared_folders_are_shared` (main: `prl_fs` not found) and `proc_hiding_other_users_processes_is_a_place_with_unseen_programs` (main: "rw,nosuid,nodev,noexec,relatime,hidepid=2: not detected").
- **Perf:** a reload storm now costs at most one read per tab (13 instead of 53 in the journey's 5 s). Settings changes no longer use background-executor threads. The writer thread idles in `recv`. `unseen` adds two small `/proc` reads, and only on the rare stale-lock path.
- **Journey files:** `xtask/src/journeys/text_model.rs` (steps 8 and 10).
- **Checks:**
  - fmt; check-budgets (51); xtask tests (105); check-hot; known-limitations `--check`; deny: all pass.
  - Workspace tests without ide-ui: 1,340 passed, 0 failed, 146 ignored (main 1,337).
  - ide-ui clippy, with and without `driver`: clean. ide-ui tests: 389 passed, 2 ignored (main 388).
  - Journeys 17/17 and crash cases 11/11, each with redaction passing (load 19–46).
  - Gated ide-mix suites (release, `--test-threads=1`): lint 8, probe 1, format 4, generators 3, jobs 1, cells 3, explain 1, learn 2, odd_paths 1, phoenix_ecto 1, warm 3. All pass. ide-fs has no gated suites.
  - Windows xwin clippy `--all-targets` for ide-ui, ide-mix, ide-fs and xtask: clean (the first run found two Linux-only test helpers unused on Windows; they are gated now). check-macos: type-checks and clippy-clean.
- **Not done (batch W):**
  - The out-of-order zoom write (W-4) never showed in the real app on main. It showed only in a model of main's pipeline. The fix makes the order the queue's by construction.
  - A reread that keeps losing to the user's typing and saving still reads once more each time (ADR 1204), one at a time. ADR 1240's option C, the banner after one retry, was not taken.
  - A disk read stuck for more than 60 s (a hung network mount) lets a second one start. If the first ever lands, its result is dropped.
  - `hidepid` is read only from `/proc/mounts`. A `/proc` hidden some other way, such as a PID namespace without the container files, is not detected.
  - Founder checks, in `docs/demo/README-macos.md` and `README-windows.md` under "Review of batches P and S (hardening W)": a file rewritten in a loop; Open Settings File and zoom under a held lock; on macOS, a Parallels shared folder.
  - Upstream: nothing new worth filing.

## 2026-12-24 — Lead: batch W merged (4d1a3ac); quit waits briefly for queued settings writes

- **Merge:** main had changed only docs since W's base, and the merged code equals the branch, so W's checks stand (workspace 1,340, ide-ui 389, journeys 17/17, crash cases 11/11, Windows clippy clean).
- **Found at the merge review:** ADR 1242's settings writer queues every change, and nothing waited for it at quit, so a zoom or toggle just before Ctrl+Q could be lost with the process (as it could before, when each change was a background task). New `settings::flush(timeout)` waits for what was queued before it; both quit paths call it with 2 s (`SETTINGS_FLUSH`). With another Iridis holding the lock, quit goes on after 2 s and logs it.
- **Test:** `settings::tests::flush_waits_for_queued_changes_but_not_for_ever`. ide-ui clippy, both, clean; ide-ui 390 passed, 2 ignored; journeys 17/17 and crash cases 11/11 with the flush in every quit.

## 2026-12-24 — Hardening batch V: Refresh Project asks first, focus after Go to File, Expert engine starts take turns (ADRs 1230–1232)

- **Scope:** three findings from batch P's soak and the lead's merge checks (ADR 1171). Each was verified first with a test that failed on main 49924b6.
- **Fixes:**
  - **Refresh Project asks first** while something would be cut short: a terminal running a command (Unix: the pty's foreground process group is not the shell's; Windows: the terminal's job holds a process besides the shell and console hosts), the app or IEx, a test run, the debugger or a dependency fetch. A dialog "Refresh Project?" names what ends ("Refresh Project ends 1 terminal."), with Cancel and Refresh. With nothing running it refreshes at once, as before (ADR 1230). VS Code keeps terminals across Reload Window; that was not taken in the hardening window (ADR 1230 says why).
  - **A closing view never takes the focus from a file just opened.** ADR 0623's next-frame check ran before the frame was drawn, so when Go to File's file loaded in between, the new editor was not drawn yet, looked lost, and the focus went to the workspace root. The check now counts a not-yet-drawn handle that was focused after the view closed as kept, and a lost focus goes to the editor area (ADR 1231).
  - **Expert's engine starts take turns per cache folder:** an advisory lock (`<Expert's cache>/iridis-engine.lock`) from the spawn until "Starting engine node" ends, the engine fails or 10 minutes pass. The second window's status says "Expert: waiting for another window". A failed engine (Expert's "Engine build script exited", "Engine build failed for", "Failed to start project node") shows as "Expert: engine failed. Restart?" (red) with Restart Expert, never "Expert: ready" (ADR 1232).
- **Failing on main, passing now:**
  - Refresh: journey `new-project`, new step "refresh project while the terminal runs a command". With main's Refresh Project swapped back in: "Refresh Project asks first: not reached within 60 s"; the folder reopened at once and the `sleep 600` terminal ended (load 1–10). Branch: passes. `ide-proc/tests/unix.rs::pty_says_when_its_shell_runs_a_command` is a new API (main cannot tell); `workspace_refresh::tests` (2).
  - Focus: journey `new-project` with the driver hook `IRIDIS_JOURNEY_LATE_FOCUS_CHECK=1` (runs the focus check again after the editor area's next change, as a slow load does). With main's rule: "lib/f03a_app.ex active and focused: not reached within 60 s … aux=null focus=\"workspace\"" (load 18–23). Branch: both Go to File steps focused within about a second. `focus_lost_tests::a_closing_view_never_takes_the_focus_from_an_editor_just_focused` with main's rule: `assertion failed: !focus_lost(Some(&1), Some((&2, false)))`.
  - Expert: gated `ide-lsp/tests/expert.rs::two_experts_build_one_engine_cache_in_turn` (real Expert 0.2.6 from the local cache, `HEX_OFFLINE=1`, a fresh `XDG_CACHE_HOME` each round, the second project 0–28 s after the first). Main's way (`IRIDIS_EXPERT_RACE_UNLOCKED=1`): 2 of 18 rounds lost the engine in four runs ("Failed to start project node … {:shutdown," at 4 s apart; "Engine build script exited with status: 1" at 28 s), definition never answered, nothing reported (load 6–18). With the lock: 8 of 8 rounds passed (load 3–17); the second session waited 0.8–76.4 s for a cold build and its own start then held the lock 2.0–5.7 s. Unit tests: `engine::tests` (3), `tests::a_second_session_on_the_cache_folder_waits_for_the_first_engine`, `tests::an_engine_failure_in_the_log_is_reported_and_frees_the_lock`, `services.rs::expert_state_tests::a_failed_engine_never_shows_as_ready`.
- **Performance:** nothing on the keystroke or frame path. Refresh Project's check is one `tcgetpgrp` (Unix) or one job query (Windows) per terminal, off the UI thread, before the reopen. The focus check adds one rendered-frame lookup per editor-area change. The engine lock costs a second window the first's engine start when both start together (2.1–5.9 s later than the first with the lock, 1.3–12.5 s on main's way; not paired, see ADR 1232).
- **F-03a open items after hardening V** (journeys, crash cases and the soak; earlier batches' items carried over):
  - **Not done:**
    - The fetch panel's "Undo the change" offer does not survive an IDE crash mid-fetch; `mix.exs` keeps the new dependency, unfetched, until Mix: Get Dependencies.
    - On a project whose formatter uses a plugin (Phoenix's HTML formatter) and has no `_build` yet, Format Document only explains why it did not format until Expert has built the project, which can be a while after "Expert: ready" on a large project. The `mix format` fallback never compiles the plugin.
    - Refresh Project still ends the terminals (it asks first when one is running a command): their shells are not kept across the reopen. Open Folder, Open Recent and closing the window do not ask while a terminal or the app runs.
    - An Expert started by another editor on the same cache folder does not take Iridis's engine lock, so the two can still race; Iridis then shows "Expert: engine failed. Restart?" instead of "ready".
- **Checks** (Linux):
  - fmt; `perf check-budgets` (51); xtask tests (89); `check-hot`; `known-limitations` (regenerated, `--check`); `cargo deny check`.
  - Workspace tests without ide-ui: 1,323 passed, 0 failed, 145 ignored (main 1,316).
  - ide-ui clippy, with and without the driver feature, and ide-ui tests: 391 passed, 2 ignored (main 387).
  - Gated suites for the touched crates (`HEX_OFFLINE=1`, release): `ide-proc --test elixir` 7 passed; `ide-lsp --test format` (ignored) 1 passed; `ide-lsp --test expert` with `IRIDIS_EXPERT_TESTS=1` 8 passed, the race test included (4 rounds). Load 13–40 (other agents on the host).
  - Journeys 17/17 and crash cases 11/11 on the branch binary, redaction passing in both, at load 10–20. `new-project` 28 s.
  - `check-macos`, and Windows xwin clippy with `--all-targets` for ide-proc, ide-lsp, ide-ui and xtask: both clean.
- **ADRs:** 1230 (Refresh Project asks first), 1231 (a closing view keeps the focus on a file just opened), 1232 (Expert engine starts take turns; a failed engine is shown).
- **Not done in this batch:**
  - Keeping terminals alive across Refresh Project (VS Code's way, ADR 1230 option C).
  - The question for Open Folder, Open Recent and closing the window.
  - Expert processes started outside Iridis are not covered by the lock (upstream).
  - The gated race test runs on Linux only (it moves Expert's cache with `XDG_CACHE_HOME`).
- **Upstream, worth filing (not filed):**
  - Expert 0.2.6: take a lock around `build_engine.exs` and the engine node's boot (or build into a temporary folder and rename it into place), and keep a failed engine build visible to the client: its "Starting engine node" progress ends with "Engine node started" after a failure.
  - GPUI on Linux: `window.prompt` uses an unstyled fallback window whose buttons have no accessibility nodes, so automation cannot answer it (already listed, batch Q; Iridis uses gpui-component's `Dialog` for this question).
- **Mac and Windows checks for the founder:** `README-macos.md` and `README-windows.md`, "Refresh, focus and two Expert windows (hardening V)": Refresh with a running command and with IEx, Go to File after a fetch, and two windows on a fresh engine cache.

## 2026-12-24 — Lead: batch V merged (d283bc0)

- **Merge:** the code merged without conflicts (`ide-lsp/src/launch.rs` has both batch S's `no_crash_dump` and V's engine lock); docs kept both sides.
- **Combined-tree checks:** fmt, check-budgets (51), xtask tests (105), check-hot, known-limitations `--check`, deny and helper `--check` pass. Workspace 1,347 passed, 0 failed, 146 ignored. ide-ui clippy, both, clean; ide-ui 394 passed, 2 ignored. Crash cases 11/11. Windows xwin clippy for ide-ui, ide-proc, ide-lsp, ide-mix and xtask clean.
- **Journeys 16/17:** `new-project` failed once at load ~18: Go to File's file never became active (`active` mix.exs, `aux` fetch, `focus` "unrendered"). Alone it passed 3/3. The state matches the review's finding that ADR 1231's rule can leave focus on a view that is never drawn; batch Y has it, with this evidence.
- **Independent review of W and V:** Refresh Project's "is the terminal busy" check misses background jobs, `exec`, and shells without job control (confirmed against a real bash), and a rename reported during a slow reread is dropped: both went to batch X. The rest (the per-user engine lock can hold other windows for 10 minutes; "engine failed" never clears; one panicking settings change loses those coalesced with it; focus on a never-drawn view; `/proc/mounts` read as UTF-8 only) went to batch Y.

## 2026-12-24 — Hardening batch U: the Vim simulator in the app's order; the insert record, CRLF repeats, Replace mode, long macros and HEEx comments (ADRs 1220–1229)

- **Hardening batch U done on Linux** (ADRs 1220–1229), on branch `ticket/hardening-u`, from main 49924b6. No new features (ADR 0711). It takes the seven findings the independent review of batch R left after the hotfix 49924b6, and four more the honest simulator found. "Failed on main" means the test was run against main's engine and editor code with the new simulator and test files. The Vim tests cite the `:help` tags they follow. No Vim, Neovim, IdeaVim, Zed or VSCodeVim code was used. Per-class verdicts: `docs/testing/issue-mining/README.md` ("Batch U verdicts").
- **The simulator first (ADR 1220).** It now sends edits the way the app does: the editor's edit events and the keys handed back to the editor arrive after each run of keys (GPUI defers them), the line-ending check is an Undo and a replace, undo and redo replay a step's exact ranges, an input method's commit is one edit over the whole text, and IDE edits land mid-session through `outside_edit`. A test whose events never settle stops with a message. The fuzz test also types Backspace before the insert start then `.`, `o` then `.`, `3o`, Replace-mode Enter and Backspace, and IDE edits between keys (a line above, an indent, a shrink, a reload, the caret's line).
- **Fixed (the test failed on main):**
  1. **The insert start and its starting text moved apart** when an IDE edit landed mid-insert (a format of the line above, a reload), so `.` repeated the wrong text. An insert session keeps the span it typed: an edit clear of it is made to the starting text too (ADR 1221). `vim::tests::hu::an_ide_edit_mid_insert_leaves_what_dot_repeats` (main: 20 failed, `xy = 1\nxy¦zq`).
  2. **`o` then `.` and `3o` in a CRLF file** gave a blank line and joined the next line: the check's undo moved the insert's start before the new break. Vim skips the check's two events and takes each fixed break instead, and a new line goes after the existing break (ADR 1222). `o_then_dot_and_a_counted_o_in_a_crlf_file` (main: 16 failed, `a\r\nx\r\n\r\n¦xx\r\nb`); the CRLF table rerun (main: 5 of 475); journey `crlf-line-endings` (main: "o then k. made two lines" not reached).
  3. **Backspace past the insert start** moved the start back, so `.` deleted the character after the cursor. An edit touching the span is the session's typing (ADR 1221). `backspace_past_the_insert_start_then_dot` (main: 14 failed, `ayc\nab¦y`); journey `crlf-line-endings` (Backspace then `.`).
  4. **HEEx `<%!-- a --%> <p>x</p> <%!-- b --%>`** was unwrapped into `a --%> <p>x</p> <%!-- b`. A line is one comment only when its first `--%>` is its last. A mixed selection toggled twice still uncomments it all, as VS Code and IntelliJ do (ADR 1224). `ide-index` `editing::tests::two_comments_around_markup_are_not_one_comment` (main: the broken line).
  5. **After `.` or a macro of a block `$A`** the caret sat on the line break. It rests on the last character appended to the first line, as after Esc (ADR 1225). `dot_after_a_block_append_at_line_ends_leaves_the_caret_on_the_text` (main: 12 failed).
  6. **A long macro froze the window**, and Esc typed meanwhile could not reach it. Keys run in slices; a slice is at least 8 ms and as long as the pause before it, up to 100 ms, and the cap counts the whole run (ADR 1228). Journey `vim-mode` (main: no reply to `type b` within 90 s during `20000@b` of `A!`; branch: Esc answered in 0.17–0.35 s, 63–95 of 20,000 appended).
  7. **Replace mode:** Enter then Backspace put back an older character (`Rx<CR><BS>` on `abc` gave `xabc`), and an input method's text was inserted, not replacing or recorded. A break replaces nothing, and Replace mode's committed text goes to the engine as keys (ADR 1227). `replace_mode_enter_then_backspace` (main: 6 failed); `replace_mode_takes_an_input_methods_text_as_typed` (main: 10 failed, `¦漢abc`).
- **Found by the honest simulator, fixed:**
  - **An endless line-ending loop:** an edit putting back the same text in a file of mixed endings was undone and redone without end (the window froze). The check undoes only when it has a conversion (ADR 1223). `putting_back_the_same_text_in_a_mixed_file_settles` (main: never settled).
  - **`u` after `dd` came back** in a mixed file: the check's undo had nothing to undo and its redo made the `dd` again. It redoes only what it undid (ADR 1223). `undo_bringing_back_a_bare_lf_line_stays_undone` (main: `b\r\nc`).
  - **A held key typed after an arrow** (VIM-22 in the app's order): a key the engine hands back is typed by the engine when more keys wait (ADR 1226). `k2::mapping_counts_noremap_and_held_keys` (main: `j¦xab`).
  - **An input method's commit sent marks to the file's start** (gpui-base reports it as one whole-text edit). Such an edit is narrowed to what changed (ADR 1229). `an_input_methods_commit_in_insert_mode_keeps_marks` (main: `gv` gave `¦漢ab\ncd\nef`).
- **Perf (ADR 1228):** the `vim-mode` journey, debug driver builds of main 49924b6 and this branch, llvmpipe under Xvfb in `iridis-linux-run:spike`, alternating, three pairs with the final code at 1-minute load 14–41 (other agents building). The driver polls at about 96 ms.

  | | main | branch |
  |---|---|---|
  | `500@a` of `jk` (1,000 steps): a key typed during it answered | 83–96 ms | 96–97 ms |
  | `500@a`: time to finish (the `x` typed after it landed) | 274–458 ms | 275–476 ms |
  | `50000@a` of `jk` (100,000 steps): a key typed during it answered | 958–1,070 ms | 85–120 ms |
  | `50000@a`: time to finish | 1.32–1.47 s | 1.89–2.63 s |
  | `20000@b` of `A!`, then Esc | no reply within 90 s | Esc answered in 199–347 ms |

  A 1,000-step macro ends within one slice, so it is unchanged. A 100,000-step one takes up to twice its work time, by design, and the window stays live. Four earlier pairs with fixed 8 ms slices took 1.25–7.20 s to finish (main 0.99–1.43 s), so the slice now follows the pause. Typing with no run in progress takes no new code path besides one clock read per run; the insert span is O(1) per edit, and only a whole-text edit (an input method's commit) is diffed.
- **Checks:**
  - fmt; `perf check-budgets` (51, valid); xtask tests (89); `check-hot`; `cargo deny check`; known-limitations regenerated (one new line, Replace mode's composition, and the IDE edit at the cursor), then `--check`.
  - Workspace tests without ide-ui: 1,317 passed, 0 failed, 145 ignored (main 1,316 and 145; the new one is the HEEx test).
  - Gated: `ide-index`'s `corpus`, `incremental`, `reserved_end`, `scan_diff` and `workspace_merge` over the Elixir 1.20.5 sources (`IRIDIS_CORPUS`, release), 5 of 5 passed.
  - ide-ui in Docker: clippy with and without `--features driver`; tests 397 passed, 2 ignored (main 387); journeys 17/17 and redaction (load 9.6–13.3); crash cases 11/11 and redaction.
  - `check-macos`; Windows clippy (`cargo xwin clippy --all-targets`) for ide-ui, ide-index and xtask.
- **ADRs:** 1220 (simulator), 1221 (insert span), 1222 (per-break line endings), 1223 (undo only a conversion), 1224 (HEEx two comments; mixed toggle), 1225 (block `$A` caret), 1226 (held keys), 1227 (Replace mode), 1228 (sliced runs), 1229 (whole-text edits narrowed). No protected files changed.
- **Outside Vim:** `editor/line_endings.rs` (the check's order and its report to Vim), `editor/vim_input.rs` (the Replace route), `editor/mod.rs` `on_edits` (passes the text before the event) and test re-exports, `ide-index/src/editing.rs` (HEEx), and the `vim-mode` and `crlf-line-endings` journeys. None of batch S's reload, recovery or chrome code, and nothing of the Linux package ticket.
- **V-01 open items after hardening U** (Vim mode; batch R's list, plus Replace mode's composition):
  - **Not done:**
    - The `:s` preview shows matches and a count, not the replaced text. The `c` flag is ignored.
    - No search offsets (`/foo/e`), `\zs`/`\ze`/`\%V`, or back-references in patterns.
    - No `:normal`, `:g` or `:sort`. No `za`/`zc`/`zo` (only `zR`/`zM`).
    - No cursor movement inside the command line.
    - `<C-o>` in insert mode splits that insert into two undo steps.
    - `d%` backward from an `end` leaves part of the token.
    - The block cursor does not show on an empty line, and covers only the first character of a ligature such as `|>` (VIM-10).
    - No relative line numbers (VIM-10): gpui-kit draws absolute numbers only.
    - Vim mode covers the editor only: `j`/`k` in the file tree are not Vim keys.
    - On macOS, Option types the layout's character, so `<M-j>`/`<A-j>` mappings don't fire there. There is no setting for Option as Meta (ticket: "Vim: an Option-as-Meta setting on macOS, default off").
    - With a Windows or Linux input method on, normal-mode keys can still open its composition window; what it commits is taken as keys (VIM-09; GPUI has no way to turn the input method off per mode).
    - In Replace mode an input method's composition is not drawn until it is committed.
    - A `ctrl-alt-<key>` binding in keymap.txt is matched before Vim or the terminal sees an AltGr character on Windows.
    - A macro replay puts in the recorded insert text as it was; in another indentation it is not re-indented.
    - `:s` with `\<`/`\>` uses `regex`'s word edges, so `?` and `!` names don't match at a word end there (searches and `*` do).
    - A macro or mapping that needs more than 200,000 steps for one batch of keys is stopped with a message, even one that would end later.
    - An IDE edit that lands exactly at the cursor while typing (not before or after it) counts as typed, so `.` repeats it.
- **Not done (batch U):**
  - The Mac and Windows checks are the founder's ("Vim repeats, Replace mode and long macros (hardening U)" in `docs/demo/README-macos.md` and `README-windows.md`).
  - A macro of edits runs at about 4–5 ms per `A!` in the debug driver build under load (63 runs in 0.25 s), so `20000@a` of it takes well over a minute; it no longer freezes the window and Esc stops it, but the per-edit cost was not looked into.
  - `vim_keys`' two event counters (own edits, events to skip) are taken in order, so a run mixing engine edits with a collapse could count one as the other; no case was found, and none is tested.
  - A second Toggle Comment of a HEEx selection mixing your comments with plain lines uncomments your comments too (ADR 1224, as other editors do).
  - Upstream issues worth filing (not filed; GitHub is read-only here): gpui-base reports an input method's commit as one edit over the whole text; gpui-base's Undo with nothing to undo propagates without saying so.

## 2026-12-24 — Lead: batch U merged

- **Merge:** batch U branched from 49924b6, before batches LX-01, S, W and V. Its only shared code is `editor/mod.rs` `on_edits` (it now reads the text before the edit for Vim), which merged cleanly beside W's per-tab disk reads. `xtask/src/journeys/text_model.rs` had both W's and V's journey helpers and U's CRLF helpers at one spot; both were kept. The docs kept both sides, and known-limitations was regenerated.
- **Combined-tree checks:** fmt, check-budgets (51), xtask tests (105), check-hot, known-limitations `--check`, deny and helper `--check` pass. Workspace 1,348 passed, 0 failed, 146 ignored. ide-ui clippy, both, clean; ide-ui 404 passed, 2 ignored. Journeys 17/17 (`new-project` passed this time) and crash cases 11/11, each with redaction. Windows xwin clippy for ide-ui, ide-index, ide-doc and xtask: clean.
- **Next:** an independent read-only review of batch U's Vim changes, while batches X and Y run.

## 2026-12-24 — Lead: Windows demo rebuilt from main and published

- **Published:** `Iridis-demo-windows-x86_64.zip` on the `demo-latest` pre-release now comes from main at 9894c4f, replacing the December 18 spike build (5cd3cca). 25,917,394 bytes, sha256 `7ed7df679fd7a0813dc2f0db5e4fcef071477cbb7b3fe843f59c973b5da82bf9`; a download through `gh` matched. Release title: "Iridis demo (Linux b5718ef, Windows 9894c4f)"; the notes' Windows section was rewritten.
- **Checks on Linux** (`cargo xtask demo windows --reference` the CI-built spike exe): a valid x86_64 GUI PE, the same 36 DLLs as the reference, all 16 shaders byte-identical, the PerMonitorV2 manifest. Size 2.07× the reference (a warning, as before: the reference is the much smaller spike). It has not been started on Windows.
- **No build-machine paths in the exe (fef9328):** the first build held the home folder and user name in 20 places (panic locations in dependencies). `demo windows` now remaps paths as the Linux build does (ADR 1211 amended); the rebuilt exe has none.
- **README openings (9894c4f):** README-windows.md and README-macos.md opened with the December spike's feature list ("no IEx or terminal yet"); they now say what the alpha test build has.
- **Review of batch U:** five findings (Replace mode and multi-character clusters, the own/skip edit order, an IME commit narrowed past the caret, input during sliced macros, Replace-mode composition) went to batch Z, ADRs 1270–1279, from 148ed63.

## 2026-12-24 — Hardening batch X: every way of leaving a folder asks before ending running work; two findings of the review of batches V and W (ADRs 1250–1252)

- **Scope:** ADR 1230's "Not done" (Open Folder, Open Recent, the close button and Quit ended running work without asking) and two findings the lead passed on from an independent review of batches V and W. Each was verified first with a test that failed on main d283bc0.
- **Fixes:**
  - **Opening another folder asks first** while work runs (Open Folder's picker, the outline's "No mix.exs in this folder." project links, New Project's new folder): "Open Another Folder?", "Opening another folder ends 1 terminal and stops the running app.", Cancel and Open. With nothing working, or no folder open, it opens at once. New Project's Cancel leaves the project on disk, unopened, with a notice. Open Recent: Immune, Iridis has no such command (ADR 1250).
  - **Quit and the close button fold running work into the unsaved-files question**: one question, never two in a row. "Quit Iridis?" / "Close Iridis?" names the unsaved files first, then what ends ("Quitting ends 1 terminal."), with Cancel and Quit/Close, or Cancel, Don't Save and Save All. With only unsaved files it is GPUI's prompt as before (the system sheet on macOS); with nothing unsaved and nothing running nothing is asked. No setting to turn it off: it is asked only while something works (ADR 1250).
  - **One count for every way of leaving:** Refresh Project's (ADR 1230) moved to `Workspace::live_work` and `count_terminals_then`, with a `Leaving` kind for the question's subject. Terminals are still looked at off the UI thread.
  - **A terminal running a background job, an `exec`ed command or a command of a shell without job control counts as running a command** (review finding 1): on Unix, besides the foreground process group, the session's tree holding another live process or its root no longer running the started program counts (ADR 1251).
  - **A rename reported while a tab's disk read is in flight is followed** (review finding 2): the tab keeps the pending rename (`DiskRead::moved`) when the check carrying it is held back by a read in flight, dropped for a newer read or put off by a save, and the next check follows it (ADR 1252).
- **Failing on main, passing now:**
  - The close button: journey `leave-asks-first` run 1 (the harness sends `WM_DELETE_WINDOW` as a window manager does, `x11.rs`). Main: "the quit question: the app exited (exit status: 0) while waiting"; the `sleep 600` ended with Iridis.
  - Open Folder: the same journey with the close step left out, the folder picker's answer through the new `open-folder` driver command (on main it called main's `open_folder`). Main: "Open Folder asks first: not reached within 60 s"; the other folder opened at once.
  - Quit: runs 2 and 3. Main: "the quit question: not reached within 60 s" (only GPUI's unsaved-files prompt, naming no running work). Branch: Cancel keeps the app, the tab, the `sleep` and the unsaved text; Save All saves and exits with nothing left; Quit exits with nothing left; with nothing running the close button closes at once.
  - Review finding 1: `ide-proc/tests/unix.rs::pty_counts_background_exec_and_no_job_control_commands`. Main's check: "not counted as running a command: [\"background job\", \"exec\", \"no job control\"]".
  - Review finding 2: journey `rename-during-read` (the reload gate holds a reread of `account.ex` while it is renamed to `account_moved.ex`). Main: "the tab follows the rename: not reached within 60 s", the tab on `account.ex`, "deleted on disk; saving recreates it". Branch: the tab follows, and Save writes `account_moved.ex` without recreating `account.ex`.
  - Unit tests: `workspace_refresh::tests::every_way_of_leaving_names_itself`, `workspace_leave::tests` (2), `sys::unix::program_name_tests`, xtask `x11::tests` (2).
- **Changed harness expectations:** crash case `phoenix-orphans` quits while the app runs; it now gets the question ("Quitting stops the running app.") and answers Quit, and its bound (20 s) is measured from the answer. The soak's final quit answers Quit if work still runs.
- **Also, not taken:** showing the changed-on-disk banner after one lost reread retry (batch W's "Not done"). When the retry loses, the user's own save is what is on disk, so the banner would say the file changed when it holds the user's text; and each retry follows a save of the user's, so the reads are bounded by the saves. Left as is.
- **Performance:** nothing on the keystroke or frame path. Leaving asks a busy terminal's state off the UI thread: one `tcgetpgrp`, then, for a shell that looks idle, one process-table scan (2.9–3.7 ms each in `pty_counts_background_exec_and_no_job_control_commands`, load about 6). A quit with terminals open takes that one hop before closing.
- **F-03a open items after hardening X** (journeys, crash cases and the soak; earlier batches' items carried over):
  - **Not done:**
    - The fetch panel's "Undo the change" offer does not survive an IDE crash mid-fetch; `mix.exs` keeps the new dependency, unfetched, until Mix: Get Dependencies.
    - On a project whose formatter uses a plugin (Phoenix's HTML formatter) and has no `_build` yet, Format Document only explains why it did not format until Expert has built the project, which can be a while after "Expert: ready" on a large project. The `mix format` fallback never compiles the plugin.
    - Refresh Project and opening another folder still end the terminals (they ask first when one is running a command): their shells are not kept.
    - A shell whose prompt keeps a helper running (a zsh theme's `gitstatusd`) or that a wrapper `exec`s under another name counts as running a command, so leaving asks once more than needed.
    - A system shutdown or logout quits without asking about unsaved files or running work.
    - An Expert started by another editor on the same cache folder does not take Iridis's engine lock, so the two can still race; Iridis then shows "Expert: engine failed. Restart?" instead of "ready".
- **Checks** (Linux):
  - fmt; `perf check-budgets` (51); xtask tests (107, main 105); `check-hot`; `known-limitations` (regenerated, `--check`); `cargo deny check`.
  - Workspace tests without ide-ui: 1,351 passed, 0 failed, 146 ignored (main about 1,347).
  - ide-ui clippy, with and without the driver feature, and ide-ui tests: 397 passed, 2 ignored (main 394).
  - Gated `ide-proc --test elixir` (release, `HEX_OFFLINE=1`): 7 passed.
  - Journeys 19/19 (main 17, plus `leave-asks-first` and `rename-during-read`) and crash cases 11/11, redaction passing in both, on the branch binary at load 20–34 (other agents on the host).
  - `check-macos`, and Windows xwin clippy with `--all-targets` for ide-proc, ide-ui and xtask: both clean.
- **ADRs:** 1250 (leaving a folder asks first; one quit question), 1251 (what counts as a terminal running a command), 1252 (a rename during a read is followed).
- **Not done in this batch:**
  - A setting to turn the leaving question off (VS Code has one, off by default there); none until testers find the question in the way.
  - Keeping terminals across opening another folder or a refresh.
  - The quit question with work running is Iridis's dialog, not the system sheet, on macOS and Windows.
  - The close-button journey step runs on Linux under Xvfb only (it speaks X11); macOS and Windows are founder checks.
  - The banner after one lost reread retry (see "Also, not taken").
- **Upstream, worth filing (not filed):**
  - gpui-kit's driver: a "close window" command (the platform's should-close path) and a way to answer `prompt_for_paths`, so harnesses need neither X11 nor an app-side command.
  - GPUI on Linux: `window.prompt`'s fallback window has no accessibility nodes (already listed, batches Q and V).
- **Mac and Windows checks for the founder:** `README-macos.md` and `README-windows.md`, "Leaving a folder while work runs (hardening X)": the close button, Quit with unsaved text, Open Folder, and a background job.

## 2026-12-24 — Lead: batch X merged

- **Merge:** batch X branched from d283bc0, before batch U. The code merged without conflicts (`editor/mod.rs` has U's Vim hook in `on_edits` and X's pending rename in `DiskRead`); progress.md and the issue-mining README kept both sides. The issue-mining batch table gained the missing rows for W, V and X.
- **Combined-tree checks:** fmt, check-budgets (51), xtask tests (107), check-hot, known-limitations `--check`, deny and helper `--check` pass. Workspace 1,352 passed, 0 failed, 146 ignored. ide-ui clippy, both, clean; ide-ui 407 passed, 2 ignored. Journeys 19/19 (`leave-asks-first` and `rename-during-read` new) and crash cases 11/11, each with redaction. Windows xwin clippy for ide-ui, ide-proc and xtask: clean.
- **Lead's note on ADR 1251:** a terminal whose shell is a link to a differently named program (`/bin/sh` → `dash`) always counts as busy, so leaving asks once more than it needs to. That is the safe direction; recorded here, not fixed.

## 2026-12-24 — Hardening batch Y: the review of batches W and V (ADRs 1260–1264)

- **Hardening batch Y done on Linux** (ADRs 1260–1264), on branch `ticket/hardening-y` from d283bc0. No new features (ADR 0711). Each finding of the review was verified first, and each was Exposed. "Failed on main" means the test ran against main's code, with only this branch's test hooks where the test needs them (the engine times in the session options, `Event::EngineRecovered`, the journey's slow-open switch).
- **Fixed (the test failed on main):**
  - **Y-1, one window's engine start could hold up Expert in every other window for 10 minutes** (ADR 1260). The lock now goes when its start shows no progress for 120 s: no `$/progress` from that Expert and, on Linux, its processes under 5 % of a core between 10 s samples (a cold build is silent but busy). The watchdog's "looks stuck" lets it go too; `HOLD_MAX` stays the outer bound. Read from Expert 0.2.6's release: on `{:nodedown, _}` it deletes the project's build folder and starts the engine node again in the same process, through a new "Starting engine node"; that start now takes the lock again if it is free. `tests::a_hung_engine_start_lets_the_lock_go` (main: "timed out waiting for ready"), `tests::an_engine_restart_in_the_same_expert_takes_the_lock_again` (main: "timed out waiting for the second session waits"), and the guard `tests::a_working_engine_start_keeps_the_lock` (busy CPU, or progress reports: still held past the quiet time).
  - **Y-2, "engine failed" never cleared while the same Expert ran** (ADR 1261). After a failure, a "Starting engine node" with no failure line between its begin and end, and none in the 5 s after (Expert logs "Failed to start project node" just after the end), sends `Event::EngineRecovered`; the status goes back to Expert's work or "ready" and requests go again. `tests::a_failed_engine_that_starts_again_is_reported_running` (main: "timed out waiting for the engine runs again"; a start whose failure line follows its end stays failed and is not reported twice).
  - **Y-3, one panicking settings change lost every change written with it** (ADR 1262). Each queued change runs in its own `catch_unwind` on a copy; one that panics is dropped whole. `settings::tests::a_panicking_change_loses_only_itself` (main: no `settings.txt` written, `NotFound` at the read).
  - **Y-4, the keyboard left on a view that is never drawn** (ADR 1264), the lead's `new-project` failure on the V merge ("aux=\"fetch\" focus=\"unrendered\" active=…/mix.exs"). Cause: Add from Packages opens `mix.exs` and then shows the fetch panel; when the read lands after the frame that shows the panel (a loaded host), the hidden `mix.exs` editor takes the keyboard and nothing checks again. gpui then sends keys from the window's root, outside the workspace's key context, so Ctrl+P, the query and Enter all went nowhere: the picker never opened (not a separate bug). Every workspace render now re-checks a focused handle the last frame did not draw once the next frame is drawn, and gives the keyboard to the editor area if it is still not drawn; ADR 1231's guarantee holds. A driver-only switch `IRIDIS_JOURNEY_SLOW_OPEN_MS` (the journey sets 300) reads every opened file late. Main with it: 2 of 2 failed with the lead's exact state and screenshot (load 7–8). Branch: `new-project` passed 8 of 8 with it (load 13–44), and 3 of 3 before the switch existed (load 5–7). `focus_lost_tests::a_focused_handle_still_not_drawn_a_frame_later_is_lost`. A first attempt that re-checked from an update (not a render) broke ADR 1231 (the second Go to File failed 2 of 2, load 16): gpui runs such a callback before the next frame is drawn.
  - **Y-5, `hidepid` missed on a mount table that is not UTF-8, and a relative `XDG_CACHE_HOME`** (ADR 1263). `/proc` text is read as bytes, cut at the last whole line, converted lossily. The engine lock's folder now follows Erlang's `basedir` as it is (checked: `XDG_CACHE_HOME=rel erl … basedir(user_cache, "expert")` gives `rel/expert`; Expert and its builder run in the project root), and Windows falls back to `%APPDATA%`, then `%HOME%\Local`, as Erlang does. `unseen::tests::mounts_that_are_not_utf8_are_still_read` and `a_read_cut_inside_a_character_keeps_the_lines_before` (main: `Host.text` returned `None`); `engine::tests::the_cache_folder_is_erlangs_user_cache` (main asserted `~/.cache/expert` for a relative one).
- **Perf:** nothing on the keystroke path. While the engine lock is held, one CPU sample of Expert's tree every 10 s (the `/proc` reads the watchdog already does). Each workspace render does one rendered-frame lookup for the focused handle, and a focus change costs one next-frame callback. `new-project` took 31–37 s with 300 ms slower opens (load 13–29), against 27–31 s without them (load 5–10). In the gated race test the first Expert's cold build held the lock 48.7–54.4 s and was never released early (CPU busy); the second waited 36.3–53.8 s and held it 4.7–5.8 s (load 25–39).
- **Checks** (Linux):
  - fmt; `perf check-budgets` (51); xtask tests (105); `check-hot`; `known-limitations` (regenerated, `--check`); `cargo deny check`: all pass.
  - Workspace tests without ide-ui: 1,353 passed, 0 failed, 146 ignored (main about 1,347).
  - ide-ui clippy, with and without `driver`: clean. ide-ui tests: 396 passed, 2 ignored (main about 394).
  - Journeys 17/17 and crash cases 11/11, redaction passing in both (load 19–51). `new-project --only` five more times: 5 of 5 (load 13–29).
  - Gated ide-lsp suites (release, `HEX_OFFLINE=1`, Expert 0.2.6 from the local cache): `--test expert` with `IRIDIS_EXPERT_TESTS=1` 8 passed, `two_experts_build_one_engine_cache_in_turn` included (4 rounds, and once more alone: 4 of 4); `--test format --ignored` 1 passed. ide-fs has no gated suites.
  - Windows xwin clippy `--all-targets` for ide-lsp, ide-fs, ide-ui and xtask: clean. `check-macos`: type-checks and clippy-clean.
- **Not done (batch Y):**
  - Without CPU times (macOS, Windows), an engine start that is silent for over 2 minutes (a very slow cold build) lets the lock go: that start can race as before ADR 1232.
  - An Iridis whose whole process is frozen (SIGSTOP, a debugger) keeps its engine lock; other windows wait up to `WAIT_MAX` (10 min). A heartbeat in the lock file (ADR 1260 option D) was not taken.
  - A failure line later than 5 s after an engine start's end shows as a new failure, reported again.
  - Files opened behind a view in the editor area still take the keyboard for one frame before it goes back (ADR 1264 option C, not focusing them at all, is in batch X's area of `editor/mod.rs`).
  - `/proc/mounts` is still read up to 64 KiB; a `/proc` remount past that is not seen.
  - Founder checks, in `docs/demo/README-macos.md` and `README-windows.md` under "Review of batches W and V (hardening Y)": the keyboard after adding a dependency; Expert's engine coming back by itself; on Windows, where the engine lock lives.
- **Upstream, worth filing (not filed):**
  - Expert 0.2.6: the in-process engine node restart (`XPExpert.Project.Node`, `{:nodedown, _}`) rebuilds and reboots from the shared cache with nothing guarding it; and its "Starting engine node" progress ends "Engine node started" even when the start failed ("Failed to start project node" follows the end).
  - GPUI: keys for a focused handle the last frame did not draw are dispatched from the window's root alone, so they are dropped without a trace; a debug-build warning, or dispatch from the last drawn focus, would show it.

## 2026-12-24 — Lead: batch Y merged

- **Merge:** batch Y branched from d283bc0, before batches U and X. The code merged without conflicts (`editor/mod.rs` gains only Y's driver-only slow-open hook; `workspace.rs` has X's leaving question beside Y's undrawn-focus check); the ADR index, both demo READMEs and progress.md kept both sides. The issue-mining batch table gained a row for Y.
- **Combined-tree checks:** fmt, check-budgets (51), xtask tests, check-hot, known-limitations `--check`, deny and helper `--check` pass. Workspace 1,358 passed, 0 failed, 146 ignored. ide-ui clippy, both, clean; ide-ui 409 passed, 2 ignored. Journeys 19/19 (with `new-project` under Y's slow-open switch, and X's `leave-asks-first` under Y's focus rule) and crash cases 11/11, each with redaction. Windows xwin clippy for ide-ui, ide-lsp, ide-fs and xtask: clean.

## 2026-12-24 — WX-01: the Windows zip in one command, on Windows or Linux (ADRs 1233–1234)

- **Why:** building the Windows zip on Linux needed a hand-made image, cargo-xwin on the host, the rustup target and a download of the published zip for its shaders. The founder then decided that, with the repo public, whoever builds it will most likely be on Windows.
- **On Windows (ADR 1234, `xtask/src/demo/msvc.rs`):** `cargo xtask demo windows` checks rustup's `x86_64-pc-windows-msvc` target (adds it when missing), MSVC (`cl.exe`/`link.exe` on `PATH`, or vswhere and an x64 `link.exe`) and fxc (`GPUI_FXC_PATH`, `KitsRoot10` from `reg query`, or `Windows Kits\10`). It names everything missing with the Build Tools `winget` line, then runs `cargo build --release --locked --target x86_64-pc-windows-msvc -p ide-ui` with the ADR 1211 remaps, `IRIDIS_COMMIT` and `GPUI_FXC_PATH`. The same checks and zip follow. The shaders fxc compiled must map onto the table; a difference from the committed ones is a warning. `--image`/`--host`/`--shaders-from` are refused there.
- **On Linux (ADR 1233):** the 16 `.cso` files and `SHA256SUMS` are committed in `xtask/assets/d3d11-shaders/gpui_renderer_d3d11-0.3.0/` (README with source and licence; `-text`). `load_shader_dir` checks the sums, then the table. The image is built from `xtask/docker/windows-cross.Dockerfile` (the spike's recipe plus cargo-xwin 0.25.0's release binary, SHA-256 checked), tagged `iridis-windows-cross:<hash>`. `/usr/local/bin` comes first on the container's `PATH`, so the image's cargo-xwin wins. A missing target is added; `--host` without cargo-xwin says so; `IRIDIS_COMMIT` is passed (a worktree's `.git` is outside the mounts). A gpui pin change stops both builds with the three steps. `linux::ensure_image_from` is shared with `demo linux`; `linux::remaps`, `home` and `env_dir` keep their signatures (`home` reads `USERPROFILE` on Windows).
- **Privacy scan:** `USERPROFILE`/`USERNAME` on Windows; home and user name searched as UTF-8 and UTF-16LE; a Windows home also with `/` and without case; common Windows account names are not searched as words.
- **Failing on main:** `load_shader_dir(&default_shaders_dir())` in a fresh checkout ("quad_vs.cso: No such file or directory … run `cargo xtask demo shaders --from`"). `private_traces` on a Windows profile found 2 of 4 traces (missed `c:/users/first last` and the UTF-16 path). The other new tests call functions main doesn't have.
- **Verified on Linux:** a clean cross-build (new target dir, image built by this code, not `iridis-xwin:spike`) from 6012c4c took 6 min 52 s with the image build (compile 5 min 17 s; load average 20–25). `demo check --reference` the published exe: PE x86-64 GUI, the same 36 DLLs, size 76,301,312 bytes both (1.00x), shaders byte-identical, same manifest, no privacy warning. `grep -a -c` finds the user name 0 times; `/home/` 2 times, both in the app's own redaction regex, as in the published exe. Rebuilding with no cargo-xwin and no `~/.cargo/bin` on the host `PATH` gives the same exe (sha256 a7cf5ce5…). A fake host cargo-xwin after `/usr/local/bin` is not used. The missing-target path was tested with a fake `rustup` script; the real target was not removed.
- **Checks:** fmt, xtask clippy `-D warnings` (host, and `cargo xwin clippy --target x86_64-pc-windows-msvc --all-targets` in the new image), xtask tests 121 (105 + 16), check-budgets (51), check-hot, known-limitations `--check`, deny. No app code changed.
- **Not done:**
  - The native Windows build has not run on Windows; it is the founder's check ("Build the zip on your PC (WX-01)" in `docs/demo/README-windows.md`).
  - MSVC's `cl.exe` can't remap C `__FILE__` paths, so a native build may still hold the user folder in C code (tree-sitter `assert`s). The scan warns; the cross-build has none.
  - With no MSVC linker at all, `cargo xtask` itself can't link, and rustc's own `link.exe not found` message is what the user sees (documented).
  - Windows on ARM builds the x64 exe only if the x64 MSVC tools are installed. Not tried.

## 2026-12-24 — Lead: WX-01 merged; privacy cleanup for the public repo

- **WX-01 merged:** `cargo xtask demo windows` builds natively on Windows (ADR 1234) and needs no setup for the Linux cross-build (ADR 1233). The merge kept the lead's macOS remap (d9e9ae5) beside WX-01's `home()`/privacy-scan changes. Checks on the merge: fmt, xtask clippy and tests (123), check-budgets (51), check-hot, known-limitations `--check`, deny, Windows xwin clippy for xtask: clean. The native Windows build has not run on Windows yet (founder check in README-windows.md).
- **Privacy cleanup (the repo is public since 2026-12-24; d9e9ae5):** the htop terminal capture was re-recorded in a clean container (the old one showed this machine's process list and user name); a test's sample user name is neutral; `demo macos` remaps build-machine paths like the Linux and Windows builds; the macOS README's clone steps no longer need a login. The `demo-local` pre-release (a December 18 Windows zip whose exe held the build machine's home path 851 times) was deleted with its tag. The founder chose not to treat the commit author email as private, and history is not rewritten (the old capture and test stay in two December 18 commits). Screenshots under `docs/demo/img/` that show the home folder are being redacted next.

## 2026-12-24 — Hardening batch Z: Replace mode and clusters, the adapter's event order, ambiguous changes, clicks during a long macro, and Replace mode's composition (ADRs 1270–1274)

- **Hardening batch Z done on Linux** (ADRs 1270–1274), on branch `ticket/hardening-z`, from main 148ed63. No new features (ADR 0711). It takes the five findings of the independent review of batch U, and one more its tests found. "Failed on main" means the new test was run against main's engine and editor code. The Vim tests cite the `:help` tags they follow. No Vim, Neovim, IdeaVim, Zed or VSCodeVim code was used. Per-class verdicts: `docs/testing/issue-mining/README.md` ("Batch Z verdicts").
- **Fixed (the test failed on main):**
  1. **Replace mode replaced one character per character of a cluster** (a committed ZWJ family, a flag, a skin tone, an accent typed after its letter), so text after it was lost, and Backspace could not give it back. A commit replaces one character per cluster it adds; a mark joining the cluster before it replaces nothing (ADR 1270). `vim::tests::hz::replace_mode_takes_a_cluster_of_several_characters_as_one` (main: 48 failed, `ef` for `abcdef` with the family then Backspace); `replace_mode_then_as_many_backspaces_gives_the_text_back` (main: every multi-character input failed).
  2. **Own and passed-over edit events were matched by two counters**, the passed-over ones first, so after `.` of `cw` in a file with a collapse the marks followed the collapse's undo; a mark inside 漢 made `` d`a `` panic. The adapter keeps one queue of what it expects, in the order it made the edits; a key or a run clears what never came (ADR 1271). `marks_after_dot_of_cw_in_a_file_with_a_collapse` (main: 4 panicked, "byte index is not on a char boundary").
  3. **An input method's commit next to matching text** was narrowed to the right of the caret (`ab` committed before `ab`), so `.` and counts dropped it. A whole-text edit is placed where the caret was (ADR 1272). `dot_and_counts_after_a_commit_next_to_matching_text` (main: 36 of 44 failed, `xa¦bay` for `3i` of `ab`).
  4. **Found by the tests above:** `a` typed before `a` was recorded as "replace one character with `aa`", so `.` overwrote the next character. Typing is recorded at the caret (ADR 1272). Same test, "typed" cases (main: `.` on `xy` gave `aay`, not `axy`).
  5. **A click during a sliced run** moved where the rest of the run edited (the clicked line got `!`), and a commit in insert mode went ahead of the macro. A click stops a run that replays a macro or mapping ("Macro interrupted") and still lands; typed and committed text waits for the run as keys; scrolling is untouched; an IDE edit between slices is followed by the caret (ADR 1273). Journey `vim-mode`, new click step (main: "the macro went on at the clicked line 16").
  6. **Replace mode hid an input method's composition** (plausible, platform-only): on macOS Enter during a composition that is not shown reaches Vim. Replace mode now shows the marked text and feeds it to Vim as keys on commit (ADR 1274). Confirmed by reading `gpui-fast-macos`' key handling; Windows (IMM32 keys arrive as `VK_PROCESSKEY`) and Linux (its own composition state) route by the composition. Founder checks: "Vim Replace mode with an input method (hardening Z)" in `docs/demo/README-macos.md` and `README-windows.md`.
- **Fuzz extension:** the random-keys test also commits clusters (ZWJ family, skin tone, flag, accent, CJK, `a`, `é`), in Replace mode too, with Backspace after.
- **Perf (ADR 1273):** the `vim-mode` journey, debug driver builds of main 148ed63 and this branch, llvmpipe under Xvfb in `iridis-linux-run:spike`, alternating, three pairs at 1-minute load 7.3–12.8 (other agents building). The driver polls at about 96 ms.

  | | main 148ed63 | branch |
  |---|---|---|
  | `500@a` of `jk` (1,000 steps): a key typed during it answered | 95.8–96.1 ms | 96.2 ms |
  | `500@a`: the `x` typed after it landed | 289–492 ms | 289–489 ms |
  | `50000@a` of `jk` (100,000 steps): a key typed during it answered | 88–93 ms | 74–93 ms |
  | `50000@a`: time to finish | 0.85–1.29 s | 0.85–1.06 s |
  | `20000@b` of `A!`, then Esc: Esc answered | 168–218 ms | 174–199 ms |
  | `20000@b` of `A!`, then a click on line 16 | the clicked line got `!` (3 of 3) | unchanged (3 of 3) |

  ADR 1228's latency is kept. The new code per edit event is a queue pop; per key, one queue clear; per click, one flag check.
- **Checks:**
  - fmt; `perf check-budgets` (51, valid); xtask tests (105); `check-hot`; `cargo deny check`; known-limitations regenerated (Replace mode's composition out; the command line's composition and IDE edits between slices in), then `--check`.
  - Workspace tests without ide-ui: 1,348 passed, 0 failed, 146 ignored (as main). No gated Elixir suite covers ide-ui or xtask.
  - ide-ui in Docker: clippy with and without `--features driver`; tests 410 passed, 2 ignored (main 404); journeys 17/17 and redaction, crash cases 11/11 and redaction (load 7.5–15.5).
  - `check-macos`; Windows clippy (`cargo xwin clippy --all-targets`) for ide-ui and xtask.
- **ADRs:** 1270 (Replace mode clusters), 1271 (event queue), 1272 (ambiguous changes at the caret), 1273 (what lands during a sliced run), 1274 (Replace mode's composition). No protected files changed.
- **Outside Vim:** `editor/mod.rs` (one line: the Vim hook gets `cx` to read the caret), `editor/split.rs` (the editor's mouse-down calls the Vim hook, ADR 1273), `editor/vim_input.rs` (the Replace route), and the `vim-mode` journey. None of batch X's or Y's files.
- **V-01 open items after hardening Z** (Vim mode; batch U's list, less Replace mode's composition, plus the command line's composition and IDE edits between slices):
  - **Not done:**
    - The `:s` preview shows matches and a count, not the replaced text. The `c` flag is ignored.
    - No search offsets (`/foo/e`), `\zs`/`\ze`/`\%V`, or back-references in patterns.
    - No `:normal`, `:g` or `:sort`. No `za`/`zc`/`zo` (only `zR`/`zM`).
    - No cursor movement inside the command line.
    - `<C-o>` in insert mode splits that insert into two undo steps.
    - `d%` backward from an `end` leaves part of the token.
    - The block cursor does not show on an empty line, and covers only the first character of a ligature such as `|>` (VIM-10).
    - No relative line numbers (VIM-10): gpui-kit draws absolute numbers only.
    - Vim mode covers the editor only: `j`/`k` in the file tree are not Vim keys.
    - On macOS, Option types the layout's character, so `<M-j>`/`<A-j>` mappings don't fire there. There is no setting for Option as Meta (ticket: "Vim: an Option-as-Meta setting on macOS, default off").
    - With a Windows or Linux input method on, normal-mode keys can still open its composition window; what it commits is taken as keys (VIM-09; GPUI has no way to turn the input method off per mode).
    - On the command line an input method's composition is not drawn, and on macOS Enter during it runs the command.
    - A `ctrl-alt-<key>` binding in keymap.txt is matched before Vim or the terminal sees an AltGr character on Windows.
    - A macro replay puts in the recorded insert text as it was; in another indentation it is not re-indented.
    - `:s` with `\<`/`\>` uses `regex`'s word edges, so `?` and `!` names don't match at a word end there (searches and `*` do).
    - A macro or mapping that needs more than 200,000 steps for one batch of keys is stopped with a message, even one that would end later.
    - An IDE edit that lands exactly at the cursor while typing (not before or after it) counts as typed, so `.` repeats it.
    - An IDE edit between slices of a long run is not held; the run goes on against the edited text.
- **Not done (batch Z):**
  - The Mac and Windows checks are the founder's ("Vim Replace mode with an input method (hardening Z)" in `docs/demo/README-macos.md` and `README-windows.md`).
  - A macro of edits still costs about 4–5 ms per `A!` in the debug driver build; not looked into.
  - An edit event the adapter did not make, arriving between two of its own within one update, would still be taken as one of them; GPUI gives an event no origin. No case was found.
  - Upstream issues worth filing (not filed; GitHub is read-only here): gpui-base reports an input method's commit as one edit over the whole text; gpui-base's Undo with nothing to undo propagates without saying so.

## 2026-12-24 — Lead: batch Z merged

- **Merge:** batch Z branched from 148ed63, before batches X, Y and WX-01. Its shared code (`editor/mod.rs`: the Vim hook gets `cx`; `xtask/src/journeys/alpha.rs`: the vim-mode click step) merged without conflicts; the ADR index, both demo READMEs and progress.md kept both sides, and the issue-mining batch table gained a row for Z.
- **Combined-tree checks:** fmt, check-budgets (51), xtask tests (123), check-hot, known-limitations `--check`, deny and helper `--check` pass. Workspace 1,374 passed, 0 failed, 146 ignored. ide-ui clippy, both, clean; ide-ui 415 passed, 2 ignored. Journeys 19/19 and crash cases 11/11, each with redaction. Windows xwin clippy for ide-ui and xtask: clean.
- **Next:** an independent read-only review of X and Y is running; Z and WX-01 get theirs after.

## 2026-12-24 — Lead: privacy cleanup finished; `check-private` (ADR 1235)

- **Screenshots (f6278f0):** an OCR pass over all 350 committed screenshots, at 2× scale, found the build machine's home folder in six (the toolchain panel, the About dialog, two terminal views, one printing the shell's PATH). The paths are painted over; nothing else in the images changed.
- **Release notes:** demo-latest's "Reporting issues" now points at the public issue tracker, not "the private repository".
- **Guard (ADR 1235):** `cargo xtask check-private` fails if any tracked file holds this machine's home folder or user name (2,564 files clean; it finds all three traces in the old htop capture). It joins the checks every batch runs, and the batch brief now says to record terminal captures in a clean container and to look at every screenshot before committing it.

## 2026-12-24 — Hardening batch AA: the review of batches X and Y (ADRs 1280–1284)

- **Hardening batch AA done on Linux** (ADRs 1280–1284), on branch `ticket/hardening-aa` from main 7104cd3. No new features (ADR 0711). Each of the six findings of the independent review of batches X and Y was verified first. "Failed on main" means the test ran against main's code with only this branch's test additions (the journeys' new steps, the tests' shortened engine times). Verdicts: `docs/testing/issue-mining/README.md` ("Batch AA verdicts").
- **Fixed (the test failed on main):**
  - **AA-2, a rename followed after a held read could land on a name that no longer existed** (ADR 1282). A read of `a.ex` in flight, `a → b`, then `b → c` in a batch that did not touch `a.ex`: the tab moved to `b.ex`, not marked deleted, and a save made a stray `b.ex` with the user's text. A batch that renames a tab's pending name now moves it on and checks that tab; the tab follows only onto a file that is there (looked at on the check's thread), otherwise it is marked deleted; a dropped or put-off check never overwrites a newer pending name; `move_tab` clears it; a read that lands with the old name gone and a newer rename pending says nothing and asks for the follow-up check. Journey `rename-during-read`, second part (main: "the tab follows both renames: not reached within 60 s", the tab on `account_b.ex`, "deleted on disk false").
  - **AA-3, a retaken engine lock was kept when the restarted engine failed too** (ADR 1281). Every failure line now lets a held lock go; only the report stays once per process. `ide-lsp` `tests::a_second_failed_engine_start_lets_the_retaken_lock_go` (main: "timed out waiting for ready").
  - **AA-4, the lock's CPU signal called a busy multi-process build idle** (ADR 1281). The `/proc` sum adds reaped children's `cutime`/`cstime`, and a falling total counts as busy. `engine::tests::a_falling_cpu_total_is_busy` (main: failed at "a worker ended between samples"); `watchdog::tests::stat_ticks_count_reaped_children` (main's sum: `Some(300)` for `Some(1800)`).
  - **AA-5, a second Quit, × or Open Folder while a leave question was open stacked another** (ADR 1283), and wrote the session and settled saves on the UI thread again. One way of leaving at a time (`LeaveGuard`): repeats are dropped and logged, the open question stays; Esc, Enter or a click outside count as Cancel; a question closed unseen or a count lost for 10 s frees it. Journey `leave-asks-first` part 3 (main: "2 more question(s) while the quit question was open"); `workspace_leave::tests::one_way_of_leaving_at_a_time`.
  - **AA-6 (part), a Nix-wrapped shell read as busy at its prompt** (ADR 1284): a root named `.<shell>-wrapped` runs its shell. `ide-proc/tests/unix.rs::pty_a_wrapped_shell_at_its_prompt_is_idle` (main: "the wrapped shell at its prompt counted as running a command"). `/bin/sh` → `dash` is not a false "busy" on Linux (`comm` is `sh`; checked on this host).
- **Fixed, macOS only (not runnable here):**
  - **AA-1, Quit from the Dock, logout, restart and a quit Apple event skipped the question** (ADR 1280). gpui-fast-macos 0.1.23's app delegate has no `applicationShouldTerminate:`. Iridis adds it to GPUI's `GPUIApplicationDelegate` class through the Objective-C runtime before the app runs (objc2 0.6.5, already in the tree; no GPUI fork). For a quit Apple event it answers `NSTerminateLater`, runs the same Quit as ⌘Q, and replies when the question is answered (YES on Quit, Don't Save or a Save All that saved, or at once with nothing to ask; NO on Cancel, Esc, a failed Save All, or another question already open). Iridis's own `cx.quit()` has no Apple event and goes ahead as before (perf and journey runs included). A logout keeps loginwindow's own timeout. `cargo xtask check-macos` type-checks and clippies it; founder steps in `docs/demo/README-macos.md`.
- **Not done (batch AA):**
  - Windows: a sign-out, restart or shutdown ends running work without asking (gpui-fast-windows answers `WM_QUERYENDSESSION` TRUE itself; asking needs `ShutdownBlockReasonCreate` and a window procedure GPUI does not expose).
  - Linux: a session logout or `SIGTERM` ends running work without asking (GPUI speaks no session-manager protocol; Iridis has no `SIGTERM` handler).
  - A shell whose prompt keeps helpers running (powerlevel10k's `gitstatusd` under zsh subshells, zsh-async workers) still counts as running a command, so leaving asks once more than needed: telling them from a real background job would guess.
  - On macOS a `$SHELL` of `/bin/sh` (which `exec`s bash) counts as running a command at its prompt.
  - A file renamed twice within one watcher batch (`a → b → c` inside the debounce) still reads as removed, as before.
  - The Mac checks (the Dock, logout, restart, one question at a time) and the Windows checks are the founder's: "Review of batches X and Y (hardening AA)" in `docs/demo/README-macos.md` and `README-windows.md`.
- **Perf:** nothing on the keystroke path. A disk check whose file is gone does one more `stat` (the rename's new name) on its own thread; a CPU sample parses two more fields per process; a leave is one state check. Journeys at load 9–14 (other agents building): `leave-asks-first` 23 s (main 23 s to its failing step) and `rename-during-read` 11 s (main 11 s to its first part's end), in the debug driver build under Xvfb.
- **Checks** (Linux):
  - fmt; `perf check-budgets` (51, valid); xtask tests (123); `check-hot`; `check-private` (2,571 files clean); `known-limitations` (regenerated, unchanged) and `--check`; `cargo deny check`: all pass.
  - Workspace tests without ide-ui: 1,379 passed, 0 failed, 146 ignored (main 1,374).
  - Gated suites (release, `HEX_OFFLINE=1`): `ide-lsp --test expert` with `IRIDIS_EXPERT_TESTS=1` 8 passed (Expert 0.2.6 from the local cache, `two_experts_build_one_engine_cache_in_turn` included); `ide-lsp --test format --ignored` 1 passed; `ide-proc --test elixir --ignored` 7 passed.
  - ide-ui in Docker: clippy with and without `--features driver`: clean; tests 416 passed, 2 ignored (main 415). Journeys 19/19 and crash cases 11/11, each with redaction (load 9–14).
  - Windows xwin clippy `--all-targets` for ide-lsp, ide-proc, ide-ui and xtask: clean. `check-macos` (both passes): clean.
- **Upstream, worth filing (not filed; GitHub is read-only here):** GPUI's macOS app delegate has no `applicationShouldTerminate:` hook and its Windows platform answers `WM_QUERYENDSESSION` TRUE with no hook, so an app cannot ask before a Dock quit, logout or shutdown.

## 2026-12-24 — Lead: batch AA merged

- **Merge:** batch AA branched from 7104cd3, the main it merged into; the merged tree equals the branch, so its checks stand (workspace 1,379, ide-ui 416, journeys 19/19, crash cases 11/11, Windows clippy and check-macos clean). `check-private` on the merge: 2,571 files clean. `objc2` 0.6.5 is a new direct dependency of ide-ui on macOS only (already in the tree through gpui-kit; MIT).
- **Needs the founder's Mac:** ADR 1280's Dock/logout quit hook has only been type-checked; README-macos.md's "Review of batches X and Y (hardening AA)" steps are the first real test.

## 2026-12-24 — WX-02: privacy scan precision and a reproducible Windows cross-build (ADRs 1236–1238)

- **Why:** a read-only review of WX-01 and `check-private` (ADR 1235) found three faults. The scan blocked Windows users whose names are ordinary words and missed some forms of the home folder. The cross-build's downloads were not pinned, and ARM64 hosts failed obscurely. The native Windows checks gave wrong messages in four cases.
- **1. Privacy scan (ADR 1236, `linux.rs`, `check_private.rs`):** case is folded only for a Windows home folder.
  - A Windows user name counts only after `\` (`DESKTOP-1\name`, `D:\name\…`) or before `@` and a machine name (Git Bash's prompt, not an e-mail address). A Unix login stays an exact-case whole word: the old htop capture holds it only between spaces.
  - New home forms: `file://` URIs (`c%3A/Users/First%20Last`), Git Bash (`/c/Users/…`) and the 8.3 name (`GetShortPathNameW`, Windows only). An `Identity` carries them to every caller.
  - All needles are found in one pass, using a table of their first bytes.
  - `check-private --file <path>` scans given files. A failure says how to check the home folder alone when the user name is an ordinary word.
  - **Failing on main:** `Mark` in `E20: Mark not set` and `alex` in `Alex Crichton`, 1 hit each. The `file:///c%3A/…` URI, 0 hits. On this repository with `HOME='C:\Users\<name>' USER=<name>`, main reported 417 traces for Mark, 171 for Will, 357 for Rust and 75 for Grace. Now there are none, also for Test, John, Emma and 9 more names. Bob and jdoe still hit: test data holds `C:\Users\Bob` and `C:\Users\jdoe`.
  - **Still caught:** `check-private --file` on the old htop capture (`git show 9061386:…/htop.bin`) reports its 5 places. The repository is clean (2,566 files).
- **2. Pins (ADR 1237, `windows-cross.Dockerfile`, `mod.rs`):**
  - `FROM ubuntu:24.04@sha256:534baea6…`: the local index digest, the same root layer as the spike and WX-01 images.
  - The nine LLVM 18 packages at `1:18.1.3-1ubuntu1`, the versions in both earlier images.
  - `XWIN_VERSION=17`, `XWIN_CRT_VERSION=14.44.17.14` and `XWIN_SDK_VERSION=10.0.26100`, from the `xwin/DONE` of the cache the published zip was built with.
  - A cache whose `DONE` names other versions is refused, since cargo-xwin would reuse it silently.
  - A non-Linux host, or a non-x86_64 one with the default image, is refused before anything starts. The Dockerfile checks `uname -m` too.
  - New image tag: `iridis-windows-cross:697064e6e37b`.
  - **Failing on main:** `the_cross_build_image_pins_its_base_and_compiler` ("base not pinned by digest").
- **3. Native checks (ADR 1238, `msvc.rs`):**
  - `vswhere` gets `-prerelease`. A second query tells "no installation" from "installed without C++".
  - `rustc -vV`'s host is checked before `rustup target add`: GNU and 32-bit hosts are refused with `rustup set default-host x86_64-pc-windows-msvc`.
  - An ARM64 host also needs an ARM64-targeting `link.exe` (the message names the component and the x64-toolchain alternative).
  - The Build Tools text follows only problems that Build Tools fixes.
  - The checks are pure functions tested with fake inputs. **Failing on main:** each change was put back to main's behaviour in turn, and its test failed: no `-prerelease`, main's one message, GNU accepted, no ARM64 check, help always appended.
- **Verified on Linux:** a full `cargo xtask demo windows` (177d9fc, new target dir, the new image built by this code, and an empty `XWIN_CACHE_DIR` so cargo-xwin downloaded the pinned CRT/SDK: 1.2 GB, 51 s). It took 6 min 10 s in all (compile 4 min 17 s; load 3.9 at the start, 26 at the end).
  - The fresh download's `DONE` list and every file of `crt/lib/x86_64`, `sdk/lib/{um,ucrt}/x86_64`, `crt/include` and `sdk/include` match the Dec 18 cache byte for byte.
  - `demo check --reference` the published exe (9894c4f): the same 36 DLLs, shaders byte-identical, same manifest, no privacy warning, and the user name 0 times. The size is 76,398,080 vs 76,301,312 bytes (1.00x); 9 commits to `crates/` since 9894c4f account for it.
- **Perf:** `check-private` (debug xtask, as `cargo xtask` builds it), paired and alternating. With a Windows identity: main 4.1–4.7 s, now 1.7–1.8 s (load 5.6–6.6). With this machine's identity: main 1.5–1.8 s, now 0.48–0.50 s (load 6.3–6.9). No app change.
- **Checks:** fmt; xtask clippy `-D warnings`, on the host and with `cargo xwin clippy --target x86_64-pc-windows-msvc --all-targets`; xtask tests 134 (123 + 11); workspace without ide-ui 1,385 passed (main 1,374 + 11), 0 failed, 146 ignored; `check-private`; check-budgets (51); check-hot; known-limitations (no change) and `--check`; deny; check-macos. No app code changed, so ide-ui tests, journeys and crash cases were not run.
- **Not done:**
  - A Unix login that is an ordinary word (`mark`: 297 traces here) still gives false hits. The bare word is the only trace in a capture like htop's. The message says how to check the home folder alone.
  - A Windows user name written bare (`by Mark`) is no longer found. Its profile path still is.
  - ARM64 Linux cross-builds need `--host` or their own image (no aarch64 cargo-xwin is pinned).
  - The Preview, GNU-host and ARM64 checks have not run on Windows ("Checks added by WX-02" in README-windows.md).

## 2026-12-24 — Lead: WX-02 merged

- **Merge:** WX-02 branched from 7104cd3, before batch AA; it changes only `xtask/` and docs, and merged cleanly beside AA (progress.md kept both sides). Checks on the merge: fmt, xtask clippy and tests (134), `check-private` (2,574 files clean), check-budgets (51), known-limitations `--check`, deny, Windows xwin clippy for xtask: clean. The pinned cross-build was verified by WX-02 with an empty xwin cache (the downloaded CRT/SDK byte-identical to the one the published zip used).

## 2026-12-24 — Hardening batch AB: a sliced run stops at a click, not at its own IDE actions; the engine's undo in the event queue; expected events that never come; Replace mode after a lone regional indicator (ADRs 1290–1293)

- **Hardening batch AB done on Linux** (ADRs 1290–1293), on branch `ticket/hardening-ab`, from main 7104cd3. No new features (ADR 0711). It takes the four findings of the independent review of batch Z. "Failed on main" means the new test was run against main's code: the journey against a driver build of 7104cd3, the Replace mode tests against main's `vim/engine.rs` and `vim/insert.rs`, and the event-queue tests against the simulator as main had it (no `History`, a collapse counting every undo). The Vim tests cite the `:help` tags they follow. No Vim, Neovim, IdeaVim, Zed or VSCodeVim code was used. Per-class verdicts: `docs/testing/issue-mining/README.md` ("Batch AB verdicts").
- **Fixed (the test failed on main):**
  1. **A sliced macro stopped at its own IDE action.** Batch Z stopped a run at a slice's pause when the caret was not where the run left it, taken for a click; the run's own IDE actions (a keymap.txt `nmap` to an editor action, `]d`) are deferred to the end of the update, so they moved the caret then and the run stopped ("Macro interrupted"), and so did an IDE edit between slices. The caret check is gone; a capture listener for the whole window stops a sliced run at any mouse-down (a panel's jump comes of a click), and the editor's own listener stays (ADR 1290; amends ADR 1273). Journey `vim-mode`, new steps `macro_action` (`300@c` of `Q6GA!<Esc>` with `nmap Q input::MoveDown`; main: 12 of 300 runs in 9 of 10 runs, 25 in the other) and `macro_click_outside` (`20000@b` then a click in the file tree; main: 1,215 of 20,000 runs and still going).
  2. **The engine's own `u` and `<C-r>` were not in the queue of expected edit events,** so every event after them in one run was matched one place off: marks moved twice, a change and a macro's undo group counted the wrong edits. Each undo or redo that changed the text is expected as an edit the engine did not make (`Expected::History`, ADR 1291). `vim::tests::hab::undo_and_redo_in_one_run_leave_what_the_keys_typed_one_at_a_time_leave` (main: 30 of 44, a mapping of `uAab<Esc>` left mark `a` one right); `a_macro_with_undo_in_it_keeps_marks_and_one_undo_step` (main: 4 of 28).
  3. **Expected events that never came stayed until the next key,** and a collapse that could not reach its start (more than 1,000 steps) expected an event for every undo it asked for, also those that found nothing. An IDE edit right after the keys (a format on save, a reload) was taken for one of them and passed over. A collapse now counts the undos and redos that changed the text, and what is still expected when the update's events have all come is forgotten then (a mark and a deferred sweep, ADR 1292). `an_ide_edit_after_a_collapse_that_could_not_reach_the_start_moves_marks` (main: 4 of 4, `` `a `` on the line break before `Z`).
  4. **Replace mode lost its caret after a lone regional indicator.** 🇩 typed before a character that pairs with it (`X🇺`) made a cluster the caret was snapped out of, so the next character replaced the wrong one and Backspace put back the wrong text; an accent or 🇩 typed onto a cluster from before `R` could not be taken back. Replace mode's own caret may sit inside a cluster it made, and a character joining a cluster from before the session records it for Backspace (ADR 1293). `replace_mode_after_a_lone_regional_indicator` (main: 14 of 14, 🇩 then Backspace on `A¦X🇺🇸` gave `¦X🇩🇺🇸`); `replace_mode_lone_regional_indicators_then_backspaces_give_the_text_back` (main: 62 of 168).
- **Fuzz extension:** the random-keys test slices native runs every 5 steps and delivers `]d`'s caret move at the end of the update, as the app does; its keys add `]d`, macros of `]d` with edits, `20@a`, undo inside macros (`qaxuq`, `qauAab<Esc>q`, `qaiz<C-o>uy<Esc>q`, `qax<C-r>q`), `3u`, and lone regional indicators and a combining mark, in Replace mode too. The simulator keeps no undo step for an edit that changes nothing, as gpui-base.
- **Perf:** the `vim-mode` journey, debug driver builds of main 7104cd3 and this branch, llvmpipe under Xvfb in `iridis-linux-run:spike`, alternating, ten pairs at 1-minute load 1.1–22.8 (other agents building; pairs 7–10 at 5–23). The driver polls at about 96 ms. Medians, with ranges:

  | | main 7104cd3 | branch |
  |---|---|---|
  | `500@a` of `jk` (1,000 steps): a key typed during it answered | 96.0 ms (95.1–96.2) | 96.0 ms (81.0–96.7) |
  | `500@a`: the `x` typed after it landed | 491 ms (288–495) | 490 ms (291–492) |
  | `50000@a` of `jk` (100,000 steps): a key typed during it answered | 75.6 ms (71.3–115.8) | 82.7 ms (71.4–112.5) |
  | `50000@a`: time to finish | 1.04 s (0.82–2.34) | 1.02 s (0.82–2.52) |
  | `20000@b` of `A!`, then Esc: Esc answered | 187 ms (165–406) | 182 ms (166–350) |
  | `20000@b` of `A!`, then a click on line 16 | unchanged (10 of 10) | unchanged (10 of 10) |
  | `300@c` of `Q6GA!<Esc>` | stopped after 12 or 25 runs (10 of 10) | 300 of 300 (10 of 10), 464 ms (416 ms–1.04 s) |
  | `20000@b`, then a click in the file tree | not reached (the step before failed) | stopped (10 of 10) |

  `50000@a`'s finish time is two-valued at load under 6 (about 0.82 s or 1.02 s, two driver polls apart) on both builds: main 5 of 6 at 0.82 s, the branch 3 of 6; the paired differences average 7 ms over the ten pairs. ADR 1228's latency is kept. The new work: per slice pause and per run, one deferred call that pops what never came; per undo or redo, a rope clone (a reference count) and one compare that stops at the first difference; per mouse-down while Vim is on, one flag test.
- **Checks:**
  - fmt; `perf check-budgets` (51, valid); xtask tests (123); `check-hot`; `check-private`; `cargo deny check`; known-limitations regenerated (the caret moved between slices, IDE actions in a run, `.` after `<C-o>u` in), then `--check`.
  - Workspace tests without ide-ui: 1,374 passed, 0 failed, 146 ignored (as main). No gated Elixir suite covers ide-ui or xtask.
  - ide-ui in Docker: clippy with and without `--features driver`; tests 420 passed, 2 ignored (main 415); journeys 19/19 and redaction, crash cases 11/11 and redaction (load about 10).
  - `check-macos`; Windows clippy (`cargo xwin clippy --all-targets`) for ide-ui and xtask.
- **ADRs:** 1290 (a sliced run stops at a click, not at a caret move), 1291 (the engine's undo and redo expected in order), 1292 (expected events that never come go when the update ends), 1293 (Replace mode after a lone regional indicator). ADR 1273 marked amended. No protected files changed.
- **Outside Vim:** `editor/split.rs` (one line: the editor area paints the click guard, ADR 1290), `editor/line_endings.rs` (its Vim hook gets `cx`, ADR 1292), and the `vim-mode` journey (`xtask/src/journeys/alpha.rs`: a keymap.txt line, two steps). `editor/mod.rs` is not touched, nor any of batch AA's or WX-02's files.
- **V-01 open items after hardening AB** (Vim mode; batch Z's list, plus the caret moved between slices, IDE actions in a run and `.` after `<C-o>u`):
  - **Not done:**
    - The `:s` preview shows matches and a count, not the replaced text. The `c` flag is ignored.
    - No search offsets (`/foo/e`), `\zs`/`\ze`/`\%V`, or back-references in patterns.
    - No `:normal`, `:g` or `:sort`. No `za`/`zc`/`zo` (only `zR`/`zM`).
    - No cursor movement inside the command line.
    - `<C-o>` in insert mode splits that insert into two undo steps.
    - `d%` backward from an `end` leaves part of the token.
    - The block cursor does not show on an empty line, and covers only the first character of a ligature such as `|>` (VIM-10).
    - No relative line numbers (VIM-10): gpui-kit draws absolute numbers only.
    - Vim mode covers the editor only: `j`/`k` in the file tree are not Vim keys.
    - On macOS, Option types the layout's character, so `<M-j>`/`<A-j>` mappings don't fire there. There is no setting for Option as Meta (ticket: "Vim: an Option-as-Meta setting on macOS, default off").
    - With a Windows or Linux input method on, normal-mode keys can still open its composition window; what it commits is taken as keys (VIM-09; GPUI has no way to turn the input method off per mode).
    - On the command line an input method's composition is not drawn, and on macOS Enter during it runs the command.
    - A `ctrl-alt-<key>` binding in keymap.txt is matched before Vim or the terminal sees an AltGr character on Windows.
    - A macro replay puts in the recorded insert text as it was; in another indentation it is not re-indented.
    - `:s` with `\<`/`\>` uses `regex`'s word edges, so `?` and `!` names don't match at a word end there (searches and `*` do).
    - A macro or mapping that needs more than 200,000 steps for one batch of keys is stopped with a message, even one that would end later.
    - An IDE edit that lands exactly at the cursor while typing (not before or after it) counts as typed, so `.` repeats it.
    - An IDE edit between slices of a long run is not held; the run goes on against the edited text.
    - The caret moved between slices of a long run by something that is not a click (a language server's answer to an earlier `gd`, the debugger stopping in this file) is where the next slice goes on.
    - An IDE action in a macro or mapping (keymap.txt `nmap Q input::MoveDown`, `]d`) runs after the keys that follow it in the same frame, so `Q6GA!` appends where `6G` went and can now and then put a `!` on another line.
    - `.` after an insert with `<C-o>u` in it (`Ac<C-o>ud<Esc>`) replaces text on the next line: the insert restarts where the caret was before the undo.
- **Not done (batch AB):**
  - The Mac and Windows checks are the founder's ("Vim macros and Replace mode (hardening AB)" in `docs/demo/README-macos.md`, "Vim macros (hardening AB)" in `README-windows.md`).
  - The `.` after `<C-o>u` bug (ADR 1291) and the order of IDE actions in a run (ADR 1290) were found here and are not fixed: each needs the engine to wait for the editor (the undo's caret, the action's end), a change past this batch's findings.
  - Upstream issues worth filing (not filed; GitHub is read-only here): gpui-base's Undo with nothing to undo propagates without saying so, and it has no public undo depth or revision to ask; GPUI gives an edit event no origin, so the adapter matches events by order.

## 2026-12-24 — Lead: batch AB merged

- **Merge:** batch AB branched from 7104cd3; main had moved to 222f2fb (AA, WX-02 and the privacy-scan follow-up), so the lead reran every check on the merged tree: workspace 1,391 passed (146 ignored), ide-ui 421 passed (2 ignored), journeys 19/19, crash cases 11/11, xtask 135, `check-private` 2,579 files clean, budgets 51, `check-hot`, `known-limitations --check`, `cargo deny`, `helper --check`, Windows clippy for ide-ui and xtask, and `check-macos` all clean. Only docs conflicted (ADR index, demo READMEs, progress, issue-mining table); both sides kept.

## 2026-12-24 — Hardening batch AC: ending cleanly when the system ends Iridis, and two review findings of batch AA (ADRs 1300–1301)

- **Hardening batch AC done on Linux** (ADRs 1300–1301), on branch `ticket/hardening-ac` from main 709f94b. No new features (ADR 0711). "Failed on main" means main's app (709f94b, built as the driver build) run by this branch's new crash cases. Verdicts: `docs/testing/issue-mining/README.md` ("Batch AC verdicts").
- **What a signal did on main** (crash case `sigterm-mid-edit`: unsaved text, the newest line typed just before; `sleep 600` in a terminal; the app under `mix run --no-halt`; Expert; a zoom step waiting for `settings.lock`; 21 owned processes; `kill -TERM`): Iridis died at once (signal 15). The newest keystrokes were in no recovery snapshot (they are written after a tick with no change, ADR 0123), the zoom step was lost, the session was the last timed write. Owned processes were gone at once (the crash reaper, ADR 0211); the project was untouched and no temporary file was left (every writer uses a temporary name).
- **Fixed (the test failed on main):**
  - **`SIGTERM`, `SIGHUP` and `SIGINT` keep the work** (ADR 1300). Handlers through signal-hook 0.4.6 (already in the tree through alacritty_terminal) only set a flag and write to a self-pipe; a thread wakes the app, which quits on its next turn without asking. The first quit hook (added before any window, so before the hooks that stop processes) writes every window's session and place, finishes a save in flight, writes every dirty file's text to its recovery snapshot now and keeps it for the next start, and writes queued settings (bounded at 500 ms); then the ordinary quit hooks stop terminals, the app, Expert and test runs. A second signal, or 4 s after the first, exits at once (the reaper ends what is left). A signal ignored at start (`nohup`) stays ignored. `sigterm-mid-edit` (main: "the app ended by the signal itself (signal: 15 (SIGTERM)); settings.txt lost the zoom step (ui.font_size None, was 13); the restored text lacks `# hac typed just before the SIGTERM`"); `sighup-mid-edit` (main: "the app ended by the signal itself (signal: 1 (SIGHUP)); the next start offered no unsaved text").
  - **A quit GPUI starts by itself keeps the work too** (ADR 1300): every quit Iridis starts goes through `system_end::quit` (the twelve `cx.quit()` calls and `quit_app`), and a unit test fails on any other `cx.quit()`. Covers the display going away at a Linux logout and Windows' `WM_ENDSESSION` (gpui-fast-windows runs its quit hooks there; no GPUI change needed). Crash case `display-gone-mid-edit`, the case's own X server killed under Iridis (main: "the next start offered no unsaved text").
- **Fixed, macOS only (review of batch AA, ADR 1301):**
  - **A. A Dock quit or logout could ask where nobody sees it** (Iridis hidden, minimized or behind another app): the app is activated and the asking window un-minimized and raised first. Exposed by reading; `check-macos`; founder steps.
  - **B. A quit question closed in code (gpui-component skips `on_close`) left the OS quit unanswered**, so AppKit waited and later quit events were cancelled: while the question is open a 500 ms check settles it when its dialog is gone and tells the waiting quit no. Latent. `workspace_leave::tests::a_question_closed_unseen_is_settled_once`. The signal path tells a waiting quit yes.
- **Immune / covered:** owned processes at a signal (the reaper; now the ordinary hooks); half-written files (temporary names everywhere); macOS `SIGTERM` (the same handler, `check-macos`).
- **Perf** (debug driver build under Xvfb in Docker, paired and alternating, 3 pairs, load 10–19 from other agents): the fast part takes 12 ms with nothing waiting and 301–303 ms when it waits for the settings lock held 300 ms past the signal; `SIGTERM` to exit: main 0.10 s (text and setting lost), now 0.50 s (the 0.30 s wait included); `SIGHUP` to exit 0.10–0.20 s. An ordinary Quit (`phoenix-orphans`, 16–21 processes): main 0.4/0.4/0.4 s, now 0.5/0.5/0.4 s (the harness polls every 100 ms). Nothing on the keystroke path; a quit question open polls twice a second.
- **Not done (batch AC):**
  - Asking first at a Linux logout (a logind `Inhibit` lock or XSMP) or a Windows sign-out (answering `WM_QUERYENDSESSION` FALSE with `ShutdownBlockReasonCreate`, through a window procedure GPUI does not expose): new behaviour in the hardening window; the work is kept instead.
  - Windows: when `WM_ENDSESSION` arrives while GPUI's app state is borrowed, GPUI posts `WM_QUIT` instead and Windows may end Iridis before the hooks run.
  - Untitled buffers are snapshotted but not offered at the next start, as after a crash (unchanged).
  - `ShutdownBlockReasonCreate` to show "Iridis is saving": the fast part takes milliseconds.
  - The Mac and Windows checks are the founder's: "When the system ends Iridis (hardening AC)" in `docs/demo/README-macos.md` and `README-windows.md`.
- **F-03a open items after hardening AC** (journeys, crash cases and the soak; earlier batches' items carried over):
  - **Not done:**
    - The fetch panel's "Undo the change" offer does not survive an IDE crash mid-fetch; `mix.exs` keeps the new dependency, unfetched, until Mix: Get Dependencies.
    - On a project whose formatter uses a plugin (Phoenix's HTML formatter) and has no `_build` yet, Format Document only explains why it did not format until Expert has built the project, which can be a while after "Expert: ready" on a large project. The `mix format` fallback never compiles the plugin.
    - Refresh Project and opening another folder still end the terminals (they ask first when one is running a command): their shells are not kept.
    - A shell whose prompt keeps a helper running (a zsh theme's `gitstatusd`) or that a wrapper `exec`s under another name counts as running a command, so leaving asks once more than needed.
    - A logout or shutdown on Linux and Windows, `kill` and `docker stop` quit without asking about running work: the unsaved text is kept and offered at the next start, settings are saved, and the running work ends. On macOS a logout asks first.
    - An Expert started by another editor on the same cache folder does not take Iridis's engine lock, so the two can still race; Iridis then shows "Expert: engine failed. Restart?" instead of "ready".
- **Checks** (Linux):
  - fmt; `perf check-budgets` (51, valid); xtask tests (134); `check-hot`; `check-private` (2,578 files clean); `known-limitations` (regenerated: the system-end item rewritten) and `--check`; `cargo deny check`: all pass.
  - Workspace tests without ide-ui: 1,390 passed, 0 failed, 146 ignored (main 1,390). Only ide-ui and xtask changed, so no gated Elixir suite applies.
  - ide-ui in Docker: clippy with and without `--features driver`: clean; tests 420 passed, 2 ignored (main 416). Journeys 19/19 and crash cases 14/14 (11 + `sigterm-mid-edit`, `sighup-mid-edit`, `display-gone-mid-edit`), each with redaction (load 9–28).
  - Windows xwin clippy `--all-targets` for ide-ui and xtask: clean. `check-macos` (both passes): clean.
- **Upstream, worth filing (not filed; GitHub is read-only here):** GPUI gives no reason with `on_app_quit` (the user, the session ending, the display gone); Windows has no hook for `WM_QUERYENDSESSION` or a shutdown block reason; a lost X11 connection ends the event loop with only a log line; gpui-component's `close_dialog`/`close_all_dialogs` skip a dialog's `on_close`.

## 2026-12-24 — Lead: batch AC merged

- **Merge:** batch AC branched from 709f94b; main had moved to f6cd33a (the privacy-scan follow-up and batch AB), so the lead reran every check on the merged tree: workspace 1,391 passed (146 ignored), ide-ui 425 passed (2 ignored), journeys 19/19, crash cases 14/14 (AC's `sigterm-mid-edit`, `sighup-mid-edit` and `display-gone-mid-edit` included), xtask 135, `check-private` 2,583 files clean, budgets 51, `check-hot`, `known-limitations --check`, `cargo deny`, `helper --check`, Windows clippy for ide-ui and xtask, and `check-macos` all clean. Only docs conflicted; both sides kept. `signal-hook` 0.4.6 (Unix) and `raw-window-handle` 0.6.2 are new direct dependencies of ide-ui, both already in the tree (MIT/Apache-2.0).
- **Needs the founder's Mac and Windows:** ADR 1300's signal and end-of-session path and ADR 1301's unhide-and-answer have only been type-checked there; the demo READMEs' "When the system ends Iridis (hardening AC)" steps are the first real test.

## 2026-12-24 — Hardening batch AD: the review of the debugger and the test runner (ADRs 1310–1313)

- **Hardening batch AD done on Linux** (ADRs 1310–1313), on branch `ticket/hardening-ad` from main 222f2fb. No new features (ADR 0711). Each of the four findings of the independent read-only review of the debugger (`ide-debug`, `helper/src`, ide-ui's debugger glue) and the test runner (`ide-exunit`, `formatter/`, ide-ui's test glue) was verified first. "Failed on main" means main's code with only this branch's test additions; for AD-3, main's agent with only the test-only fault hook added. Verdicts: `docs/testing/issue-mining/README.md` ("Batch AD verdicts").
- **Fixed (the test failed on main):**
  - **AD-1, a module whose original code a process still ran at detach stayed instrumented for good, and the next session's breakpoints there were `stale_beam`** (ADR 1310).
    - The restorer (`iridis_dbg_restorer`) has no 30 s limit any more. Once a second it checks only the processes that blocked the last try (≤ 16 `check_process_code` calls), and runs the full `soft_purge` when they are clear, or at least every 30 s. It logs at `notice` (domain `[iridis, debugger]`) what waits and for which processes.
    - The next agent takes the restorer's modules over at start. DEBUG_INFO lists them pending restore, a breakpoint there uses the loaded copy at once, and the tick restores them when they are free.
    - Every debug copy carries `-iridis_dbg_disk_md5(…)`. A later agent adopts a marked copy of the current `.beam` (the same recompile gives the same binary, so nothing is loaded; stale lines are turned off) instead of refusing it, which covers an agent that was killed.
    - The Detached state names the modules left instrumented ("Shop.Worker keeps the debugger's copy for now: a process still runs its original code…"). Before, it said "the original modules are back" in every case.
    - A repeated pending restore no longer sends INSTRUMENT_PENDING every second.
    - Gated `ide-runtime/tests/debug_rules_elixir.rs::a_module_left_instrumented_at_detach_is_taken_over_and_restored`. **Main:** the second session's breakpoint was `unverified`, `stale_beam`. 32 s after the detach, once the loop ended, the disk code never came back. Now the next session stops there, and the disk code is back 0.2–1.1 s after the loop ends; after a killed agent the copy is adopted, stops, and is restored by the tick. Host side: `ide-debug/tests/session.rs::detach_names_the_modules_it_left_instrumented`; `debug_ui::panel::tests::detached_names_the_modules_left_instrumented`.
  - **AD-2, a test that halted or crashed the VM kept its earlier "passed"** (ADR 1311, amending 0252). In a run that was not cancelled, a test still running at the end is Interrupted, replacing its earlier result (warning mark in the gutter and the tree). Not-run tests and cancelled runs keep the earlier result, as TE-03 requires. `ide-exunit/tests/catalog.rs::a_test_that_killed_the_vm_loses_its_earlier_pass` (main: `(Passed, RunSeq(0))` for `(Interrupted, RunSeq(1))`).
  - **AD-3, one raise in the agent's 1 s tick stopped the tick for the session** (ADR 1312). `handle/2`'s catch arms the tick again when the failed message was the current tick, and answers a compile waiting on a reload. Test-only hook: the persistent term `{iridis_dbg, fault}`. Gated `debug_rules_elixir.rs::a_tick_that_raised_keeps_ticking`: the tick raises for 2.5 s, then a reloaded breakpoint module still stops (main with the hook only: no stop, "the tick re-instrumented it").
  - **AD-4, debug test runs raised `assert_receive`'s default wait to 5 minutes, and with `--trace` a failing one looked hung** (ADR 1313, amending 0985). While any process is paused, the agent suspends the test's and `setup_all`'s processes (ExUnit's `ExUnit.Server` table, the same in Elixir 1.18–1.20), so their timers stand still; they are resumed when nothing is paused and at detach. The formatter raises the default only where the table is missing. Gated `ide-debug/tests/test_run_elixir.rs`: `a_message_that_never_comes_fails_at_once_in_a_debug_run` (fails at 100 ms, 0.7 s after the run started; main: not failed within 60 s) and `a_written_timeout_waits_while_the_sender_is_paused` (`assert_receive msg, 200` with the sender paused 1.5 s passes; main: "no matching message after 200ms"). ADR 0985's own test passes with the default 100 ms.
- **Immune or covered:** nothing; all four reproduced. The reviewer's "held up" list (never left paused, detach restores exact disk bytes, nothing written into `_build`, bounded queues, "nothing ran is not a pass") was not re-checked beyond the suites below.
- **DBG-08 open items after hardening AD** (ADR 1313):
  - **Open:**
    - While a debug test run is paused, the test's own process (and `setup_all`'s) waits, written timeouts and `refute_receive` included. Processes the test started do not: a task's `Task.await`, or a `GenServer.call` made from another process, still times out. Where ExUnit's process table is missing (a future Elixir), the default `assert_receive` wait is 5 minutes instead.
    - There is no Debug for the whole suite or an umbrella.
- **DBG-09 open items after hardening AD** (ADR 1310):
  - **Open:**
    - Run configurations get `+D` but run in a terminal without the runtime helper, so Debug cannot attach to them yet (Debug a configuration starts it under the debugger, as before).
    - A compile in another OS process (a terminal `mix compile`, the IDE's compile job) is picked up by Phoenix's listener and loaded lazily: the first request(s) after it run uninstrumented until MODULES_CHANGED or the 1 s tick re-arms them, within a second.
    - A process paused in a module survives the first reload of that module, but a second reload while it is still paused (or still in the old code) ends it: Mix purges old code with `code:purge/1`. Resume before saving that module again.
    - Breakpoints follow edits made in Iridis only: a file changed outside it (another editor, a git checkout) keeps its breakpoints on their line numbers.
    - During a compile the breakpoint may show "not loaded" for up to a second before `on_module` re-arms it (gutter flicker).
    - A module whose original code a process still runs after detach stays instrumented (its lines off) until that process leaves it; the Detached state names it. If the debugger's agent was killed rather than detached, such a copy stays until a breakpoint is set in it again or the VM restarts.
- **Not done (batch AD):**
  - Scanning every loaded module for the mark when an agent starts, to restore copies a killed agent left (a walk of `code:all_loaded/0` on each attach).
  - Holding processes the test spawned (only ExUnit's own test and `setup_all` processes are known).
  - `iridis_helper.erl` and `iridis_helper_clause.erl` use `catch Expr`, which OTP 29's `erlc` warns about (the committed beams are built with OTP 27, so nothing fails); not touched here.
- **Perf:**
  - `debug.instrument` (gated `debug_instrument_budget_on_phoenix`, 11 modules × 5, release, paired and alternating with main's beams): branch p50 9.79 / 9.97 ms, p95 46.7 / 47.1 ms; main p50 9.35 / 9.24 ms, p95 47.4 / 48.1 ms (load 1.7–5.4). The p95 is unchanged; the p50 is up by about 0.5 ms (one more attribute in the debug copy and an MD5 comparison). Budget p95 ≤ 100 ms.
  - Holding test processes costs a `map_size` pair per agent message, and an ETS select of one or two rows when the paused or stepping count changes. Debug test run on phoenix (`test_run_elixir`, 3 rounds, load 9–11): plain p50 699 ms, debug with two stops p50 818 ms, start to first stop p50 741 ms, cancel while paused 42–57 ms, in line with DBG-08's numbers.
  - The catalog's run end does one more comparison per unfinished test. Nothing on the keystroke path.
- **Checks** (Linux):
  - fmt; `perf check-budgets` (51, valid); xtask tests (135); `check-hot`; `check-private` (2,578 files clean); `known-limitations` (regenerated: DBG-08's and DBG-09's items) and `--check`; `cargo deny check`; `helper --check` (OTP 27 `erlc`; the changed modules also build warning-free with OTP 28's and 29's): all pass. Clippy `-D warnings` for ide-debug, ide-exunit and ide-runtime, all targets: clean.
  - Workspace tests without ide-ui: 1,393 passed, 0 failed, 150 ignored (main about 1,391).
  - Gated suites (release, `HEX_OFFLINE=1`), OTP 29.2 / Elixir 1.20.5: ide-runtime `debug_elixir` 3, `debug_rules_elixir` 4 (2 new), `helper_elixir` 13, `live_elixir` 4, `macro_elixir` 5, `reload_elixir` 1, `phase_e` 8; ide-debug `session_elixir` 4, `stepping_elixir` 1, `values_elixir` 4, `beam_elixir` 2, `lines_elixir` 2, `running_app_elixir` 3, `test_run_elixir` 6 (2 new); ide-exunit `elixir` 7, `phase_d` 8, `truth` 4: all pass (load 7–34). OTP 28.5 and 27.3 (Elixir 1.20.5 / 1.19.7): `helper_elixir` 13 each, ide-exunit `elixir` 7 and `phase_d` 8 on 27; the debugger suites return early below OTP 29, as designed. After the restorer's idle back-off (last commit): `debug_rules_elixir`, `debug_elixir`, `helper_elixir` and `running_app_elixir`'s attach test again: pass.
  - ide-ui in Docker: clippy with and without `--features driver`: clean; tests 417 passed, 2 ignored (main 416). Journeys 19/19 and crash cases 11/11, each with redaction (load 6–29).
  - Windows: `cargo xwin clippy --target x86_64-pc-windows-msvc -p ide-exunit -p ide-debug -p ide-runtime -p ide-ui --all-targets -- -D warnings` in Docker: clean. macOS: `cargo xtask check-macos`: clean.
- **Founder checks:** none platform-specific (the engine and the formatter are OTP and Elixir code; the panel text is the same everywhere). The DBG-08 text in both demo READMEs now says the test waits while a process is paused.
- **Upstream, worth filing (not filed; GitHub is read-only here):** ExUnit's formatter events carry no test process pid (`ExUnit.Test` has none; only the test's context has `:test_pid`), so a debugger has to read `ExUnit.Server`'s ETS table, an internal, to find it.

## 2026-12-24 — Lead: batch AD merged

- **Merge:** batch AD branched from 222f2fb; main had moved to d0ffff7 (batches AB and AC), so the lead reran every check on the merged tree: workspace 1,393 passed (150 ignored), ide-ui 426 passed (2 ignored), journeys 19/19, crash cases 14/14, xtask 135, `check-private` 2,587 files clean, budgets 51, `check-hot`, `known-limitations --check`, `cargo deny`, `helper --check` (OTP 27), Windows clippy for ide-ui, ide-debug, ide-exunit, ide-runtime and xtask, and `check-macos` all clean. Only docs conflicted; both sides kept. AB and AC touched no debugger, helper or test-runner code, so AD's gated Elixir suites (OTP 27, 28, 29) stand.

## 2026-12-24 — Hardening batch AE: Replace mode starts again where the caret moved; Replace mode's `<C-w>`/`<C-u>` put back what was replaced; `<C-o>` stops the insert and `.` after it repeats only what was typed after it (ADRs 1320–1324)

- **Hardening batch AE done on Linux** (ADRs 1320–1324), on branch `ticket/hardening-ae`, from main f6cd33a. No new features (ADR 0711). It takes the five findings of the independent review of batch AB (Vim Replace mode). "Failed on main" means the branch's new tests were run against main's `vim/engine.rs`, `vim/insert.rs` and `editor/vim_keys.rs` (the simulator's one call adapted), and the journey step against a driver build of the same. The Vim tests cite the `:help` tags they follow, and their expected texts were checked against Vim 9.1 run as a binary (`vim -u NONE`; no Vim, Neovim, IdeaVim, Zed or VSCodeVim code was read or used). Per-class verdicts: `docs/testing/issue-mining/README.md` ("Batch AE verdicts").
- **Fixed (the test failed on main):**
  1. **Backspace in Replace mode after the caret moved wrote saved text over the user's** (findings 1 and 2). The stacks of replaced characters and of clusters a typed accent joined (ADR 1293) were kept across arrow keys, `<Home>`/`<End>`, `<C-o>`'s command, clicks and jumps; `<C-o>` also came back in insert mode. They are cleared wherever Replace mode starts again (and at an IDE edit before the caret), the engine's caret follows the line-ending check, and `<C-o>` comes back to Replace mode (ADR 1320). `vim::tests::hae::backspace_in_replace_mode_after_the_caret_moved_only_moves` (main: 76 of 88; `RX<Right><BS>` on `abcd` gave `Xacd`, an accent then `<Right><BS>` on `e¦abc` gave `éebc`, `a🇩¦bc` gave `a🇩🇩🇩c`, a click on the next line then `<BS>` gave `xez`); journey `vim-mode`, new step "Backspace after a move in Replace mode only moves" (main: line 6 `XYimport` became `XY mport` after Right and Backspace, in 4 of 4 runs).
  2. **Replace mode's `<C-w>` and `<C-u>` deleted instead of putting back** (found while fixing 1): the replaced characters were gone and a later Backspace wrote a stale one over text. They now take back one Replace-mode Backspace at a time (ADR 1321). `ctrl_w_and_ctrl_u_in_replace_mode_put_back_what_was_replaced` (main: 28 of 28; `RXY<C-w>` on `xx abcd ef` gave `xx cd ef`, a Backspace after it `xxbcd ef`).
  3. **`.` after `Ac<C-o>ud<Esc>` replaced the next line's text** (finding 3, ADR 1291's "found, not fixed"). The insert started again where the caret was before the undo, the undo's event was taken for typing, and `.` kept the command the insert began with. `<C-o>` now stops the insert as an arrow key does (its own undo step and `.` record), the insert starts again where the command left the caret at the next key, `.` after it is `i` (`R` in Replace mode), and the engine's undo and redo events no longer reach an insert session or a change (ADR 1322). `dot_after_an_insert_with_ctrl_o_repeats_only_what_was_typed_after_it` (main: 32 of 40; `wv` became `wd` and a line break; `RX<C-o>uY<Esc>j.` lost a line break; `iabc<C-o>u` undid only `c`); `dot_after_ctrl_o_never_deletes_text_the_insert_did_not_touch` (main: 242 of 648).
- **Docs (finding 4):** `docs/alpha/vim-mode.md` says the cursor never rests inside a cluster except Replace mode's own caret after half a flag (ADR 1293), says what Backspace, `Ctrl-w` and `Ctrl-u` do in Replace mode, and drops "`Ctrl-o` splits that insert into two undo steps" (three steps are Vim's behaviour) for the end-of-line difference below. Release notes: one sentence on Replace mode and `Ctrl-o`.
- **Kept (finding 5, ADR 1324):** on macOS the click that brings the window to the front still stops a running macro: gpui-fast-macos accepts the first mouse and nothing reads `first_mouse`, so that click moves the caret or acts like any other. Founder step added.
- **Simulator (ADR 1323):** the simulator coalesced Backspace into the typing before it, making an undo step that changed nothing; a collapse then failed and lost text in the simulator only (gpui-base keeps typing and Backspace apart). Found by the random-keys test once its keys grew. The simulator also has a click (`Sim::click`).
- **Fuzz extension:** the random-keys test moves the caret inside Replace sessions (`◀`: the four arrows, `<Home>`, `<End>`, `<C-o>l`, `<C-o>u`, a click) and checks that a Backspace right after leaves the text as it was (main: 32 of 384 runs failed it); it also types `<C-w>`, `<C-u>`, `RXY`, `R<C-o>l`, `Ac<C-o>ud<Esc>j.`, `RX<C-o>uY<Esc>j.` and a macro with `<C-o>x`. The oracle ran in 60 of the 384 runs.
- **Perf:** the `vim-mode` journey, debug driver builds of main f6cd33a's engine and this branch, llvmpipe under Xvfb in `iridis-linux-run:spike`, alternating main/branch, four pairs at 1-minute load 5.1–19.1 (other agents building). The driver polls at about 96 ms. Medians (runs):

  | | main f6cd33a | branch |
  |---|---|---|
  | `500@a` of `jk`: a key typed during it answered | 96.0 ms (80–96) | 95.9 ms (96–96) |
  | `500@a`: the `x` typed after it landed | 282 ms (275–289) | 289 ms (274–489) |
  | `50000@a` of `jk`: a key typed during it answered | 94.5 ms (73–100) | 92.1 ms (73–94) |
  | `50000@a`: the `x` landed | 1.49 s (0.82–2.31) | 1.05 s (0.83–2.29) |
  | `20000@b` of `A!`, then Esc: Esc answered | 227 ms (173–322) | 190 ms (181–265) |
  | `300@c` of `Q6GA!<Esc>`: done | 456 ms (432–929) | 459 ms (448–899) |

  The differences are within the load's spread. The new work: a flag test per key in `Vim::step` and `passthrough`, two `Vec::clear` per caret move in Replace mode, one compare per line-ending fix; a Replace-mode `<C-w>` makes one edit per cluster it takes back.
- **Checks:**
  - fmt; `perf check-budgets` (51, valid); xtask tests (135); `check-hot`; `check-private` (2,585 files clean); `cargo deny check`; known-limitations regenerated (the items below), then `--check`.
  - Workspace tests without ide-ui: 1,391 passed, 0 failed, 146 ignored (as main); in one earlier run under load `xtask demo::tests::a_missing_windows_target_is_added_and_a_present_one_left` failed once and passed on its own 3 of 3 times and in the rerun (not touched here). No gated Elixir suite covers ide-ui or xtask.
  - ide-ui in Docker: clippy with and without `--features driver`; tests 425 passed, 2 ignored (main 421); journeys 19/19 and redaction, crash cases 11/11 and redaction.
  - `check-macos`; Windows clippy (`cargo xwin clippy --all-targets`) for ide-ui and xtask.
- **ADRs:** 1320 (Replace mode starts again where the caret moved), 1321 (Replace mode's `<C-w>` and `<C-u>`), 1322 (`<C-o>` stops the insert; the insert starts again at the caret), 1323 (the simulator's typing and Backspace steps), 1324 (a focusing click stops a running macro). No protected files changed.
- **Outside Vim:** the `vim-mode` journey (`xtask/src/journeys/alpha.rs`: one step). No other file outside `vim/`, `editor/vim_*.rs` and docs.
- **V-01 open items after hardening AE** (Vim mode; batch AB's list, without "`<C-o>` splits that insert into two undo steps" (Vim's behaviour) and "`.` after an insert with `<C-o>u`" (fixed), plus three found here):
  - **Not done:**
    - The `:s` preview shows matches and a count, not the replaced text. The `c` flag is ignored.
    - No search offsets (`/foo/e`), `\zs`/`\ze`/`\%V`, or back-references in patterns.
    - No `:normal`, `:g` or `:sort`. No `za`/`zc`/`zo` (only `zR`/`zM`).
    - No cursor movement inside the command line.
    - `d%` backward from an `end` leaves part of the token.
    - The block cursor does not show on an empty line, and covers only the first character of a ligature such as `|>` (VIM-10).
    - No relative line numbers (VIM-10): gpui-kit draws absolute numbers only.
    - Vim mode covers the editor only: `j`/`k` in the file tree are not Vim keys.
    - On macOS, Option types the layout's character, so `<M-j>`/`<A-j>` mappings don't fire there. There is no setting for Option as Meta (ticket: "Vim: an Option-as-Meta setting on macOS, default off").
    - With a Windows or Linux input method on, normal-mode keys can still open its composition window; what it commits is taken as keys (VIM-09; GPUI has no way to turn the input method off per mode).
    - On the command line an input method's composition is not drawn, and on macOS Enter during it runs the command.
    - A `ctrl-alt-<key>` binding in keymap.txt is matched before Vim or the terminal sees an AltGr character on Windows.
    - A macro replay puts in the recorded insert text as it was; in another indentation it is not re-indented.
    - `:s` with `\<`/`\>` uses `regex`'s word edges, so `?` and `!` names don't match at a word end there (searches and `*` do).
    - A macro or mapping that needs more than 200,000 steps for one batch of keys is stopped with a message, even one that would end later.
    - An IDE edit that lands exactly at the cursor while typing (not before or after it) counts as typed, so `.` repeats it.
    - An IDE edit between slices of a long run is not held; the run goes on against the edited text.
    - The caret moved between slices of a long run by something that is not a click (a language server's answer to an earlier `gd`, the debugger stopping in this file) is where the next slice goes on.
    - An IDE action in a macro or mapping (keymap.txt `nmap Q input::MoveDown`, `]d`) runs after the keys that follow it in the same frame, so `Q6GA!` appends where `6G` went and can now and then put a `!` on another line.
    - `<C-o>` at the end of a line leaves the cursor after the last character, so a motion after it starts one character further right than in Vim (`Ac<C-o>hd` puts `d` before `c`).
    - After an arrow key or `<C-o>` in Replace mode, `.` replaces as `R` does; Vim's puts the text in.
    - In insert mode a click does not start a new undo step or `.` record (Vim's `i_<LeftMouse>` does), and during `<C-o>`'s command from Replace mode the status bar shows `(INSERT)`.
- **Not done (batch AE):**
  - The Mac and Windows checks are the founder's ("Vim macros and Replace mode (hardening AE)" in `docs/demo/README-macos.md`, "Vim Replace mode (hardening AE)" in `README-windows.md`).
  - The three Vim differences above are listed, not changed: each changes what `.` or the caret does in cases that lose no text.
  - Upstream issues worth filing (not filed; GitHub is read-only here): GPUI gives an edit event no origin and runs an action's undo synchronously while its event comes at the end of the update, so the adapter has to match events by order (as batch AB noted).

## 2026-12-24 — Lead: batch AE merged

- **Merge:** batch AE branched from f6cd33a; main had moved to 4737896 (batches AC and AD), so the lead reran every check on the merged tree: workspace 1,393 passed (150 ignored), ide-ui 430 passed (2 ignored), journeys 19/19, crash cases 14/14, xtask 135, `check-private` 2,593 files clean, budgets 51, `check-hot`, `known-limitations --check`, `cargo deny`, `helper --check`, Windows clippy for ide-ui and xtask, and `check-macos` all clean. Only docs conflicted; both sides kept.

## 2026-12-24 — Hardening batch AF: review of batch AC, the system ending Iridis (ADRs 1330–1334)

- **Hardening batch AF done on Linux** (ADRs 1330–1334), on branch `ticket/hardening-af` from main d0ffff7. No new features (ADR 0711). An independent read-only review of batch AC found five defects; each was verified first. "Failed on main" means main's driver build (d0ffff7) run by this branch's new crash cases, or main's `ide-doc` with only this branch's new tests. Verdicts: `docs/testing/issue-mining/README.md` ("Batch AF verdicts").
- **Fixed (the test failed on main):**
  - **Closing the terminal Iridis was started from lost the newest text** (ADR 1330). An interactive bash passes the hangup on to its jobs and exits, and the kernel then sends `SIGHUP` to the foreground job again, milliseconds later; a logout may send `SIGTERM` then `SIGHUP`. ADR 1300's "a second signal exits at once" took the second one. Now, once Iridis is ending, `SIGHUP` and `SIGTERM` are logged and ignored; only `SIGINT` 1 s or more after the first signal (Ctrl+C pressed again) exits at once; the 4 s budget still holds. Crash cases `sighup-twice-mid-edit` and `sigterm-then-sighup-mid-edit` (main: "the app ended by the signal itself (exit status: 129); the next start offered no unsaved text") and `terminal-closed-mid-edit`, Iridis the foreground job of `bash -i` in a pty whose terminal closes (main: the same in 2 runs of 3; in the third the kernel merged the two signals). Now each exits 0 in 0.2 s and the log shows the second `SIGHUP` "0 ms" or "5 ms after the first signal: already ending".
  - **More than 16 unsaved files: 16 kept, and the log said all** (ADR 1331). `snapshot_all` ran one tick into the writer's 16-job queue. It now queues more as the writer drains, until every dirty document is written or its deadline, and counts only writes the writer acknowledged. `ide-doc` `snapshot_all_writes_every_dirty_document_past_the_queue` (main: "16 of 40 on disk"); crash case `sigterm-many-dirty`, a Find in Project replace in 40 open files then `SIGTERM` (main: "17 of 40 unsaved files kept"; now 40, all offered at the next start).
  - **A snapshot that failed was counted as kept** (ADR 1332). `ide-doc` `snapshot_all_reports_a_write_that_failed` (main: reported written).
  - **The snapshots' 1.5 s could be waited twice, per window, behind an unbounded settle of saves** (ADR 1333). One deadline for every window, waited once; the saves in flight are settled after the snapshots and settings. `ide-doc` `snapshot_all_waits_at_most_its_timeout` (main: 1.0 s for a 500 ms timeout).
  - **The quit guard saw only `cx.quit()`** (ADR 1334): it now finds `.quit()` on any receiver and `App::quit`, across lines and spacing. `system_end::tests::the_quit_guard_sees_every_spelling` (main's matcher finds 1 of its 6 spellings). Nothing in `ide-ui` quits another way.
- **Latent, fixed:** two windows releasing the shared recovery folder one after the other (ADR 1332): Iridis opens one workspace window per process; the folder is now released once, after every window.
- **Kept, documented:** the UI driver's own quit (its `quit` command or its input ending) stays a system end (ADR 1334): nothing tells it from GPUI quitting by itself, and keeping the text is the safe side. The journeys quit through Iridis's Quit.
- **Perf** (debug driver build under Xvfb in Docker, 3 pairs alternating main and branch, 1-minute load 16–33 from other agents): `SIGTERM` to exit in `sigterm-mid-edit` (21 owned processes, a 300 ms settings-lock wait): main 0.50, 0.60, 0.50 s; branch 0.50, 0.51, 0.50 s. An ordinary Quit in `phoenix-orphans` (11–22 owned processes): main 0.5, 0.7, 0.4 s; branch 0.4, 0.5, 0.4 s (the harness polls every 100 ms). 40 snapshots at a system end: the fast part took 418 ms (each fsynced), `SIGTERM` to exit 0.6 s. Nothing on the keystroke path; the ticks are unchanged.
- **Not done (batch AF):**
  - A hung save in flight still holds the quit after the text is kept, until the 4 s budget (Unix) ends Iridis; on a display gone or a Windows end of session there is no budget of Iridis's own.
  - Telling the driver's own quit apart from GPUI's needs a gpui-kit hook.
  - Two windows end to end: Iridis cannot open a second workspace window, so only the store is tested.
  - The Mac and Windows checks are the founder's: "Review of the system end (hardening AF)" in `docs/demo/README-macos.md` and `README-windows.md`.
- **Checks** (Linux):
  - fmt; `perf check-budgets` (51, valid); xtask tests (135); `check-hot`; `check-private` (2,588 tracked files clean); `known-limitations` (regenerated: unchanged) and `--check`; `cargo deny check`: all pass.
  - Workspace tests without ide-ui: 1,394 passed, 0 failed, 146 ignored (main about 1,391; the 3 new `ide-doc` tests). No gated Elixir suite covers `ide-doc`, `ide-ui` or `xtask`.
  - ide-ui in Docker: clippy with and without `--features driver`: clean; tests 427 passed, 2 ignored (main 425). Journeys 19/19 (load 8–16) and crash cases 18/18 (14 + `sighup-twice-mid-edit`, `sigterm-then-sighup-mid-edit`, `terminal-closed-mid-edit`, `sigterm-many-dirty`; load 9–15), each with redaction.
  - Windows xwin clippy `--all-targets` for ide-doc, ide-ui and xtask: clean. `check-macos` (both passes): clean.
- **Upstream, worth filing (not filed; GitHub is read-only here):** gpui-kit's driver quits through `App::quit` with nothing an `on_app_quit` hook can see; a flag or a reason would let an app tell a driven quit from the platform's.

## 2026-12-24 — Lead: batch AF merged

- **Merge:** batch AF branched from d0ffff7; main had moved to b7975ba (batches AD and AE), so the lead reran every check on the merged tree: workspace 1,396 passed (150 ignored), ide-ui 432 passed (2 ignored), journeys 19/19, crash cases 18/18 (AF's `sighup-twice-mid-edit`, `sigterm-then-sighup-mid-edit`, `terminal-closed-mid-edit` and `sigterm-many-dirty` included), xtask 135, `check-private` 2,598 files clean, budgets 51, `check-hot`, `known-limitations --check`, `cargo deny`, `helper --check`, Windows clippy for ide-ui, ide-doc and xtask, and `check-macos` all clean. Only docs conflicted; both sides kept.

## 2026-12-24 — Hardening batch AG: the review of batch AD (holding test processes, the restorer) (ADRs 1340–1345)

- **Hardening batch AG done on Linux** (ADRs 1340–1345), on branch `ticket/hardening-ag` from main b7975ba. No new features (ADR 0711). Each of the six findings of the independent read-only review of batch AD (OTP 29.2 `+D`, Elixir 1.20.5) was verified first. "Failed on main" means main's code with only this branch's test additions; for AG-2, main's agent with only the new test-only fault point added. Verdicts: `docs/testing/issue-mining/README.md` ("Batch AG verdicts").
- **Fixed (the test failed on main):**
  - **AG-1, a stepping test process was never held, so stepping into or over a `GenServer.call` from a test timed out while the server was paused** (ADR 1340, amending 1313; a regression from AD). A test process is now held whenever *another* process is paused, or is stepping from a pause that started less than 2 s ago. So a test stepping over or into a call waits as long as the server is paused, and stepping the process a test waits for costs the test none of its wait (OTP 29 keeps a suspended timer's remaining time: measured, a `receive … after 1000` suspended 1.5 s timed out at 2.5 s; on OTP 27 at the resume). A step never holds the stepping process itself; a step that runs longer than 2 s releases the tests until the next stop (a timer, not the tick). Gated `ide-debug/tests/test_run_elixir.rs`, the test file `tests/support/step_call_test.exs`:
    - `a_test_stepping_into_a_genserver_call_waits_while_the_server_is_paused` (step into `GenServer.call(Shop.Stepping.Counter, {:add, 1}, 1000)`, the server stops in `handle_call/3` for 2.5 s; main: `** (exit) exited in: GenServer.call(Shop.Stepping.Counter, {:add, 1}, 1000)`, no stop after the call);
    - `a_test_stepping_over_a_genserver_call_waits_while_the_server_is_paused` (the same with step over and a server breakpoint; main: the same timeout);
    - `a_step_in_the_sender_keeps_the_test_held` (the sender steps over `Process.sleep(300)` while the test waits in `assert_receive`, 100 ms; main: "Assertion failed, no matching message after 100ms", and the run ended before the step).
  - **AG-2, a tick that raised after its test-hold work lost the suspends it made, and the test stayed suspended after resume** (ADR 1341). The tick only marks a re-sync due; `hold_tests/1` suspends after the message, outside the `try`. New test-only fault point `tick_after_hold`. Gated `ide-runtime/tests/debug_rules_elixir.rs::a_tick_that_raised_after_holding_a_test_leaves_it_resumable` (the lab fakes ExUnit's table; main with the point: `suspended` after the paused call continued, `waiting` only once the agent exited).
  - **AG-3, modules taken over from the restorer cost a soft purge and a process scan each, every second** (ADR 1342). The agent's tick now uses the restorer's rule for every pending restore (check the blocking processes' stacks; the full try when they are clear, every 30 s, or every 5 s with none known; at once when someone else reloaded the module). Gated `debug_rules_elixir.rs::adopted_modules_are_not_purged_every_second`, 100,000 idle processes and three taken-over modules: soft purges by the agent in 3 s, main 8 and 6, now 0; VM CPU time in 10 s, main 11,289 and 12,640 ms (load 5), now 32 and 41 ms (load 5 and 15). The disk code is back once the loops end.
  - **AG-4, a hand-over to a restorer that was leaving, or a take the new agent gave up, orphaned modules** (ADR 1343). Both are monitored and acknowledged; a leaving restorer unregisters its own name first and takes a hand-over that reached it; one whose take was given up (or not acknowledged) keeps its modules. Gated `debug_rules_elixir.rs::a_restorer_that_was_leaving_loses_no_module` (a stand-in restorer exits at its first message; main: no restorer, and the disk code never came back) and `a_restorer_too_slow_for_the_next_agent_keeps_its_modules` (the restorer suspended 2.5 s while the next agent starts; main: it answered into the void and exited, the disk code never came back within 12 s; now back 0.5 s after the loop ended).
  - **AG-5, detach released the held tests before the guard resumed the paused processes** (ADR 1344). `release_tests/1` now runs after the guard stopped. Gated `debug_rules_elixir.rs::detach_releases_the_tests_after_the_paused_processes` (the held fake test notes whether the debugger slot is still taken when it first runs; main: `taken`).
  - **AG-6, a compile failure in another test file replaced a running async test's earlier pass with Interrupted** (ADR 1345, amending 1311). A run that ends `StartupFailed` (Mix shut the suite down) keeps a running test's earlier result, as a cancelled run does. `ide-exunit/tests/catalog.rs::a_compile_failure_elsewhere_keeps_a_running_tests_earlier_result` (main: `(Interrupted, RunSeq(1))` for `(Passed, RunSeq(0))`).
- **Immune or covered:** none; all six reproduced. **Residual risk, not verified** (ADR 1340): a test process suspended in the middle of an on-demand code load could keep the code server waiting, and with it an instrument or restore the agent asks for. The suspends are asynchronous, so the agent never waits on the test process itself; nothing reproduced it.
- **DBG-08 open items after hardening AG** (ADRs 1313, 1340):
  - **Open:**
    - While a debug test run is paused, or a step from a pause runs (for up to 2 s), the test's own process (and `setup_all`'s) waits, written timeouts and `refute_receive` included, also while the test itself steps over or into a call to the paused process. Processes the test started do not: a task's `Task.await`, or a `GenServer.call` made from another process, still times out. A step that runs longer than 2 s releases the test until the next stop. Where ExUnit's process table is missing (a future Elixir), the default `assert_receive` wait is 5 minutes instead.
    - There is no Debug for the whole suite or an umbrella.
- **Not done (batch AG):**
  - The code-server residual risk above is recorded, not tested.
  - A module the new agent gave up taking from a slow restorer stays the restorer's; if a breakpoint is set in it before the restorer restores it, the agent adopts the copy by its mark too, and the restorer's later restore removes that breakpoint's instrumentation until the tick re-arms it (within a second).
  - Holding processes the test spawned (unchanged from AD).
- **Perf** (OTP 29.2, release, paired and alternating A B B A × 3 with main's `iridis_dbg.beam` in a test binary built from the same tree):
  - `debug.instrument` (gated `debug_instrument_budget_on_phoenix`, 11 modules × 5): main p50 13.2 / 10.2 / 9.6 / 9.4 / 9.9 / 9.3 ms, p95 55.6 / 47.0 / 46.4 / 48.6 / 48.5 / 46.2 ms (load 6.0–9.5); branch p50 9.6 / 9.2 / 9.2 / 9.3 / 9.4 / 10.7 ms, p95 47.1 / 46.1 / 45.8 / 47.4 / 47.2 / 47.1 ms (load 5.7–12.7). Unchanged (medians p50 9.8 / 9.4 ms, p95 47.8 / 47.1 ms). Budget p95 ≤ 100 ms. One run of the whole suite in the first gated pass (load 22) and one at load 10 went over 100 ms on the branch; main's and the branch's binaries run back to back at load 6 then gave 9.2 / 9.4 ms p50 and 46.4 / 47.3 ms p95.
  - Debug test run on phoenix (`breakpoints_in_the_test_body_and_the_controller_stop`, 3 runs each round): debug run with two stops p50, main 598 / 598 / 598 / 598 / 590 / 598 ms, branch 598 / 598 / 598 / 585 / 603 / 598 ms; start to first stop p50, main 539–543 ms, branch 534–552 ms (load 5.3–11.0). Unchanged.
  - `debug.idle_overhead` (`running_app_elixir`): 0.999 x-floor (load 6–11).
  - Taken-over modules: see AG-3. Holding tests costs one more `map_size` key per agent message, and a timer only while steps alone hold the tests.
- **Checks** (Linux):
  - fmt; `perf check-budgets` (51, valid); xtask tests (135); `check-hot`; `check-private` (2,600 files clean); `known-limitations` (regenerated: DBG-08's first item) and `--check`; `cargo deny check`; `helper --check` (OTP 27 `erlc`; `iridis_dbg.erl` also builds warning-free with OTP 28's and 29's `-Wall`): all pass. Clippy `-D warnings` for ide-debug, ide-exunit and ide-runtime, all targets: clean.
  - Workspace tests without ide-ui: 1,394 passed, 0 failed, 158 ignored (main about 1,393; the new gated tests are ignored by default).
  - Gated suites (release, `HEX_OFFLINE=1`), OTP 29.2 / Elixir 1.20.5: ide-runtime `debug_rules_elixir` 9 (5 new), `debug_elixir` 3, `helper_elixir` 13, `live_elixir` 4, `macro_elixir` 5, `reload_elixir` 1, `phase_e` 8; ide-debug `session_elixir` 4, `stepping_elixir` 1, `values_elixir` 4, `beam_elixir` 2, `lines_elixir` 2, `running_app_elixir` 3, `test_run_elixir` 9 (3 new); ide-exunit `elixir` 7, `phase_d` 8, `truth` 4: all pass (load 5–25). In the first pass at load 22, `debug_instrument_budget_on_phoenix` (p95) and `idle_overhead_of_a_debuggable_launch` went over their bounds; rerun at load 6–11 both pass (above), and main's binary run beside it gave the same numbers. OTP 28.5 (Elixir 1.20.5) and 27.3 (Elixir 1.19.7): `helper_elixir` 13, ide-exunit `elixir` 7, `phase_d` 8, `truth` 4 each; the debugger suites return early below OTP 29, as designed.
  - ide-ui in Docker: clippy with and without `--features driver`: clean; tests 430 passed, 2 ignored (main 430). Journeys 19/19 and crash cases 14/14, each with redaction.
  - Windows: `cargo xwin clippy --target x86_64-pc-windows-msvc -p ide-debug -p ide-exunit -p ide-runtime --all-targets -- -D warnings` in Docker: clean. macOS: `cargo xtask check-macos`: clean.
- **Founder checks:** none platform-specific (the engine is OTP code and the catalog is plain Rust). The DBG-08 text in both demo READMEs now says stepping into or over a `GenServer.call` from a test does not time it out.
- **Upstream, worth filing (not filed; GitHub is read-only here):** none new. AD's ExUnit item (no test pid in the formatter's events) still stands.

## 2026-12-24 — Lead: batch AG merged

- **Merge:** batch AG branched from b7975ba; main had moved to 3fee10b (batch AF), so the lead reran every check on the merged tree: workspace 1,397 passed (158 ignored), ide-ui 432 passed (2 ignored), journeys 19/19, crash cases 18/18, xtask 135, `check-private` 2,605 files clean, budgets 51, `check-hot`, `known-limitations --check`, `cargo deny`, `helper --check` (OTP 27), Windows clippy for ide-ui, ide-debug, ide-exunit and ide-runtime, and `check-macos` all clean. Only docs conflicted; both sides kept. AF touched no debugger, helper or test-runner code, so AG's gated Elixir suites (OTP 27, 28, 29) stand.

## 2026-12-24 — Hardening batch AI: review of batch AF, keeping work at a system end and recovery snapshots (ADRs 1360–1367)

- **Hardening batch AI done on Linux** (ADRs 1360–1367), on branch `ticket/hardening-ai` from main 3fee10b. No new features (ADR 0711). An independent read-only review of batch AF found no text loss AF added, but six defects and two gaps; each was verified first. "Failed on main" means main's driver build (3fee10b) with only this branch's new crash cases and test hooks, main's `ide-doc` with only this branch's new tests, or main's code under the new unit test. Verdicts: `docs/testing/issue-mining/README.md` ("Batch AI verdicts").
- **Fixed (the test failed on main):**
  - **A dirty file that was moved or renamed came back under its old name** (ADR 1360; older than AF). `Document::set_path` left the snapshot's state alone, so the snapshot kept naming the old path and still counted as kept; the next start offered the text as "deleted since" and Restore made the old file again. A path change (and a new disk stamp, and a finished save) now marks the snapshot stale: the next tick, or a system end, writes it again, and a write in flight with the old path does not count. `ide-doc` `a_moved_document_snapshot_names_its_new_path` (main: "snapshot path after move = Some(…/a.ex)"); crash case `rename-mid-edit`, Rename… on a tab with unsaved edits then `kill -9` (main: "10 s after the rename the snapshot still named the old path; the text was restored for …/money.ex, not the renamed file; Restore and save made the old file again"; now the snapshot names the new path within a tick and Restore writes the renamed file).
  - **A save in flight at a system end left a false "the file changed on disk since"** (ADR 1361; new in AF). The snapshot was written with the stamp from before the save, and the store was closed before the save was settled, so nothing recorded it. The store now stays open: snapshots first (ADR 1333), settings, then the saves finish into their documents, then `finish_system_end` writes the stale snapshots again with the saved stamp (at least 250 ms for it), closes clean documents and the store. `ide-doc` `a_save_finished_after_the_snapshot_leaves_no_disk_change` (main: `disk_changed` true); crash case `sigterm-mid-save`, Ctrl+S held 4 s by `IRIDIS_JOURNEY_SLOW_SAVE_MS`, more typing, `SIGTERM` (main: "the next start said the file changed on disk since"; now no warning, the file holds the saved text, the newer text is offered).
  - **Both ways out waited for the logger's lock** (ADR 1366). The budget's exit and Ctrl+C pressed again logged through the logger (its file mutex, or stderr's lock in debug builds) before `_exit`. The last word now goes on a thread of its own for at most 200 ms, through `logging::write_now` (the log file by `try_lock`, or `write(2)` to fd 2), then `_exit`; the signal thread's notes go through a thread of their own. `system_end::unix::tests::the_budget_exits_while_a_log_write_is_stuck`, a child process holding stderr's lock (main's way out: "the budget did not exit in 10 s while a log write was stuck").
  - **Ends with no signal had no time limit** (ADR 1365): the display gone, Windows' end of a session, the driver's quit. The budget's thread now starts with Iridis on every platform and is armed by whatever starts a system end (exit 1 when no signal came). Crash case `display-gone-hung-save`, the end stalled 20 s after the keep by `IRIDIS_JOURNEY_STALL_END=settle` (main: "the exit took 20.2 s after the display going away; exit status 0, expected code 1"; now 4.1 s, exit 1, the newest text offered). Clean documents now close after the snapshots, never waiting for room in the writer's queue (ADR 1363; `ide-doc` `close_without_waiting_does_not_wait_for_a_stuck_writer`).
  - **An older version's failed snapshot stopped the current one** (ADR 1362): failures are per (document, version), and a stale snapshot's failure is not the current one's. `ide-doc` `snapshot_all_retries_at_the_current_version_after_an_older_write_failed` (main: the current text never written, `snapshot_all` false).
  - **The quit guard** (ADR 1367) blanks comments and literals before matching, counts every quit on a line and `::quit` after any path but `system_end`, and allows `terminal.quit()`. `system_end::tests::the_quit_guard_sees_every_spelling` (main's matcher wrong on 6 of 7 new spellings: a URL's `//`, an alias, `<App>::quit`, a block comment, a string, `terminal.quit()`). Nothing in `ide-ui` quits another way.
- **Confirmed by reading, fixed:** kept tabs' texts (`held/`) counted as kept once queued (ADR 1364): the writer now acknowledges `Job::Keep`, `DocStore::held()` counts written and failed ones, and the system end counts only written ones (`ide-doc` `a_held_text_counts_only_once_written`).
- **Gaps covered** (passed on main too: the signal path had both): crash cases `sigint-again-mid-end` (Ctrl+C, the end stalled after the keep, Ctrl+C again 1.5 s later: exit 130 at 1.6 s, the newest text offered) and `sigterm-hung-keep` (the keep itself stalled: exit 143 at 4.1 s, nothing torn, the last snapshot written before the end offered whole).
- **Test hooks** (driver builds only, `journey.rs`): `IRIDIS_JOURNEY_STALL_END=keep|settle`, `IRIDIS_JOURNEY_SLOW_SAVE_MS`.
- **Perf** (debug driver build under Xvfb in Docker, 3 pairs alternating main and branch, 1-minute load 12–18 from other agents): `SIGTERM` to exit in `sigterm-mid-edit` (a 300 ms settings-lock wait): main 0.50, 0.50, 0.50 s; branch 0.50, 0.50, 0.50 s (the fast part 302–303 ms vs 302–319 ms). `sigterm-many-dirty` (40 snapshots, each fsynced): main 0.70, 0.70, 0.20 s (fast part 525, 577, 93 ms); branch 0.90, 0.20, 0.20 s (759, 77, 74 ms): the fsyncs follow the host's load, not the branch. An ordinary Quit in `phoenix-orphans` (7–21 owned processes): main 0.4, 0.4, 0.4 s; branch 0.4, 0.4, 0.4 s (the harness polls every 100 ms). Nothing on the keystroke path; a tick is unchanged (`tests/allocs.rs`).
- **Not done (batch AI):**
  - A Windows end of session that comes while GPUI's app state is borrowed still posts `WM_QUIT` and may end before the hooks (ADR 1300's gap); the budget cannot help there.
  - A real hung save (a stuck network mount) is reproduced only by the test hook; the founder's Windows step 3 tries the real thing.
  - Telling the driver's own quit apart from GPUI's still needs a gpui-kit hook (ADR 1334).
  - The quit guard still misses a quit through a macro or a function pointer under another name (ADR 1367).
  - `xtask` `demo::tests::a_missing_windows_target_is_added_and_a_present_one_left` failed once in four runs on a loaded host (it runs a fake `rustup` script it has just written); not touched here.
  - The Mac and Windows checks are the founder's: "Review of the system end (hardening AI)" in `docs/demo/README-macos.md` and `README-windows.md`.
- **Checks** (Linux):
  - fmt; `perf check-budgets` (51, valid); xtask tests (135; one run of four hit the flaky `demo` test above); `check-hot`; `check-private` (2,606 tracked files clean); `known-limitations` (regenerated: unchanged) and `--check`; `cargo deny check`: all pass.
  - Workspace tests without ide-ui: 1,401 passed, 0 failed, 150 ignored (main about 1,396; the 5 new `ide-doc` tests). No gated Elixir suite covers `ide-doc`, `ide-ui` or `xtask`.
  - ide-ui in Docker: clippy with and without `--features driver`: clean; tests 433 passed, 2 ignored (main 432). Journeys 19/19 (load 8–24) and crash cases 23/23 (18 + `rename-mid-edit`, `sigterm-mid-save`, `sigint-again-mid-end`, `sigterm-hung-keep`, `display-gone-hung-save`; load 9–19), each with redaction.
  - Windows xwin clippy `--all-targets` for ide-doc, ide-ui and xtask: clean. `check-macos`: clean.
- **Upstream, worth filing (not filed; GitHub is read-only here):** none new. ADR 1300's (GPUI: no hook for `WM_QUERYENDSESSION`, no quit reason in `on_app_quit`, a lost X11 connection ends the loop with a log line only) and ADR 1334's (gpui-kit: the driver's quit is indistinguishable) stand.

## 2026-12-24 — Lead: batch AI merged

- **Merge:** batch AI branched from 3fee10b; main had moved to 4126357 (batch AG), so the lead reran every check on the merged tree: workspace 1,402 passed (158 ignored), ide-ui 433 passed (2 ignored), journeys 19/19, crash cases 23/23 (AI's `rename-mid-edit`, `sigterm-mid-save`, `display-gone-hung-save`, `sigint-again-mid-end` and `sigterm-hung-keep` included), xtask 135, `check-private` 2,613 files clean, budgets 51, `check-hot`, `known-limitations --check`, `cargo deny`, `helper --check`, Windows clippy for ide-ui, ide-doc and xtask, and `check-macos` all clean. Only docs conflicted; both sides kept.

## 2026-12-24 — Hardening batch AH: after `<C-o>`'s command you type where Vim would; `<C-o>:` and `<C-o>/` come back to insert mode; a count on `R`; Replace mode's `<C-u>` is one edit (ADRs 1350–1358)

- **Hardening batch AH done on Linux** (ADRs 1350–1358), on branch `ticket/hardening-ah`, from main b7975ba. No new features (ADR 0711). It takes the seven findings of the independent review of batch AE (Vim `<C-o>` and Replace mode). "Failed on main" means the branch's new tests were run against main's `vim/engine.rs`, `vim/insert.rs`, `vim/ops.rs`, `vim/text.rs` and `editor/vim_keys.rs` with the branch's simulator, and the journey step against a driver build of the same. Expected texts were checked against Vim 9.1 run as a program under tmux (`vim -u NONE -N`; no Vim, Neovim, IdeaVim, Zed or VSCodeVim code was read or used). Every case table runs with engine and native typing, on LF and CRLF text. Per-class verdicts: `docs/testing/issue-mining/README.md` ("Batch AH verdicts").
- **Fixed (the test failed on main):**
  1. **Text went before the last character after a `<C-o>` command that ended at the line's end** (finding 1). The insert now starts after the last character where Vim's would (`D`, `dw`, `x` and `~` on the last character, `$`, `j`/`k` past a shorter line's end, and from past the end onto the last character); a charwise put after `<C-o>` leaves the caret after its text (as `gp`); from past the end `<C-o>` puts the caret on the last character for the command, as `:help i_CTRL-O` says (ADR 1350, which withdraws ADR 1322's end-of-line difference). `vim::tests::hah::a_ctrl_o_command_that_ends_at_the_line_end_starts_the_insert_after_it` (main: 100 of 132; `ia<C-o>Db<Esc>` on `wxyz` gave `ba`, `Ra<C-o>Db<Esc>` gave `b`, `yiwwi<C-o>pX` gave `abc dabXcef`); journey `vim-mode`, new step "<C-o> at the line's end, <C-o>: and <C-o>o" (main: `0iq<C-o>Dz<Esc>` left line 6 `zq`, not `qz`, in 8 of 8 runs).
  2. **`<C-o>:` and `<C-o>/` stayed in normal mode with the badge saying `(INSERT)`** (finding 2): the next text ran as commands. They come back to insert or Replace mode when the command line runs or is left (ADR 1351). `ctrl_o_then_a_command_line_returns_to_insert_mode` (main: 40 of 40; `ia<C-o>:s/d/Q/<CR>x<Esc>` deleted with `x`).
  3. **An input method's text right after `<C-o>`'s command was left out of the insert** (finding 3, new in AE): `.` repeated the wrong text and one `u` left it. The insert starts again (and takes its starting text) when the run that ran the command ends; the simulator now syncs at a run's end only where the app does (`Sim::sync_always` keeps the old way, and the test checks both agree) (ADR 1352). `text_an_input_method_commits_right_after_ctrl_o_is_part_of_the_insert` (main: 20 of 24; `ia<C-o>l`, `é`, `<Esc>j0.` put in `a`).
  4. **The badge stayed `(INSERT)` after a `<C-o>` command that starts its own insert** (`o`, `A`, `cw`, `R`), and Esc did not reach the IDE (finding 4). It ends with its Esc (ADR 1353). `a_ctrl_o_command_that_starts_its_own_insert_ends_with_its_esc` (main: the badge `(INSERT)` in normal mode); the random-keys test checks it after every key (main: 186 runs failed it).
  5. **A count on `R` was ignored** (finding 5): `3Rab<Esc>` now repeats the text replacing, as `:help R` says (ADR 1354). `a_count_on_r_repeats_the_text_replacing` (main: 32 of 36; `3Rab<Esc>` on `wxyz` gave `abyz`).
  6. **An insert that typed nothing after `<C-o>` or an arrow key emptied `".` and moved `'.`** (finding 6). It keeps both; `'.` is the last character put in, as in Vim (ADR 1355). `an_empty_insert_after_ctrl_o_keeps_the_dot_register_and_mark` (main: 28 of 40).
  7. **Replace mode's `<C-u>` after many characters overflowed the editor's 1000-step undo** (finding 7): `R`, 600 characters, `<C-u>`, Esc, `u` brought an `x` back. `<C-w>`/`<C-u>` are now one edit; a change that ends as it began leaves no undo step; edits that change nothing are not counted (ADR 1356, amends 1321). `ctrl_u_in_replace_mode_after_many_characters_is_one_edit` (main: the collapse failed; `u` left one `x` and 699 `y`).
  8. **`<C-o>` then `.` or a macro typed their keys as text** (found while fixing 4): `qaxqia<C-o>@ab<Esc>` put in `x`. Their keys run as commands, and the insert starts again after the last (ADR 1357). `ctrl_o_then_dot_or_a_macro_runs_their_keys_as_commands` (main: 20 of 20).
  9. **A jump could land inside a character** (found by the random-keys test, seed 16): after an IDE edit over a jump's place put in wider characters, normal-mode `<C-o>` handed the editor a caret inside 👍. Jumps follow edits as marks do, snap when used, and `Text::snap` floors to a char boundary first (ADR 1358). `a_jump_back_never_lands_inside_a_character` (main: failed on its first case).
- **Oracle:** `ctrl_o_commands_match_vim` holds Vim 9.1's text and caret for 110 key lists (`yiww{i,a,A,I,R}q<C-o>{command}X<Esc>` on `abc def` / `xyzw`, 22 commands) and runs them in the four ways (main: 204 of 440). None differ (`VIM_CTRL_O_DIFFERENT` is empty).
- **Simulator:** it syncs the engine at a run's end as the app does (ADR 1352), its native typing coalesces only next to the last typed text, as gpui-base's `is_adjacent` (ADR 1356), and its collapse of a change that ended as it began matches the adapter's.
- **Fuzz extension:** the random-keys test types `<C-o>` commands that end at the line's end (`D`, `dw`, `x`, `$`, `p`, `P`, `h`, `j`, `~`), `<C-o>:` and `<C-o>/` with Enter and Esc, `<C-o>o`/`<C-o>A`/`<C-o>cw`, `3Rab`, `2Rq<CR>z`, `3Rx<C-o>l<Esc>j.`, input-method commits right after `<C-o>`'s command (`ia<C-o>l⌨é`, `R<C-o>h⌨🇩`, `iq<C-o>u⌨e\u{301}`), `<C-o>.`, `<C-o>@a` and `".p` after an empty insert, and checks after every key that `(INSERT)` shows only with an insert to go back to.
- **Perf:** the `vim-mode` journey, debug driver builds of main b7975ba's engine and this branch, llvmpipe under Xvfb in `iridis-linux-run:spike`, alternating main/branch, eight pairs at 1-minute load 7.1–21.1 (other agents building; median 14 for both). The driver polls at about 96 ms, so several numbers come in steps of it. Medians (range):

  | | main b7975ba | branch |
  |---|---|---|
  | `500@a` of `jk`: a key typed during it answered | 96.0 ms (95.9–96.0) | 96.0 ms (95.1–96.2) |
  | `500@a`: the `x` typed after it landed | 489 ms (289–492) | 490 ms (289–491) |
  | `50000@a` of `jk`: a key typed during it answered | 87.0 ms (72–101) | 83.9 ms (73–119) |
  | `50000@a`: the `x` landed | 1.06 s (1.01–2.35) | 1.26 s (0.83–2.58) |
  | `20000@a` of `A!`, then Esc: Esc answered | 206 ms (172–273) | 185 ms (168–268) |
  | `20000@a` of `A!`, a click on line 16: the caret moved | 1.8 ms (0.8–402) | 101 ms (0.9–403) |
  | `300@c` of `Q6GA!<Esc>`: done | 697 ms (448–944) | 456 ms (416–1030) |

  The click and `50000@a` rows are two-valued (about 1 ms or a multiple of 200 ms; 1.0 s or 1.25 s) on both sides, so their medians fall on the split. The engine alone, in the simulator (`50000@a` of `jk` and `3000@b` of `A!<Esc>`, seven rounds each, alternating, debug build): `jk` 306 ms branch vs 339 ms main, `A!` 37 ms vs 35 ms (medians; load 10.8–14.2). The new work per key: a flag test in `ctrl_o_done`; per edit, a length compare (and on a same-length first edit, a slice compare); per jump-list entry per edit, one compare; at `<C-o>`'s restart, a line lookup.
- **Checks:**
  - fmt; `perf check-budgets` (51, valid); xtask tests (135); `check-hot`; `check-private` (2,603 files clean); `cargo deny check`; known-limitations regenerated (the items below), then `--check`.
  - Workspace tests without ide-ui: 1,393 passed, 0 failed, 150 ignored (as main). No gated Elixir suite covers ide-ui or xtask.
  - ide-ui in Docker: clippy with and without `--features driver`; tests 440 passed, 2 ignored (main 430); journeys 19/19 and redaction, crash cases 14/14 and redaction.
  - `check-macos`; Windows clippy (`cargo xwin clippy --all-targets`) for ide-ui and xtask.
- **ADRs:** 1350 (`<C-o>` at the line's end; withdraws ADR 1322's difference), 1351 (`<C-o>:` and `<C-o>/`), 1352 (the restart at a run's end; the simulator's sync), 1353 (a `<C-o>` command with its own insert), 1354 (a count on `R`), 1355 (an empty insert keeps `".` and `'.`), 1356 (Replace mode's `<C-w>`/`<C-u>` one edit; amends 1321), 1357 (`<C-o>` then `.` or a macro), 1358 (jumps). No protected files changed.
- **Outside Vim:** the `vim-mode` journey (`xtask/src/journeys/alpha.rs`: one step). No other file outside `vim/`, `editor/vim_*.rs` and docs.
- **V-01 open items after hardening AH** (Vim mode; batch AE's list, without "`<C-o>` at the end of a line" (fixed, ADR 1350), plus two found here):
  - **Not done:**
    - The `:s` preview shows matches and a count, not the replaced text. The `c` flag is ignored.
    - No search offsets (`/foo/e`), `\zs`/`\ze`/`\%V`, or back-references in patterns.
    - No `:normal`, `:g` or `:sort`. No `za`/`zc`/`zo` (only `zR`/`zM`).
    - No cursor movement inside the command line.
    - `d%` backward from an `end` leaves part of the token.
    - The block cursor does not show on an empty line, and covers only the first character of a ligature such as `|>` (VIM-10).
    - No relative line numbers (VIM-10): gpui-kit draws absolute numbers only.
    - Vim mode covers the editor only: `j`/`k` in the file tree are not Vim keys.
    - On macOS, Option types the layout's character, so `<M-j>`/`<A-j>` mappings don't fire there. There is no setting for Option as Meta (ticket: "Vim: an Option-as-Meta setting on macOS, default off").
    - With a Windows or Linux input method on, normal-mode keys can still open its composition window; what it commits is taken as keys (VIM-09; GPUI has no way to turn the input method off per mode).
    - On the command line an input method's composition is not drawn, and on macOS Enter during it runs the command.
    - A `ctrl-alt-<key>` binding in keymap.txt is matched before Vim or the terminal sees an AltGr character on Windows.
    - A macro replay puts in the recorded insert text as it was; in another indentation it is not re-indented.
    - `:s` with `\<`/`\>` uses `regex`'s word edges, so `?` and `!` names don't match at a word end there (searches and `*` do).
    - A macro or mapping that needs more than 200,000 steps for one batch of keys is stopped with a message, even one that would end later.
    - An IDE edit that lands exactly at the cursor while typing (not before or after it) counts as typed, so `.` repeats it.
    - An IDE edit between slices of a long run is not held; the run goes on against the edited text.
    - The caret moved between slices of a long run by something that is not a click (a language server's answer to an earlier `gd`, the debugger stopping in this file) is where the next slice goes on.
    - An IDE action in a macro or mapping (keymap.txt `nmap Q input::MoveDown`, `]d`) runs after the keys that follow it in the same frame, so `Q6GA!` appends where `6G` went and can now and then put a `!` on another line.
    - After an arrow key or `<C-o>` in Replace mode, `.` replaces as `R` does; Vim's puts the text in.
    - In insert mode a click does not start a new undo step or `.` record (Vim's `i_<LeftMouse>` does), and during `<C-o>`'s command from Replace mode the status bar shows `(INSERT)`.
    - `<C-o>.` repeats the text typed before `<C-o>`; Vim's repeats the change before the insert.
    - After a change that ends as it began (text typed and all taken back), `u` takes back the change before it, where Vim's first `u` takes back the empty change; `<C-r>` right after can bring back its first step.
- **Not done (batch AH):**
  - The Mac and Windows checks are the founder's ("Vim Ctrl-o (hardening AH)" in `docs/demo/README-macos.md` and `README-windows.md`): the driver's `type` is a keystroke, not an input method's commit, so no journey covers finding 3.
  - The two Vim differences above are listed, not changed: neither loses text.
  - Upstream issues worth filing (not filed; GitHub is read-only here): gpui-base's undo manager has no call to drop a redo step or to record an empty one, which a change that comes to nothing would need to match Vim's `u` (ADR 1356).

## 2026-12-24 — Lead: batch AH merged

- **Merge:** batch AH branched from b7975ba; main had moved to b69f099 (batches AF, AG and AI), so the lead reran every check on the merged tree: workspace 1,402 passed (158 ignored), ide-ui 443 passed (2 ignored), journeys 19/19, crash cases 23/23, xtask 135, `check-private` 2,623 files clean, budgets 51, `check-hot`, `known-limitations --check`, `cargo deny`, `helper --check`, Windows clippy for ide-ui and xtask, and `check-macos` all clean. Only docs conflicted; both sides kept.

## 2026-12-24 — Lead: the flaky xtask test was "Text file busy"

- **Cause:** `demo::tests::a_missing_windows_target_is_added_and_a_present_one_left` (reported flaky by batches AE and AI) writes a fake `rustup` script and runs it at once. While another test thread forks, the child holds the script's write handle until it execs, and the exec fails with `ETXTBSY`. On main the lead's binary failed 6 of 150 serial runs, each with "could not start …/rustup: Text file busy (os error 26)". `check_macos::tests::stubs_write_empty_outputs_and_read_nothing` writes and runs stubs the same way.
- **Fix (tests only):** both tests retry a start that failed with `ETXTBSY` (up to 50 × 20 ms; the fake rustup's log is cleared before a retry so a `list` that ran is not counted twice), and both use a folder per process so two `cargo test` runs on one target folder never share it. 200 serial runs after the fix: 0 failures. xtask tests 135, clippy (Linux and Windows) clean, `check-private` clean.
- **Lead's own slip:** one stress run started the test binary without `CARGO_TARGET_DIR`, so its scratch folders went into the repo's own `target/` (two `xtask-test-*` folders, deleted at once), and the lead's `cargo xtask known-limitations` runs during merges had been rebuilding `target/debug/xtask`. Every lead cargo command now sets `CARGO_TARGET_DIR`, and the agents' shared brief says so for `cargo xtask` too.

## 2026-12-24 — Hardening batch AK: review of batch AI, a save that ends after its file moved, the Windows exit at once, the slow-save hook (ADRs 1380–1384)

- **Hardening batch AK done on Linux** (ADRs 1380–1384), on branch `ticket/hardening-ak` from main e655727. No new features (ADR 0711). An independent read-only review of batch AI found nothing serious AI introduced, but four defects; each was verified first. "Failed on main" means main's driver build (e655727) run by this branch's crash cases (and, for the in-app move during a save, main's build with only this branch's test hook), main's `ide-doc` with only this branch's new tests, or main's code under the new unit test. Verdicts: `docs/testing/issue-mining/README.md` ("Batch AK verdicts").
- **Fixed (the test failed on main):**
  - **A save that ended after its file moved put the document back on the old path** (ADRs 1380, 1382; older code). `finish_save` took any save's path, as for a Save As. Ctrl+S, then a rename (Rename…, a module move, `git mv`) before the result arrived: the document went back to `a.ex` while the tab showed `b.ex`, the snapshot named `a.ex` (after a crash the next start offered text for a deleted file and Restore made it again), and the next save wrote `a.ex`. When the move landed inside the write, after the conflict check, the rename made `a.ex` again next to `b.ex`. Now only a Save As moves a document; any other save that ends after a move records nothing and returns `Finished::Moved`, the same save to where the file is: no write when the move took the bytes (the document's own last write is recognised at the new path, ADR 1382), otherwise the saved text is written there and the stray at the old name removed if it is still exactly what the save wrote. A save that failed because the file moved first is made at the new path without a question about the old name, and a rename the watcher reported during the save (put off until it ends, ADR 1252) is followed before the save is finished. `ide-doc` `a_save_finished_after_its_file_moved_keeps_the_new_path` (main: "doc path after finish_save: Some(…/a.ex)") and `a_save_written_after_its_file_moved_leaves_no_stray_file` (main: the same, `a.ex` made again), plus three more (`a_save_that_ran_after_its_file_moved_is_made_where_the_file_is`, `a_save_as_still_moves_the_document`, `a_file_made_at_the_old_path_since_is_not_removed`). New crash case `rename-mid-save`: Ctrl+S held 7 s inside its write, Rename… during it (on disk 1.5 s after Ctrl+S). Main: "the save asked a question or never ended (dirty true); the renamed file lacks the saved text; the next start offered unsaved text for a saved file". Main with only the new hook: the tab stayed at `money.ex`, made again with the saved text, next to `money_renamed.ex` with the old text. Now: the tab is clean at the new name, the renamed file has the saved text, no file at the old name, nothing asked, nothing offered at the next start.
  - **The slow-save hook never put a save in flight the system end had to wait for** (ADR 1383). It slept before the save took its lock, so the settle wrote the file itself at once. `IRIDIS_JOURNEY_SLOW_SAVE_MS` now holds the save inside its write (`ide-write`'s before-rename hook; ide-ui's `driver` feature enables `ide-write/fault-inject`, driver builds only), with the lock taken, and the settle logs its wait. Crash case `sigterm-mid-save` now requires the end to wait for the save mid-write. Main: "the save was never held inside its write; the end settled no save in flight; the held save never finished its write", `SIGTERM` to exit 0.20–0.30 s. Now the end waits 1.8–2.2 s for the save, exits 0 within the budget, the file holds the saved text, and the next start offers the newer text with no "changed on disk" warning.
  - **The quit guard missed byte and C raw strings** (ADR 1384; test-only). `br"\"` was read as an ordinary string, so the code after it was hidden. `system_end::tests::the_quit_guard_sees_every_spelling` (main's stripper blanked `cx.quit()` after `br"\"`, `br#"x\"#` and `cr"\"`).
- **Windows, plausible by Microsoft's documentation, fixed** (ADR 1381): the budget's exit at once was `std::process::exit` (`ExitProcess`), which runs every DLL's process-detach under the loader lock after ending the other threads and can deadlock on a lock a killed thread held (the stuck UI thread inside a driver call, exactly when the budget fires). It is now `TerminateProcess(GetCurrentProcess(), code)` through `windows-sys` 0.61.2, already in the tree through ide-proc (`Cargo.lock` gains only the edge). Founder steps: "Review of the system end (hardening AK)" in `docs/demo/README-windows.md`.
- **Perf** (debug driver build under Xvfb in Docker, 3 pairs alternating main and branch, 1-minute load 16–24 from other agents): `SIGTERM` to exit in `sigterm-mid-edit`: main 0.50, 0.60, 0.50 s; branch 0.50, 0.50, 0.61 s. An ordinary Quit in `phoenix-orphans` (16–20 owned processes): main 0.4, 0.5, 0.4 s; branch 0.4, 0.5, 0.5 s (the harness polls every 100 ms). `sigterm-mid-save`: main 0.30, 0.30, 0.20 s (its end waited for nothing); branch 2.30 s each, the end waiting 2.07–2.18 s for the 2.5 s save still in its write (by design: the case holds the save). Nothing on the keystroke path; a save that did not follow a move costs the same (the new check runs only when the last write's path differs).
- **Not done (batch AK):**
  - A follow-up save that itself meets a second move is not chased again (the settle tries twice; Ctrl+S reports a failure under the current name).
  - A stray at the old name that cannot be removed (permissions) is only logged ("save: could not remove …").
  - With a rename put off by a save, the tab's breadcrumb kept the old path in one screenshot until the next refresh; not investigated here (move_tab's, older than this batch).
  - The Windows exit and the Mac's FSEvents renames are the founder's to check: "Review of the system end (hardening AK)" in `docs/demo/README-windows.md` and `README-macos.md`.
  - ADR 1300's and 1334's gaps (Windows end of session while GPUI's state is borrowed; the driver's own quit) stand.
- **Checks** (Linux):
  - fmt; `perf check-budgets` (51, valid); xtask tests (135); `check-hot`; `check-private` (tracked files clean); `known-limitations` (regenerated: unchanged) and `--check`; `cargo deny check`: all pass.
  - Workspace tests without ide-ui: 1,407 passed, 0 failed, 158 ignored (main about 1,402; the 5 new `ide-doc` tests). No gated Elixir suite covers `ide-doc`, `ide-write`, `ide-ui` or `xtask`.
  - ide-ui in Docker: clippy with and without `--features driver`: clean; tests 443 passed, 2 ignored (the new quit-guard spellings are in an existing test). Journeys 19/19 (load 10–14) and crash cases 24/24 (23 + `rename-mid-save`; load 7–16), each with redaction.
  - Windows xwin clippy `--all-targets` for ide-doc, ide-write, ide-ui and xtask: clean. `check-macos`: clean.
- **Upstream, worth filing (not filed; GitHub is read-only here):** none new. ADR 1300's and 1334's stand.

## 2026-12-24 — Lead: batch AK merged

- **Merge:** batch AK branched from e655727, the main it merged into; the merged tree equals the branch, so its checks stand (workspace 1,407 passed, ide-ui 443, journeys 19/19, crash cases 24/24 with `rename-mid-save`, Windows clippy for ide-doc, ide-write, ide-ui and xtask, and `check-macos` clean). `windows-sys` 0.61.2 (`Win32_System_Threading`) is a new direct dependency of ide-ui on Windows only, already in the tree through ide-proc; ide-ui's `driver` feature now enables `ide-write/fault-inject` (driver builds only, never a demo or release build).
- **Needs the founder's Windows:** ADR 1381's `TerminateProcess` exit has only been type-checked; README-windows.md's "Review of the system end (hardening AK)" steps are its first real test.

## 2026-12-24 — Hardening batch AJ: the review of batch AG (the debugger holding test processes) (ADRs 1370, 1371)

- **Hardening batch AJ done on Linux** (ADRs 1370, 1371), on branch `ticket/hardening-aj` from main 4126357. No new features (ADR 0711). Both findings of the independent read-only review of batch AG (OTP 29.2 `+D`, ExUnit's table faked as the rules lab does) were verified first. "Failed on main" means main's `iridis_dbg.beam` in a test binary built from this branch (the tests and the lab only added). Verdicts: `docs/testing/issue-mining/README.md` ("Batch AJ verdicts").
- **Fixed (the test failed on main):**
  - **AJ-1, a test held in the middle of loading a module deadlocked the debug session** (ADR 1370, amending 1313 and 1340; there before AG, AG made it likelier; it was AG's recorded residual risk). On OTP 26+ the code server keeps a module's loading slot for the process that asked for its object code until its `load_ok`; a test suspended in between kept it, and the agent's own `code:ensure_loaded/1` for a breakpoint or a step into that module waited behind it for good. Now a module's first load runs in a loader process; while the agent waits it resumes the held tests whose stack is in `code`, `code_server` or `error_handler` (held again after the message), and after 1 s it answers `not_loaded` (a `notice` log line; the tick tries again, waiting 100 ms for the same loader). Also before `iridis_dbg_step:allowed/3` in a step into, which read the module's `.beam` path with `code:ensure_loaded/1` too. Gated `ide-runtime/tests/debug_rules_elixir.rs`:
    - `a_test_held_while_it_loads_a_module_does_not_block_the_agent` (a call paused; a fake test starts the first load of `Rules.Lazy` while the code server is held back, which goes on once the agent has suspended the test; a breakpoint in `Rules.Lazy`: now verified in 14–27 ms, the test held again, and running once the call continues; main: the breakpoint and the continue timed out (5 s each), the agent stuck in `code_server:call/1 ← code:ensure_loaded/1 ← iridis_dbg_compile:module_file/1 ← iridis_dbg_compile:module_code/1 ← iridis_dbg_compile:instrument/2 ← iridis_dbg:instrument/2 ← iridis_dbg:set_bp/5`, the test still `suspended`);
    - `a_load_that_cannot_finish_does_not_block_the_agent` (a process that is not a test, suspended by the lab in the same place; now `unverified`, `not_loaded` in 1.0 s, DEBUG_INFO still answered, and once it is resumed the tick arms the breakpoint and it stops; main: the breakpoint timed out);
    - each 20 times in a row: 20 of 20.
    - Audit of the agent's other waits (ADR 1370's research): `code:load_binary/3` takes the same slot only for a module already loaded (no client holds it across its own run); `code:which/1`, `root_dir`, `lib_dir`, `where_is_file`, `get_object_code`, `is_loaded` (ETS) and `soft_purge` are answered by the code server itself, and a soft purge's checks run on suspended processes too (measured: `check_process_code` on a suspended process answered in 0 ms); logging, rendering, evaluation, the guard and the restorer are not test processes or are waited for with deadlines.
  - **AJ-2, with another process paused, a test stepping over its own line was held too, so the step never reached its line** (ADR 1371, amending 1340; a regression from AG). A stepping test next to another stop is now held only while it waits: status `waiting`, not in `erts_internal:breakpoint/4` (just resumed), `timer:sleep/1` or `'Elixir.Process':sleep/1`. It is looked at every 10 ms while it runs and every 100 ms while held; a held one whose message queue length or current function changed (an answer reached it) runs again. Tests that do not step are held as before.
    - Gated `debug_rules_elixir.rs::a_test_stepping_while_another_process_is_paused_reaches_its_lines` (a call paused; a fake test stopped at its own breakpoint steps over a match, a computing line and `Process.sleep(30)`, 20 rounds a run: every step reached its line within 3 s, 3 runs (180 steps); main: 60 of 60 steps stayed `suspended`).
    - Gated `ide-debug/tests/test_run_elixir.rs::a_test_stepping_while_a_task_is_paused_runs_its_lines` (Phoenix fixture, test file `tests/support/step_call_test.exs`: a `Task.async` fun stopped at its breakpoint; the test steps over `Process.sleep(50)` in 60–81 ms and a busy line in 20 ms, then over `Task.await(task)` while the task stays paused 5.5 s, and passes; main: "no stop at line 41 within 3s", the first step).
    - Repeated, `IRIDIS_REPEAT=20` (the step tests now run their scenario that many times in one fixture): this test and ADR 1340's three (`a_test_stepping_into_a_genserver_call_waits_while_the_server_is_paused`, `…_over_…`, `a_step_in_the_sender_keeps_the_test_held`): 20 of 20 each (load 1.5–8).
- **Immune or covered:** none; both reproduced.
- **DBG-08 open items after hardening AJ** (ADRs 1313, 1340, 1370, 1371):
  - **Open:**
    - While a debug test run is paused, or a step from a pause runs (for up to 2 s), the test's own process (and `setup_all`'s) waits, written timeouts and `refute_receive` included, also while the test itself steps over or into a call to the paused process; a stepping test runs its own lines and sleeps, and while it waits on a process that is not paused it runs again when the answer reaches it (up to 100 ms later). Processes the test started do not wait: a task's `Task.await`, or a `GenServer.call` made from another process, still times out. A step that runs longer than 2 s releases the test until the next stop. Where ExUnit's process table is missing (a future Elixir), the default `assert_receive` wait is 5 minutes instead.
    - A breakpoint in a module whose first load cannot finish within 1 s (its `@on_load` is paused, or a process suspended by someone else holds the load) shows "not loaded yet" until the tick arms it.
    - There is no Debug for the whole suite or an umbrella.
- **Not done (batch AJ):**
  - Residual risks, not reproduced (ADR 1370): a compiler pass or Elixir module that the agent's own compile, or a failed condition's message (`Exception`), loads on demand at the moment a held test loads the same module for the first time. In a test run Mix has compiled the test files, so the compiler and Elixir's parser are loaded.
  - A stepping test that waits on a process that is not paused has its own timeout frozen until a message reaches it, as a test that is not stepping has (ADR 1313).
  - Holding processes the test spawned (unchanged from AD).
- **Perf** (OTP 29.2, release, paired and alternating A B B A × 3, A = main's `iridis_dbg.beam` and B = this branch's in test binaries built from the same tree):
  - `debug.instrument` (gated `debug_instrument_budget_on_phoenix`, 11 modules × 5): main p50 9.42 / 9.84 / 9.83 / 9.47 / 9.24 / 9.70 ms, p95 49.22 / 49.00 / 48.96 / 46.61 / 46.04 / 46.72 ms; branch p50 9.46 / 9.97 / 9.93 / 9.36 / 9.23 / 9.32 ms, p95 50.55 / 49.73 / 50.95 / 47.14 / 47.04 / 47.18 ms (load 4.8–6.8). Unchanged (medians p50 9.59 / 9.41 ms, p95 47.84 / 48.46 ms); the Phoenix modules are loaded, so the first-load path costs one `erlang:module_loaded/1`. Budget p95 ≤ 100 ms.
  - Debug test run on phoenix with two stops (`breakpoints_in_the_test_body_and_the_controller_stop`, 3 runs a round), p50: main 590 / 658 / 638 / 586 / 598 / 766 ms, branch 598 / 2,485 / 638 / 598 / 683 / 589 ms; start to first stop p50, main 535–701 ms, branch 537–625 ms and 2,050 ms (load 5.1–11.5). The one slow branch round (2.5 s, its plain runs in the same process 522 ms) did not come back: three more pairs at load 4.2–5.7 gave branch 584 / 602 / 603 ms and main 598 / 603 / 603 ms (first stop 531–547 / 540–550 ms), and six more branch runs with the first-load give-up logged at `warning` gave 583–658 ms with no give-up logged (load 7.6–10.5). Unchanged otherwise.
  - Stepping next to another stop costs one `process_info/2` per stepping test every 10 ms while it runs, every 100 ms while it is held; nothing when no other process is paused.
- **Checks** (Linux):
  - fmt; `perf check-budgets` (51, valid); xtask tests (135); `check-hot`; `check-private` (2,607 files clean); `known-limitations` (regenerated: DBG-08's first item, and the first load that cannot finish) and `--check`; `cargo deny check`; `helper --check` (OTP 27 `erlc`; `iridis_dbg.erl` also builds warning-free with OTP 28's and 29's `-Wall`): all pass. Clippy `-D warnings` for ide-debug, ide-exunit and ide-runtime, all targets: clean.
  - Workspace tests without ide-ui: 1,397 passed, 0 failed, 162 ignored (main 1,397 and 158; the four new gated tests are ignored by default).
  - Gated suites (release, `HEX_OFFLINE=1`), OTP 29.2 / Elixir 1.20.5: ide-runtime `debug_rules_elixir` 12 (3 new), `debug_elixir` 3, `helper_elixir` 13, `live_elixir` 4, `macro_elixir` 5, `reload_elixir` 1, `phase_e` 8; ide-debug `session_elixir` 4, `stepping_elixir` 1, `values_elixir` 4, `beam_elixir` 2, `lines_elixir` 2, `running_app_elixir` 3, `test_run_elixir` 10 (1 new); ide-exunit `elixir` 7, `phase_d` 8, `truth` 4: all pass (load 3.7–17.5). OTP 28.5 (Elixir 1.20.5) and 27.3 (Elixir 1.19.7): `helper_elixir` 13, ide-exunit `elixir` 7, `phase_d` 8, `truth` 4 each; the debugger suites return early below OTP 29, as designed.
  - ide-ui in Docker: clippy with and without `--features driver`: clean; tests 432 passed, 2 ignored (main 432). Journeys 19/19 and crash cases 18/18, each with redaction.
  - Windows: `cargo xwin clippy --target x86_64-pc-windows-msvc -p ide-debug -p ide-runtime -p ide-exunit --all-targets -- -D warnings` in Docker: clean. macOS: `cargo xtask check-macos`: clean.
- **Founder checks:** none platform-specific (the engine is OTP code; the changed Rust is tests). The DBG-08 text in both demo READMEs now says stepping over the test's own lines works while another process, such as a task it started, is paused.
- **Upstream, worth filing (not filed; GitHub is read-only here):** none new. The code server's per-module loading slot is held by a client across its own run (documented OTP behaviour, not a bug); AD's ExUnit item (no test pid in the formatter's events) still stands.

## 2026-12-24 — Lead: batch AJ merged

- **Merge:** batch AJ branched from 4126357; main had moved to 3e7996d (batches AI, AH and AK, and the xtask flake fix), so the lead reran every check on the merged tree: workspace 1,407 passed (162 ignored), ide-ui 443 passed (2 ignored), journeys 19/19, crash cases 24/24, xtask 135, `check-private` 2,630 files clean, budgets 51, `check-hot`, `known-limitations --check`, `cargo deny`, `helper --check` (OTP 27), Windows clippy for ide-ui, ide-debug, ide-exunit and ide-runtime, and `check-macos` all clean. Only docs conflicted; both sides kept. None of the batches merged since touched debugger, helper or test-runner code, so AJ's gated Elixir suites (OTP 27, 28, 29) stand.

## 2026-12-24 — Hardening batch AL: `.` of `R` stays on its line; `u` after a change that came back to its start; `<C-o>` with a multi-line put, a long macro, a nested `<C-o>`, another tab; marks after a counted insert (ADRs 1390–1396)

- **Hardening batch AL done on Linux** (ADRs 1390–1396), on branch `ticket/hardening-al`, from main e655727. No new features (ADR 0711). It takes the seven findings of the independent review of batch AH (Vim `<C-o>`, a counted `R`, the undo collapse). "Failed on main" means the branch's new tests were run against main's `vim/engine.rs`, `vim/insert.rs`, `vim/ops.rs`, `vim/text.rs`, `vim/textobj.rs` and `editor/vim_keys.rs` with the branch's simulator (its collapse with one pass, as main's), and the journey step against a driver build of the same. Expected texts were checked against Vim 9.1 run as a program under tmux (`vim -u NONE -N`, one key at a time: typed ahead, Vim puts `'.` elsewhere; no Vim, Neovim, IdeaVim, Zed or VSCodeVim code was read or used). Every case table runs with engine and native typing, on LF and CRLF text. Per-class verdicts: `docs/testing/issue-mining/README.md` ("Batch AL verdicts"). Tests are in `crates/ide-ui/src/vim/tests/hal.rs`.
- **Fixed (the test failed on main):**
  1. **`.` of an `R` on a shorter line replaced the line break and the next line** (finding 1). The replay stops at the line's end and appends past it, as `:help R` says (ADR 1390). `dot_of_r_on_a_shorter_line_keeps_the_line_break_and_the_next_line` (main: 28 of 32; `Rabcd<Esc>j0.` on `wxyzw\nqr\nst` gave `abcdw\nabc¦dt`); property test `dot_of_any_replace_changes_only_its_own_line` (60 seeds of random lines, keys and targets; main: 52 runs failed); journey `vim-mode`, new step "<C-o> then a long macro, and . of R on a shorter line" (main: 4 of 4 runs, line 4 became `abcdefgh import SampleBank.Macros, …`: line 5 and its line break gone).
  2. **`u` after a change that came back to its start brought back text typed and deleted** (finding 2): the collapse stopped at the first undo that gave the text before. The engine counts the change's returns to that text (comparing only the span its edits covered), and the collapse goes past them to the change's start, then redoes back to the last it met (ADR 1391). `u_after_a_change_never_brings_back_text_it_typed_and_deleted` (main: 26 failed; `iz<Esc>ia<BS>b<BS><Esc>u` on `abc` gave `¦azabc`). The `<C-r>` ghost (redo right after such a change) is not reachable to fix: gpui-base has no call to drop a redo step, so it stays a listed difference.
  3. **A multi-line charwise put after `<C-o>` started the insert after the text** (finding 3; `P` too): it starts at the text's start, where `p` leaves the caret (ADR 1392, amends 1350). `a_multi_line_put_after_ctrl_o_starts_the_insert_before_it` (main: 32 of 40; `vjy$a<C-o>pZ<Esc>` gave `abcabc\nd¦Z\ndef`).
  4. **`<C-o>` then a counted macro took quadratic time** (finding 4): each key looked through the queue for `<C-o>`'s end marker. The markers are counted in frames, one per marker queued (ADR 1393). `ctrl_o_then_a_long_macro_takes_as_long_as_the_macro` (bound: `plain × 4 + 2 s`; main: `i<C-o>2000@a` of a 50-key macro 54.8 s against `2000@a` 0.31 s, debug build, load about 11); the journey times it (below).
  5. **`'.` and `'^` after a counted insert or `R` were past the copies** (finding 5): the engine's own edits now move marks when they are made, not again at the editor's report (unless an engine undo or redo came first in the run), and `'.` after a counted insert is the last copy's start, as Vim's (ADR 1394). `marks_after_a_counted_insert_or_r_are_where_vim_puts_them` (main: 80 failed).
  6. **`<C-o>@a` of a macro that uses `<C-o>` lost keys** (finding 6): the inner `<C-o>` took the outer macro's marker for its own end (`QxaZbcd` for Vim's `Qxa¦Zybcd`), and after a macro with an insert of its own the outer insert did not start again. Each `<C-o>` keeps the frame depth it began at, folded into finding 4's counter (ADR 1393, amends 1357). `ctrl_o_then_a_macro_with_inserts_of_its_own_comes_back_to_the_insert` (main: 14 failed).
  7. **`<C-o>:e` or `<C-o>gd` opening another tab reset the engine to normal mode** (finding 7): text typed next ran as commands. The insert goes on in the new tab at once (badge, caret and keys), in Insert or Replace mode, and the old tab's `'^` is where its insert stopped, as in Vim 9.1 with `:set hidden` (ADR 1395). Found while fixing it: a mapped IDE action (`gd`) never ended `<C-o>`, so even in the same tab it stayed in normal mode under `(INSERT)`. `ctrl_o_then_a_command_that_opens_another_tab_goes_on_inserting_there` (main: `Z<Esc>` in the new tab gave `¦xyz\nwv`, not `¦Zxyz\nwv`). The journey has no second tab step; the founder's steps cover it on macOS and Windows.
  8. **Two panics found by the random-keys test** once batch AL's keys moved its sequences (both from before): `2Rab<CR><Esc>` at the text's end made an edit whose end came before its start, and `ae`/`ie` sliced inside a wide character after `d` (`d🇩`) (ADR 1396). `a_counted_r_ending_in_a_line_break_at_the_end_of_the_text` (main: 12 of 12 panicked); `a_keyword_block_next_to_a_wide_character_never_panics` (main: panicked).
- **Oracle:** `hah::ctrl_o_commands_match_vim` gains 30 Vim 9.1 results (`vjyw{i,a,A,I,R}q<C-o>{p,P,gp,gP,2p,2P}X<Esc>`), 140 key lists in all, run in the four ways (main: 32 of 560 failed). None differ (`VIM_CTRL_O_DIFFERENT` is empty).
- **Fuzz extension:** the random-keys test types `Rab<Esc>j0.`, `2Rab<CR><Esc>.`, `2Rab<CR><Esc>j.`, `ia<BS>b<BS><Esc>u`, `Rx<BS>y<BS><Esc>u`, `vjy$a<C-o>pZ<Esc>`, `vjyi<C-o>P`, macros with `<C-o>` and with inserts (`qaix<C-o>ly<Esc>q`, `iQ<C-o>@aZ<Esc>`, `RQ<C-o>2@a`), `` 3iab<Esc>`. ``, `` 3Rab<Esc>`^ `` and `i<C-o>gd`, and checks after every key that the `<C-o>` frames match the end markers queued.
- **Simulator:** its collapse mirrors the adapter's passes, it reports edits for the buffer they were made in, and `Sim::switch_to` switches tabs as the adapter's `vim_switch` and `vim_resume_after_switch` do.
- **Perf:** the `vim-mode` journey, debug driver builds of main e655727's engine and this branch, llvmpipe under Xvfb in `iridis-linux-run:spike`, alternating main/branch, four pairs; 1-minute load at each run's start 4.1, 7.6, 4.8, 5.2 (main) and 11.1, 7.8, 2.5, 5.9 (branch), up to 17.6 after the last (other agents building). The driver polls at about 96 ms. Medians (range):

  | | main e655727 | branch |
  |---|---|---|
  | `<C-o>20000@a` of `jk` (40,000 keys): insert mode again | 11.1 s (9.91–12.95) | 1.09 s (0.88–2.14) |
  | `20000@a` of `jk` then `x`, alone: the `x` landed | 0.98 s (0.75–1.69) | 1.17 s (0.75–2.11) |
  | `500@a` of `jk`: a key typed during it answered | 96.1 ms (96.0–96.3) | 95.9 ms (80.1–96.1) |
  | `500@a`: the `x` typed after it landed | 491 ms (489–492) | 474 ms (290–490) |
  | `50000@a` of `jk`: a key typed during it answered | 73.7 ms (72.4–91.6) | 89.8 ms (73.4–91.9) |
  | `50000@a`: the `x` landed | 1.02 s (1.02–1.28) | 0.94 s (0.84–2.35) |
  | `20000@a` of `A!`, then Esc: Esc answered | 183 ms (165–202) | 184 ms (170–256) |
  | `20000@a` of `A!`, a click on line 16: the caret moved | 102 ms (0.9–203) | 1.8 ms (0.9–204) |

  The branch's `<C-o>20000@a` takes as long as `20000@a` alone; main's took ten times as long. The click row is two-valued (about 1 ms or 200 ms) on both sides, so its medians fall on the split. In the simulator (debug test build, three rounds, load about 8): `20000@a` of `jk` 127–130 ms alone against 141–143 ms after `<C-o>`. The new work per key: a frame-count compare (it replaces the queue scan), and while a change is open a compare of the span its edits covered (most keys: a length compare); per engine edit, its marks moved once instead of twice.
- **Checks:**
  - fmt; `perf check-budgets` (51, valid); xtask tests (135; no new xtask unit tests); `check-hot`; `check-private` (2,631 files clean); `cargo deny check`; known-limitations regenerated (the two new V-01 items), then `--check`.
  - Workspace tests without ide-ui, in Docker: 1,401 passed, 1 failed, 158 ignored. The failure is `ide-proc`'s `pty_program_crashing_ends_promptly_with_clean_signal_state` (it checks that a terminal program starts with no signals blocked or ignored); it fails in the container five times out of five and passes on the host, with all of `ide-proc` (24 passed, 3 ignored in `tests/unix.rs`). This batch does not touch `ide-proc`. No gated Elixir suite covers ide-ui or xtask.
  - ide-ui in Docker: clippy with and without `--features driver`; tests 453 passed, 2 ignored (main 443); journeys 19/19 and redaction, crash cases 23/23 and redaction.
  - `check-macos`; Windows clippy (`cargo xwin clippy --all-targets -- -D warnings`) for ide-ui and xtask.
- **ADRs:** 1390 (`.` of `R` stops at the line's end), 1391 (the undo collapse goes back to the change's start), 1392 (a multi-line put after `<C-o>`; amends 1350), 1393 (`<C-o>`'s frames: a long macro, a nested `<C-o>`, a macro's own insert; amends 1357), 1394 (marks after a counted insert or `R`), 1395 (a `<C-o>` command that opens another tab; a mapped action ends `<C-o>`), 1396 (two panics found by the random keys). No protected files changed.
- **Outside Vim:** the `vim-mode` journey (`xtask/src/journeys/alpha.rs`: one step). No other file outside `vim/`, `editor/vim_*.rs` and docs.
- **V-01 open items after hardening AL** (batch AH's list, plus two found here):
  - **Not done:**
    - The `:s` preview shows matches and a count, not the replaced text. The `c` flag is ignored.
    - No search offsets (`/foo/e`), `\zs`/`\ze`/`\%V`, or back-references in patterns.
    - No `:normal`, `:g` or `:sort`. No `za`/`zc`/`zo` (only `zR`/`zM`).
    - No cursor movement inside the command line.
    - `d%` backward from an `end` leaves part of the token.
    - The block cursor does not show on an empty line, and covers only the first character of a ligature such as `|>` (VIM-10).
    - No relative line numbers (VIM-10): gpui-kit draws absolute numbers only.
    - Vim mode covers the editor only: `j`/`k` in the file tree are not Vim keys.
    - On macOS, Option types the layout's character, so `<M-j>`/`<A-j>` mappings don't fire there. There is no setting for Option as Meta (ticket: "Vim: an Option-as-Meta setting on macOS, default off").
    - With a Windows or Linux input method on, normal-mode keys can still open its composition window; what it commits is taken as keys (VIM-09; GPUI has no way to turn the input method off per mode).
    - On the command line an input method's composition is not drawn, and on macOS Enter during it runs the command.
    - A `ctrl-alt-<key>` binding in keymap.txt is matched before Vim or the terminal sees an AltGr character on Windows.
    - A macro replay puts in the recorded insert text as it was; in another indentation it is not re-indented.
    - `:s` with `\<`/`\>` uses `regex`'s word edges, so `?` and `!` names don't match at a word end there (searches and `*` do).
    - A macro or mapping that needs more than 200,000 steps for one batch of keys is stopped with a message, even one that would end later.
    - An IDE edit that lands exactly at the cursor while typing (not before or after it) counts as typed, so `.` repeats it.
    - An IDE edit between slices of a long run is not held; the run goes on against the edited text.
    - The caret moved between slices of a long run by something that is not a click (a language server's answer to an earlier `gd`, the debugger stopping in this file) is where the next slice goes on.
    - An IDE action in a macro or mapping (keymap.txt `nmap Q input::MoveDown`, `]d`) runs after the keys that follow it in the same frame, so `Q6GA!` appends where `6G` went and can now and then put a `!` on another line.
    - After an arrow key or `<C-o>` in Replace mode, `.` replaces as `R` does; Vim's puts the text in.
    - In insert mode a click does not start a new undo step or `.` record (Vim's `i_<LeftMouse>` does), and during `<C-o>`'s command from Replace mode the status bar shows `(INSERT)`.
    - `<C-o>.` repeats the text typed before `<C-o>`; Vim's repeats the change before the insert.
    - After a change that ends as it began (text typed and all taken back), `u` takes back the change before it, where Vim's first `u` takes back the empty change; `<C-r>` right after can bring back its first step.
    - After a counted insert of text with characters of more than one byte (`2iaé`), `'.` can be one character from Vim's.
    - When the language server answers `<C-o>gd` only after the next key, the tab it opens is in normal mode.
- **Not done (batch AL):**
  - The Mac and Windows checks are the founder's ("Vim Ctrl-o (hardening AL)" in `docs/demo/README-macos.md` and `README-windows.md`): no journey opens a second tab from `<C-o>`.
  - The differences above are listed, not changed: none loses text.
  - Upstream issues worth filing (not filed; GitHub is read-only here): gpui-base's undo manager has no call to drop a redo step or to record an empty one (ADRs 1356, 1391), nor a public count of its steps, which would let the collapse undo exactly the change's steps.

## 2026-12-24 — Lead: batch AL merged

- **Merge:** batch AL branched from e655727; main had moved to 1a7ee34 (batches AK and AJ), so the lead reran every check on the merged tree: workspace 1,407 passed (162 ignored; on the host — AL's one Docker-only `ide-proc` failure, `pty_program_crashing_ends_promptly_with_clean_signal_state`, does not occur there), ide-ui 453 passed (2 ignored), journeys 19/19, crash cases 24/24, xtask 135, `check-private` 2,638 files clean, budgets 51, `check-hot`, `known-limitations --check`, `cargo deny`, `helper --check`, Windows clippy for ide-ui and xtask, and `check-macos` all clean. Only docs conflicted; both sides kept.

## 2026-12-24 — Hardening batch AM: review of batch AK, the file a save leaves at the old name (ADRs 1400–1404)

- **Hardening batch AM done on Linux** (ADRs 1400–1404), on branch `ticket/hardening-am` from main 3e7996d. No new features (ADR 0711). An independent read-only review of batch AK found six defects in how a save that ends after its file moved (ADR 1380) treats the file it left at the old name; each was verified first. "Failed on main" means main's `ide-doc` with only this branch's new tests (`tests/strays.rs`, the trash setter left out), or main's driver build with only this branch's test hook run by the new crash case. No case-insensitive file system without root here (no FUSE `ciopfs`), so the case-only rename is simulated by a linked folder, as the reviewer did. Verdicts: `docs/testing/issue-mining/README.md` ("Batch AM verdicts").
- **The rule now:** Iridis never removes a file a user could still want. A save records the identity of the file it wrote (device, inode and change time; volume serial and file id on Windows). The copy at the old name goes only if it is that file (one name, not a link, not the file now at the new path under another name, still its bytes and time), and it goes **to the trash** through ide-fs's trash code, never `remove_file`; when the trash cannot take it, it is left and the notice says so.
- **Fixed (the test failed on main):**
  - **The stray check removed the only copy when the old and new names were the same file** (ADR 1400). A case-only rename on APFS/NTFS or an alias path handed to a tab: same bytes and time, so the file itself was "the stray". `ide-doc` `the_moved_file_under_its_old_name_is_never_put_away` (main: "the only copy was removed").
  - **A file the user left at the old name was removed** (ADR 1400): a hard link (main: "the user's hard link a.ex was removed"), a symlink ("the user's link a.ex was removed"), a fresh file with the same bytes and a coarse time ("a file someone wrote at a.ex was removed"). The identity includes the change time: with device and inode alone, ext4 and tmpfs gave the removed stray's inode number to the fresh file in 5 of 12 runs of that test.
  - **Save As, then an older Ctrl+S finishing, removed the original** (ADR 1401; API only). Saves are now numbered at capture; one captured before a recorded Save As records and moves nothing. `an_older_save_ending_after_a_save_as_leaves_the_original` (main: "the original a.ex was removed").
  - **A restamped save inherited `save_as`** (ADR 1404; API only) and put the document back at a moved Save As's name. `a_restamped_save_is_not_a_save_as` (main: "the document went back to c.ex").
  - **A move inside the save's write was never followed when the save's rename came less than ~50 ms after it** (ADR 1402). The watcher drops inotify's pair once the old name exists again, and FSEvents never pairs. The safe writer now holds the original while it writes (Linux `O_PATH`, macOS read-only) and, after its rename, sees that it still has a name and where (`/proc/self/fd`, `F_GETPATH`); the tab follows a move that stays in the project. `ide-doc` `a_move_inside_the_write_is_seen_by_the_save` (main: "the document stayed at a.ex"). New crash case `move-mid-save`: Ctrl+S held 20 ms inside its write, the file moved by the hook at the start of the hold. Main with only the hook: "the tab did not end clean at the new name (at money.ex, dirty false, dialog false); a file is left at the old name (holding the saved text); the moved file lacks the saved text". Now: the tab is clean at `money_moved.ex` 0.7 s after Ctrl+S, the moved file has the saved text, the copy from the old name is in the scratch trash, nothing asked, nothing offered at the next start.
  - **A file that moved again during the follow-up** (ADR 1403): the settle at a quit or system end tried twice and `Document::save` once. Plausible on main (neither could see a second move there), reachable with ADR 1402. Both now chase up to `MOVES_CHASED` (8), then say so with nothing recorded or removed. `a_file_that_moves_twice_during_a_save_is_chased` (main: the document stayed at `a.ex`), `a_file_that_keeps_moving_is_chased_a_bounded_number_of_times`.
- **Perf** (release build, the same `Document::save` loop on main and branch, paired and alternating, ext4 on LVM, shared host, 1-minute load 11–14):
  - Ordinary Ctrl+S, 4 KB file, no move, 400 saves a run, 5 pairs: median main 4.07, 4.05, 3.21, 3.58, 3.33 ms; branch 15.0 (one disk stall), 3.11, 3.37, 3.32, 3.28 ms. Minimum main 2.86–2.94 ms, branch 2.86–2.95 ms. Both are `fsync`-bound.
  - Syscalls per save (strace): the target's `stat` became an `open(O_PATH)` + `fstat` of the same file, plus one `fstat` and one `close` after the rename: +1 `open`, +1 `statx` (on the handle, no path lookup), +1 `close`; no extra path `stat`, no hash, no read. Main 7 `statx`, 3 `openat`, 3 `close`, 1 `rename`, 2 `fsync`, 1 `access`.
  - 50 MB save, 12 saves a run, 3 pairs: median main 82.5, 80.6, 80.9 ms; branch 80.3, 77.4, 77.8 ms.
  - Nothing on the keystroke path. A stray costs two `lstat`s and a trash rename, only after a move inside a save.
- **Not done (batch AM):**
  - On Windows a save does not see a move inside its own write (no handle is held: a rename over a file this process holds open fails without POSIX rename semantics). It is followed only when the watcher pairs the rename. Founder steps: "Saves and moves (hardening AM)" in `docs/demo/README-windows.md`.
  - No real case-insensitive volume was tested (simulated with a linked folder). Founder steps on APFS and NTFS are in both demo READMEs.
  - A move in the microseconds between ide-doc's conflict check and the writer's open of the file is not seen: the save makes the old name again, as before ADR 1402.
  - `Document::save` (the blocking Save All at a window close) follows a move anywhere; Ctrl+S, Save All and the settle follow only moves within the project.
  - The settle's chase has no unit test (no GPUI test context for `Editors`). It is the same rule over the same calls as `Document::save`, which is tested.
  - On FAT and exFAT (no change time, inode numbers from the directory entry), a file someone writes at the old name with exactly the saved bytes within the save's 2-second tick still looks like the stray; it goes to the trash, restorable (ADR 1400).
- **Checks** (Linux):
  - fmt; `perf check-budgets` (51, valid); xtask tests (135); `check-hot`; `check-private` (2,633 tracked files clean); `known-limitations` (regenerated) and `--check`; `cargo deny check`: all pass.
  - Workspace tests without ide-ui: 1,420 passed, 0 failed, 158 ignored (main about 1,407; the 13 new: 10 in `ide-doc` `tests/strays.rs`, 2 in `ide-write` `tests/faults.rs`, 1 in `ide-fs` `tests/trash.rs`). No gated Elixir suite covers `ide-doc`, `ide-write`, `ide-fs`, `ide-ui` or `xtask`.
  - ide-ui in Docker: clippy with and without `--features driver`: clean; tests 443 passed, 2 ignored. Journeys 19/19 and crash cases 25/25 (24 + `move-mid-save`), each with redaction, run twice (the second after the change-time fix; 1-minute load 4–31).
  - Windows xwin clippy `--all-targets` for ide-write, ide-doc, ide-fs, ide-ui and xtask: clean. `check-macos`: clean (type-checked, not linked: `O_PATH`'s macOS side, `F_GETPATH` and the Finder Trash are the founder's).
- **Upstream, worth filing (not filed; GitHub is read-only here):** none.

## 2026-12-25 — Lead: batch AM merged

- **Merge:** batch AM branched from 3e7996d; main had moved to 808e794 (batches AJ and AL), so the lead reran every check on the merged tree: workspace 1,420 passed (162 ignored), ide-ui 453 passed (2 ignored), journeys 19/19, crash cases 25/25 (`move-mid-save` included), xtask 135, `check-private` 2,644 files clean, budgets 51, `check-hot`, `known-limitations --check`, `cargo deny`, `helper --check`, Windows clippy for ide-ui, ide-doc, ide-write, ide-fs and xtask, and `check-macos` all clean. Only docs conflicted; both sides kept.
- **Needs the founder's Mac and Windows:** the demo READMEs' "Saves and moves (hardening AM)" steps (a case-only rename during a save; the copy left at the old name is in the Trash / Recycle Bin; Windows does not yet see a move inside the write).

## 2026-12-25 — Hardening batch AO: marks on a read-only tab; a tab switch after `<C-o>:w`; `u` counts the editor's own undo steps; a macro run that came back to its start; `@:` in a macro (ADRs 1420–1424)

- **Hardening batch AO done on Linux** (ADRs 1420–1424), on branch `ticket/hardening-ao`, from main 808e794. No new features (ADR 0711). It takes the four findings of the independent review of batch AL (marks on a read-only tab, a later tab switch after `<C-o>`, `u` after Backspaces the editor joined, a macro run's undo) and the `@:` ordering it asked about. "Failed on main" means the new tests run before any fix, on main's code and simulator with only the simulator's new read-only, tab-click and definition helpers, and the journey step against a driver build of main 808e794. Expected texts were checked against Vim 9.1 run as a program under tmux (`vim -u NONE -N`, one key at a time; no Vim, Neovim, IdeaVim, Zed or VSCodeVim code was read or used). Every case table runs with engine and native typing, on LF and CRLF text. Per-class verdicts: `docs/testing/issue-mining/README.md` ("Batch AO verdicts"). Tests are in `crates/ide-ui/src/vim/tests/hao.rs`.
- **Fixed (the test failed on main):**
  1. **A refused edit on a read-only tab moved marks, jumps and `gv`** (finding 1), and `i`, `R`, `cw` entered insert mode on text that cannot change. The engine knows the tab is read-only and refuses before anything moves, with `E21: Cannot make changes, the file is read-only` once per key, as Vim with `nomodifiable`; the mode and the caret are put back (ADR 1421, amends 1394). `marks_jumps_and_gv_stay_when_a_read_only_tab_refuses_the_edit` (15 cases; main: 36 of the first 36 runs, 32 on the state: `jjma` then `ggdd'a` on `a\nb\nc\nd` went to `b`; no `E21`).
  2. **After `<C-o>:w` (or `:s`, or `<C-o>gd` into the same file) a tab switched to later started in insert mode** (finding 2): `ia<C-o>:w<CR>`, a click on another tab, `x` typed `x` there. ADR 1395's flag now ends with the update that ran the command, unless it waits for a tab to open (`:e`/`:split` of a file, `gd`): then until the next key or click, or `gd`'s answer landing in the same tab (ADR 1422, amends 1395). `a_later_tab_switch_after_a_ctrl_o_command_that_stayed_is_normal_mode` (main: failed, `x¦xyz <INSERT>` for `¦yz`).
  3. **`u` after a change whose Backspaces went past its start took back the changes before it** (finding 3): gpui-base joins a run of Backspaces into one undo step, and the engine counted returns to the starting text the editor's history never has. The engine no longer infers from texts: the adapter counts the undo steps the editor records (`vim::events::Steps`: its own edits, undos, redos and collapses, the editor's other edits by gpui-base's joining rule, every edit it cannot be sure joined counted as maybe-joined), the engine marks a change's start (`Effect::Begin`), and the collapse undoes that many steps, then on through the maybe-joined ones only until the text is the text before; never past it (ADR 1420, amends 1130 and 1391; no fork of gpui-base). `u_after_a_change_with_joined_backspaces_keeps_the_changes_before_it` (main: 20 of 32; on `x`, `AQ<Esc>x` then `Aa<BS><BS>y<Esc>` then `uu` gave `x`, Vim `xQ`; it also checks the undos each collapse made: 3 with native typing, 4 with the engine's); journey `vim-mode`, new step "u after Backspaces the editor joined, and after a macro that came back to its start" (main: 4 of 4 runs failed, the second `u` changed nothing; branch: 4 of 4 passed).
  4. **A macro run that came back to its starting text was not one undo step** (finding 4): its collapse stopped at the first time it met that text (`passes: 1`). It now uses the same count from the run's start (ADR 1420). `a_macro_run_that_comes_back_to_its_start_is_one_undo_step` (main: 16 of 24; `@a` = `xPx`, `$x0@a` on `abcz` then `uu` gave `bc`, Vim `abcz`); the same journey step.
  5. **`@:` in a macro or after `<C-o>@a` ran after the keys that followed it** (the review's question): it runs where it stands (ADR 1423). `at_colon_in_a_macro_runs_where_it_stands` (main: 8 of 8; `c\n¦5e\n6f` for `c\n¦e\n6f`).
  6. **Found while fixing 3: the caret after `u` of text typed at a line's end stayed on the line break** when the editor's caret matched the one the engine expected; after an undo or a redo the engine now takes the editor's caret and snaps it (ADR 1424). `u_that_takes_back_text_at_a_line_end_leaves_the_caret_on_a_character` (12 of 20 with the fix's one line removed; the exact count made the case common).
- **Oracle:** `undo_after_changes_that_pass_their_start_matches_vim`, 21 Vim 9.1 results (`AQ<Esc>x` then a change that passes its start, then one to three `u`), run in the four ways (84). Three results differ in the caret only after the first `u` (`CARET_DIFFERS`, listed below); the texts all match.
- **Fuzz extension:** the random-keys test types `Aa<BS><BS>y<Esc>u`, `ab<BS><BS><BS>c<Esc>`, `qaxPxq`, `qa@:xq`, `@:`, `ia<C-o>:w<CR>`, `Az<Esc>u`, and toggles the tab read-only; it checks after every key that the count is never above the simulated editor's undo stack and below it by at most the edits counted as maybe-joined, and that a read-only text never changes (but by a `!` command). It found the simulator recording an undo step for an IDE edit that changes nothing (gpui-base does not), now fixed, and the caret and mode a refused key left, now ADR 1421's cleanup.
- **Simulator:** it refuses edits on a read-only tab as the editor does, counts steps with the adapter's model (`counted`) and checks it against its own undo stack, and has a tab click (`click_tab`), a mouse-down and a definition landing.
- **Perf:** the `vim-mode` journey, debug driver builds of main 808e794 and this branch, llvmpipe under Xvfb in `iridis-linux-run:spike`, alternating main/branch, four pairs; 1-minute load at each run's start 7.4, 8.2, 10.8, 12.7 (main) and 6.3, 9.6, 9.1, 9.5 (branch), 11.4 after the last (other agents building). Main's runs stop at the new last step (after every timed step). Medians (range):

  | | main 808e794 | branch |
  |---|---|---|
  | `<C-o>20000@a` of `jk` (40,000 keys): insert mode again | 1.08 s (0.90–1.69) | 1.09 s (0.88–1.90) |
  | `20000@a` of `jk` then `x`, alone: the `x` landed | 1.09 s (0.98–1.89) | 0.99 s (0.80–1.08) |
  | `500@a` of `jk`: a key typed during it answered | 96.0 ms (95.9–96.1) | 95.9 ms (95.9–96.0) |
  | `500@a`: the `x` typed after it landed | 389 ms (289–489) | 290 ms (289–490) |
  | `50000@a` of `jk`: a key typed during it answered | 90.8 ms (72.6–103.7) | 73.9 ms (73.5–91.5) |
  | `50000@a`: the `x` landed | 1.36 s (1.02–1.96) | 1.06 s (1.03–1.24) |
  | `20000@a` of `A!`, then Esc: Esc answered (a chunked run's collapse) | 215 ms (198–323) | 206 ms (182–368) |
  | `20000@a` of `A!`, a click on line 16: the caret moved | 101 ms (1.1–402) | 1.4 ms (1.0–202) |
  | `300@c` of `Q` (Move Down) `6G A!`: all appended | 448 ms (416–1040) | 504 ms (416–606) |

  No row moves beyond its range: the driver polls at about 96 ms, and the click row is two-valued (about 1 ms or 200 ms) on both sides, as in batch AL. The new work: per edit the editor reports, a few compares to decide whether it joined (O(1)); per key, none in the engine (ADR 1391's span compare per key is gone); per change, the collapse makes exactly the change's own undos plus at most the edits counted as maybe-joined, then stops at the text before (before, it could undo to the cap and redo back).
- **Checks:**
  - fmt; `perf check-budgets` (51, valid); xtask tests (135; no new xtask unit tests); `check-hot`; `check-private` (2,644 files clean); `cargo deny check`; known-limitations regenerated (the three new V-01 items), then `--check`.
  - Workspace tests without ide-ui, on the host: 1,407 passed, 0 failed, 162 ignored (main: the same). No gated Elixir suite covers ide-ui or xtask.
  - ide-ui in Docker: clippy with and without `--features driver`; tests 463 passed, 2 ignored (main 453); journeys 19/19 and redaction, crash cases 24/24 and redaction.
  - `check-macos`; Windows clippy (`cargo xwin clippy --all-targets -- -D warnings`) for ide-ui and xtask.
- **ADRs:** 1420 (the adapter counts the editor's undo steps; amends 1130, 1391), 1421 (a read-only tab refuses the command before it moves anything; amends 1394), 1422 (a `<C-o>` command that stays in its tab is over when it has run; amends 1395), 1423 (`@:` runs where it stands), 1424 (the caret after `u` is the editor's). No protected files changed.
- **Outside Vim:** the `vim-mode` journey (`xtask/src/journeys/alpha.rs`: one step). No other file outside `vim/`, `editor/vim_*.rs` and docs.
- **V-01 open items after hardening AO** (batch AL's list, plus three found here):
  - **Not done:**
    - The `:s` preview shows matches and a count, not the replaced text. The `c` flag is ignored.
    - No search offsets (`/foo/e`), `\zs`/`\ze`/`\%V`, or back-references in patterns.
    - No `:normal`, `:g` or `:sort`. No `za`/`zc`/`zo` (only `zR`/`zM`).
    - No cursor movement inside the command line.
    - `d%` backward from an `end` leaves part of the token.
    - The block cursor does not show on an empty line, and covers only the first character of a ligature such as `|>` (VIM-10).
    - No relative line numbers (VIM-10): gpui-kit draws absolute numbers only.
    - Vim mode covers the editor only: `j`/`k` in the file tree are not Vim keys.
    - On macOS, Option types the layout's character, so `<M-j>`/`<A-j>` mappings don't fire there. There is no setting for Option as Meta (ticket: "Vim: an Option-as-Meta setting on macOS, default off").
    - With a Windows or Linux input method on, normal-mode keys can still open its composition window; what it commits is taken as keys (VIM-09; GPUI has no way to turn the input method off per mode).
    - On the command line an input method's composition is not drawn, and on macOS Enter during it runs the command.
    - A `ctrl-alt-<key>` binding in keymap.txt is matched before Vim or the terminal sees an AltGr character on Windows.
    - A macro replay puts in the recorded insert text as it was; in another indentation it is not re-indented.
    - `:s` with `\<`/`\>` uses `regex`'s word edges, so `?` and `!` names don't match at a word end there (searches and `*` do).
    - A macro or mapping that needs more than 200,000 steps for one batch of keys is stopped with a message, even one that would end later.
    - An IDE edit that lands exactly at the cursor while typing (not before or after it) counts as typed, so `.` repeats it.
    - An IDE edit between slices of a long run is not held; the run goes on against the edited text.
    - The caret moved between slices of a long run by something that is not a click (a language server's answer to an earlier `gd`, the debugger stopping in this file) is where the next slice goes on.
    - An IDE action in a macro or mapping (keymap.txt `nmap Q input::MoveDown`, `]d`) runs after the keys that follow it in the same frame, so `Q6GA!` appends where `6G` went and can now and then put a `!` on another line.
    - After an arrow key or `<C-o>` in Replace mode, `.` replaces as `R` does; Vim's puts the text in.
    - In insert mode a click does not start a new undo step or `.` record (Vim's `i_<LeftMouse>` does), and during `<C-o>`'s command from Replace mode the status bar shows `(INSERT)`.
    - `<C-o>.` repeats the text typed before `<C-o>`; Vim's repeats the change before the insert.
    - After a change that ends as it began (text typed and all taken back), `u` takes back the change before it, where Vim's first `u` takes back the empty change; `<C-r>` right after can bring back its first step.
    - After a counted insert of text with characters of more than one byte (`2iaé`), `'.` can be one character from Vim's.
    - When the language server answers `<C-o>gd` only after the next key, the tab it opens is in normal mode.
    - After `u` the caret is at the start of the text taken back; when the change began elsewhere on the line, Vim's goes back to where the cursor was before the change.
    - On a read-only tab a refused `d`, `c` or `x` still writes the register (Vim's `E21` comes first), and after a refused linewise visual operator the caret is at the selection's start column, where Vim's is at the line's first character.
    - Edit → Undo from the menu, or any undo the Vim adapter does not see, in the middle of an insert can leave that insert as more than one step for `u`.
- **Not done (batch AO):**
  - The Mac and Windows checks are the founder's ("Vim Ctrl-o, read-only tabs and undo (hardening AO)" in `docs/demo/README-macos.md` and `README-windows.md`): no journey clicks another tab after `<C-o>` or opens a read-only file.
  - The differences above are listed, not changed: none loses text.
  - Upstream issues worth filing (not filed; GitHub is read-only here): gpui-base's `EditorState` could expose its undo depth, a public `begin_transaction`/`commit_transaction` bracket, or a "history changed" event (ADR 1420); any of them makes the step count exact without modelling its joining rule. Still open from batch AL: no call to drop a redo step or record an empty one (ADRs 1356, 1391).

## 2026-12-25 — Lead: batch AO merged

- **Merge:** batch AO branched from 808e794; main had moved to 296ad11 (batch AM), so the lead reran every check on the merged tree: workspace 1,420 passed (162 ignored), ide-ui 463 passed (2 ignored), journeys 19/19, crash cases 25/25, xtask 135, `check-private` 2,650 files clean, budgets 51, `check-hot`, `known-limitations --check`, `cargo deny`, `helper --check`, Windows clippy for ide-ui and xtask, and `check-macos` all clean. Only docs conflicted; both sides kept.
- **Needs the founder's Mac and Windows:** the demo READMEs' "Vim Ctrl-o, read-only tabs and undo (hardening AO)" steps.

## 2026-12-25 — Hardening batch AN: the review of batch AJ (the debugger holding a stepping test) (ADRs 1410–1412)

- **Hardening batch AN done on Linux** (ADRs 1410–1412), on branch `ticket/hardening-an` from main 808e794. No new features (ADR 0711).
  - All four findings of the independent read-only review of batch AJ (OTP 29.2 `+D`, ExUnit's table faked) were checked first. Three reproduced; the fourth did not (below).
  - This is the fourth round on how a *stepping* test is held, and each review found a regression of the round before. So ADR 1410 states the rule first and builds the mechanism from it. The rule: while another process holds the tests, a stepping test is suspended only while it is blocked in a `receive`; it is let go as soon as a message reaches it; it is held again at once if it blocks again without having taken one.
  - "Failed on main" means main's `iridis_dbg.beam` in a test binary built from this branch (only the tests and the lab added). For AN-2 it is main's agent with only the new test-only fault point `after_let_go` added.
  - Verdicts: `docs/testing/issue-mining/README.md` ("Batch AN verdicts").
- **Fixed (the test failed on main):**
  - **AN-1, a stray message let a held stepping test run until the next look, so its timer ran in every gap and it timed out while the server it waited on was still paused** (ADR 1410, amending 1340 and 1371; a regression from AJ).
    - A stepping test next to another stop is now looked at alone every 5 ms. It is suspended once two looks in a row saw it blocked in the same place without having run, so calls answered sooner are never held.
    - The suspend is checked: the `process_info/2` sent after it is answered once the suspend took effect, so a test that ran or got a message in between is let go at once.
    - Held, it is let go when a look finds its queue grew. A `running` trace in a session of its own then watches it until it blocks again: if it took nothing it is held again at once, and a stray message costs its timer tens of µs.
    - Two traps found and avoided (ADR 1410's research): asking a traced process for its queue schedules it, which is another event (8,298 events in 20 ms), so the trace goes off before any question; and `status` asked together with the queue length is answered by the process itself and reads `running` while it is busy (once for a whole 4 s run), so it is asked alone.
    - Gated `ide-runtime/tests/debug_rules_elixir.rs::a_stepping_test_waiting_next_to_a_pause_lets_stray_messages_pass`: a call is paused, a fake test steps over `receive do {:reply, v} -> v after 500 -> :timeout end`, and a process sends it `:stray` every 20 ms; a tight loop times every stretch it is not suspended.
      - **Main:** the receive timed out about 4 s in (6.04 s with the agent's 2 s measurement first).
      - Now: not timed out in 9 s, free 9–35 ms in all over 4 s (about 190 stretches, most under 0.3 ms), and `{:reply, 7}` ends the step in 10–20 ms while the other process stays paused. 20 of 20, at load 13–54.
      - The first build failed it 2 of 15 (never held: the `status` trap above). The second, without re-watching a test found busy at its event, was once over the then 100 ms bound in 20 runs (113 ms at load 11). The bound is now 200 ms (main: about 3,900 ms), and the final build never came near it.
    - Gated `ide-debug/tests/test_run_elixir.rs::a_test_stepping_over_a_call_waits_while_other_messages_arrive` (Phoenix fixture, `tests/support/step_call_test.exs`): the test starts `:timer.send_interval(20, :tick)` and steps over `GenServer.call(Shop.Stepping.Counter, {:add, 3}, 200)`, and the server stops at its breakpoint for 5 s.
      - **Main:** `** (exit) exited in: GenServer.call(Shop.Stepping.Counter, {:add, 3}, 200) ** (EXIT) time out` after 2.1 s.
      - Now: passes, 20 of 20.
  - **AN-2, held tests let go during a module's first load were forgotten if the message raised later, and ran free for the rest of the pause** (ADR 1412, amending 1341 and 1370; the case ADR 1341 meant to prevent, coming in by the resume side).
    - The hold's whole record now lives in the agent's process dictionary: the held set, the re-sync mark, the stepping tests' states, the timer and the trace session. Every suspend and resume is recorded with it, and a let-go marks a re-sync there that survives the raise.
    - Gated `debug_rules_elixir.rs::a_raise_after_a_held_test_was_let_go_holds_it_again` (a call paused, the fake test held mid-load, a breakpoint in the module, the fault point raising after the let-go).
      - **Main:** `waiting` for the whole 3 s.
      - Now: `suspended` again 20–33 ms later, 20 of 20.
  - **AN-3, every look at a stepping test re-chose every hold (an ETS select and list checks quadratic in the tests)** (ADR 1411). A look now touches only the stepping test, and the held and wanted sets are maps.
    - Gated `debug_rules_elixir.rs::a_stepping_test_costs_the_agent_little_next_to_many_held_tests`: the agent's reductions in 3 s with N held fake tests, for no step / a test stepping over `:timer.sleep(6000)` / a test held in its step.
      - 64 tests: main 4.7 k / 402 k / 49 k; now 4.6 k / 33 k / 29 k.
      - 500 tests: main 95 k / 8.69 M / 1.02 M (fails); now 33 k / 61 k / 47–58 k.
      - 2,000 tests: main 1.23 M / 59.3 M / 12.4 M; now 142 k / 166 k / 171 k.
      - N is set by `IRIDIS_FAKE_TESTS`; load 5–15.
- **Not reproduced, closed by construction:**
  - **AN-4** (a test that gets its reply just before the asynchronous suspend takes effect stays held). Main had 0 stuck in 2,000 answered calls. The check after the suspend lets such a test go at once (ADR 1410).
  - Gated `debug_rules_elixir.rs::a_stepping_test_calling_a_running_process_is_let_go_at_each_answer`: a call is paused, and the test steps over 100 calls to a process that is not paused and answers in 3–12 ms each.
    - **Main:** 4.96–5.75 s a step, each held call waiting for the 100 ms look. It fails the test's 3 s bound.
    - Now: 0.85–1.11 s, 20 of 20 twice. The calls alone take about 0.85 s.
- **Kept, each 20 times in a row** (`IRIDIS_REPEAT=20`, load 6–20): ADR 1340's three (`a_test_stepping_into_a_genserver_call_waits_while_the_server_is_paused`, `…_over_…`, `a_step_in_the_sender_keeps_the_test_held`), ADR 1371's `a_test_stepping_while_a_task_is_paused_runs_its_lines`, and this batch's Phoenix test: 100 of 100. ADR 1371's rules test `a_test_stepping_while_another_process_is_paused_reaches_its_lines` (20 rounds a run) passed 3 of 3 runs.
- **DBG-08 open items after hardening AN** (ADRs 1313, 1340, 1370, 1410):
  - **Open:**
    - While a debug test run is paused, or a step from a pause runs (for up to 2 s), the test's own process (and `setup_all`'s) waits, written timeouts and `refute_receive` included.
      - This also holds while the test itself steps over or into a call to the paused process, and while other messages reach it.
      - A stepping test runs its own lines and sleeps. While it waits on a process that is not paused, it runs again within 5 ms of the answer.
      - Processes the test started do not wait: a task's `Task.await`, or a `GenServer.call` made from another process, still times out.
      - A step that runs longer than 2 s releases the test until the next stop.
      - Where ExUnit's process table is missing (a future Elixir), the default `assert_receive` wait is 5 minutes instead.
    - A breakpoint in a module whose first load cannot finish within 1 s (its `@on_load` is paused, or a process suspended by someone else holds the load) shows "not loaded yet" until the tick arms it.
    - There is no Debug for the whole suite or an umbrella.
- **Not done (batch AN):**
  - A stepping test blocked in a wait spends up to two looks (5–10 ms) of its own timer before it is held, and a stray message that lands while the agent is busy (a compile) or descheduled can cost it more (the longest stretch in a run was up to 18 ms at load 13–54).
  - A stepping test blocked in a `receive … after` loop that is not a sleep has its timer frozen while another process is paused (unchanged, ADR 1371).
  - Residual risks of ADR 1370 (a compiler pass loaded on demand by the agent while a held test loads the same module) are unchanged.
  - Holding processes the test spawned (unchanged from AD).
- **Perf** (OTP 29.2, release, paired and alternating A B B A × 3: A is main's `iridis_dbg.beam`, B this branch's, in test binaries built from the same tree):
  - `debug.instrument` (gated `debug_instrument_budget_on_phoenix`, 11 modules × 5), load 6.7–14.0:
    - p50: main 9.95 / 9.48 / 10.18 / 10.39 / 10.81 / 10.17 ms; branch 10.02 / 9.81 / 10.25 / 9.57 / 9.85 / 10.81 ms.
    - p95: main 49.85 / 50.05 / 50.62 / 50.98 / 50.69 / 49.51 ms; branch 49.92 / 50.83 / 50.51 / 47.54 / 49.41 / 50.78 ms.
    - Unchanged: medians p50 10.18 / 9.94 ms, p95 50.34 / 50.22 ms. The budget is p95 ≤ 100 ms.
  - Debug test run on phoenix with two stops (`breakpoints_in_the_test_body_and_the_controller_stop`, 3 runs a round), load 6.7–14.0:
    - p50: main 642 / 763 / 642 / 723 / 622 / 603 ms; branch 652 / 618 / 630 / 622 / 630 / 643 ms.
    - Start to first stop p50: main 548–685 ms; branch 563–596 ms.
    - Unchanged: medians 642 / 630 ms.
  - The agent's cost:
    - AN-3's scenario, in reductions per 3 s: see AN-3 above.
    - AN-1's scenario (one stepping test held, a stray every 20 ms): about 26 k reductions per 2 s on the branch; main 3.2 k, which only looked every 10 ms and never held the test again.
    - With nothing paused, the hold costs a process-dictionary read per agent message.
- **Checks** (Linux):
  - fmt; `perf check-budgets` (51, valid); xtask tests (135); `check-hot`; `check-private` (2,641 files clean); `known-limitations` (regenerated: DBG-08's first item, split, with stray messages and the 5 ms look) and `--check`; `cargo deny check`; `helper --check` (OTP 27 `erlc`; `iridis_dbg.erl` also builds warning-free with OTP 28's and 29's `-Wall`): all pass. Clippy `-D warnings` for ide-debug, ide-exunit and ide-runtime, all targets: clean.
  - Workspace tests without ide-ui: 1,407 passed, 0 failed, 167 ignored (main 1,407 and 162; the five new gated tests are ignored by default).
  - Gated suites (release, `HEX_OFFLINE=1`), OTP 29.2: ide-runtime `debug_rules_elixir` 16 (4 new), `debug_elixir` 3, `helper_elixir` 13, `live_elixir` 4, `macro_elixir` 5, `reload_elixir` 1, `phase_e` 8; ide-debug `session_elixir` 4, `stepping_elixir` 1, `values_elixir` 4, `beam_elixir` 2, `lines_elixir` 2, `running_app_elixir` 3, `test_run_elixir` 11 (1 new); ide-exunit `elixir` 7, `phase_d` 8, `truth` 4: all pass (load 7–35). OTP 28 and 27: `helper_elixir` 13, ide-exunit `elixir` 7, `phase_d` 8, `truth` 4 each (load 8–15); the debugger suites return early below OTP 29, as designed.
  - ide-ui in Docker: clippy with and without `--features driver`: clean. Tests: the first run had 452 passed, 1 failed (`g9::opening_an_untrusted_folder_spawns_nothing`, "new descendant processes: [..]": its process-table proof counts a child that another test running in parallel started; this batch does not touch ide-ui). The next three runs had 453 passed, 2 ignored (main 453), and the test alone passed 10 of 10. Journeys 19/19 and crash cases 24/24, each with redaction.
  - Windows: `cargo xwin clippy --target x86_64-pc-windows-msvc -p ide-debug -p ide-runtime -p ide-exunit --all-targets -- -D warnings` in Docker: clean. macOS: `cargo xtask check-macos`: clean.
- **Founder checks:** none platform-specific (the engine is OTP code; the changed Rust is tests). The DBG-08 text in both demo READMEs now says a call stepped over keeps waiting while other messages reach the test.
- **Upstream, worth filing (not filed; GitHub is read-only here):**
  - OTP: `process_info/2` asked for several items, `status` among them, reads `running` for a process blocked in a `receive` while it answers the request itself (22 of 100 reads under another process's 4-item loop; asked alone, 99 of 100 read `waiting`). Worth a documentation note at least.
  - OTP: a `'receive'` trace event is not sent for a message to a suspended process until it handles its signals (likely by design; a documentation note).
  - AD's ExUnit item (no test pid in the formatter's events) still stands.

## 2026-12-25 — Lead: batch AN merged

- **Merge:** batch AN branched from 808e794; main had moved to 468c84f (batches AM and AO), so the lead reran every check on the merged tree: workspace 1,420 passed (167 ignored; the 5 new tests are gated, and the agent ran them with the gated suites on OTP 27, 28 and 29), ide-ui 463 passed (2 ignored), journeys 19/19, crash cases 25/25, xtask 135, `check-private` clean, budgets 51, `check-hot`, `known-limitations --check`, `cargo deny`, `helper --check`, Windows clippy for ide-ui, ide-debug, ide-exunit and ide-runtime, and `check-macos` all clean. Only docs conflicted; both sides kept.
- **Seen once on the branch, not on main or here:** `g9::opening_an_untrusted_folder_spawns_nothing` reported "new descendant processes" in one of four ide-ui runs; most likely a child of a test running beside it. Worth a ticket (the check could count only the descendants of the folder's own window).

## 2026-12-27 — Lead: Apache-2.0 licence, README for visitors, contributing guide (ADR 1430)

- **Licence (founder's decision):** Iridis is Apache-2.0. Added `LICENSE` (apache.org's text, unmodified) and `NOTICE`. The workspace `license` field is now `Apache-2.0`, and Iridis' own fixtures in `fixtures/manifest.toml` are marked the same. `cargo deny` and the third-party notices are unaffected.
- **Contributions:** DCO sign-off, no CLA. `CONTRIBUTING.md` covers bug reports, issues before large changes, `just check`, ADRs and the perf budgets, the code-provenance rules (no GPL-family code, Zed's GPL source, or Vim and Neovim source), and sign-off.
- **README:** rewritten for visitors: what Iridis is, the main features, downloads for Linux and Windows (macOS: build from a clone), the known limitations, reporting a bug, building, the project documents, contributing and the licence. The Specification link now points to `spec.md`; the old one was broken.
- **Not done:** the demo packages don't ship `LICENSE` yet (next rebuild). The name's trademark check (F-02) is open.
- **Advisory found on the way (ADR 1431):** `cargo deny` started failing on RUSTSEC-2026-0724 (zbus stops reading a D-Bus connection at an unknown header field). zbus 6 moved from 6.7.0 to the fixed 6.9.0. zbus 5.19.0 has no fixed release and is required by GPUI's accessibility and portal crates, so `deny.toml` ignores the advisory by id: Iridis is only a session-bus client, and the worst case is screen-reader or file-dialog support stopping until a restart. Checked with ide-ui clippy, its tests, journeys and crash cases on Linux.

## 2026-12-28 — Lead: the downloads carry the licence; release notes for an open alpha; the name stays Iridis (ADRs 1432–1433)

- **Licence in every package (ADR 1432):** `LICENSE` and `NOTICE` are at the top of the Linux tarball (and `install.sh` copies them into the install), the Windows zip (CRLF) and the macOS zip and `Iridis.app/Contents/Resources/`. They are embedded in xtask, and a test checks they match the repository's. The package READMEs and build guides say where they are.
- **Wording:** the release notes no longer call this a private alpha, and the package READMEs point to the public issue tracker instead of "the repository you were invited to".
- **Name (founder, ADR 1433):** "Iridis" stays for now. The ADR lists what a later rename would touch, including a one-time move of settings and recovery data.

## 2026-12-28 — Lead: 0.1.0-alpha.1, permanent download links, a user guide and short package READMEs (ADR 1434)

- **Version and names:** the workspace version is `0.1.0-alpha.1`. Packages are `Iridis-linux-x86_64.tar.gz`, `Iridis-windows-x86_64.zip` and `Iridis-macos-<arch>.zip` (no "demo"). Releases get their own tag and are marked latest, so `releases/latest/download/<file>` links stay valid; `demo-latest` is retired.
- **README:** a screenshot first, a three-command Linux install with `curl` (no GitHub CLI needed), Windows steps that start with Extract All, no macOS download until it has run on a Mac, first run, features with four screenshots, privacy, known issues, reporting, building.
- **User guide:** `docs/user-guide.md` is the feature tour, written for users.
- **Package READMEs:** short and the same shape on Linux, Windows and macOS. The old Windows and macOS READMEs, which had become the manual test log, moved unchanged to `docs/testing/manual-checks-windows.md` and `docs/testing/manual-checks-macos.md`. The founder's pending checks are there; older entries in this log name them by their old path. The macOS step-by-step build moved into `docs/demo/build-macos-locally.md`.
- **Startup folder:** started from an unzipped package, Iridis opened the bundled `sample_project` every time, even after you'd opened your own project. The last session's folder now comes first and the sample opens only when there is none (`paths::startup`, with a test).
- **install.sh:** when `~/.local/bin` isn't on `PATH`, the commands it prints use the full path, so they work at once; the sample-project command comes first.
- **Release notes:** a table of what has been tested on each platform replaces the line that listed macOS (Intel and Apple silicon) and arm64 Linux as running.
- **Issue form:** `bug.yml` (was `alpha-bug.yml`) links to the known issues and uses the repository's `bug` label (the `alpha` label never existed). The new-issue page links to the user guide and the known issues.
- **Screenshots:** the README and guide use only shots with no ticket ids, test project names, error banners or crash dumps in view. Go to Suspect, the supervision graph, routes and blame have no clean shot yet and need recapturing.
