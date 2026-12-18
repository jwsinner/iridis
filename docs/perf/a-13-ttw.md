# A-13 — Time to work: stages, floor, IDE overhead vs toolchain time

Ticket A-13 · Budgets: `launch.cold` (p95 ≤ 500 ms, fixture `empty`); `ttw.*` are raw
numbers until the comparator protocol (A-03) sets targets · Crates: `ide-perf`, `ide-ui`,
`ide-lsp` (two marks), `xtask` · Decisions: ADRs 0110 (stages, markers), 0111 (IDE vs
toolchain split), 0112 (`perf-e2e` GUI driver)

> **Superseded in part by P-05 (docs/perf/p-05-startup.md):** highlighting no longer
> compiles a query (ADR 0330), the floor is the platform alone (ADR 0332), perf-e2e can
> render on the Intel GPU (`--gpu intel`, ADR 0331), and its Xvfb no longer resets between
> runs, which put 7–8 ms into every GUI run here after the first (ADR 0333).
>
> **All numbers below are agent measurements in Docker under Xvfb with Mesa llvmpipe
> (software rendering), informational per tickets §3.5.** They are not reference numbers:
> rendering, window creation and first-frame times on a machine with a GPU will differ
> (likely lower), and the reference machines (`perf/machines.md`) produce the numbers that
> count.

**Machine:** Intel i7-11850H, 8 cores / 16 threads, 32 GiB, NVMe; Ubuntu 24.04, Linux 6.8;
container `iridis-linux-run:spike` (Xvfb 1440×900×24, Mesa llvmpipe via Vulkan); rustc
1.100.1, release profile; Elixir 1.20.5 / OTP 29.2 first on `PATH`; Expert 0.2.6 with its
engine cache already built for this cell. Shared host (other agents building), governor not
pinned: expect ±5–10% noise. Result file:
`perf/results/linux/2026-12-18T042215Z-99d27cad1b.json` (machine label
`agent-linux-docker-xvfb-llvmpipe`).

Reproduce (inside the run image, or on any Linux with GPUI's libraries):

```text
. <elixir cell>/env.sh            # elixir/erl first on PATH, LANG=C.UTF-8
cargo xtask perf-e2e              # all scenarios; or --exe target/release/iridis
cargo xtask perf-e2e --scenario ttw-library-cold,ttw-library-warm --no-write
```

## Stages (ADR 0110)

All times are from `launch`, the harness's spawn timestamp (`IRIDIS_TRACE_LAUNCH_UNIX_NS`).

| Stage | Ends at (trace phase) | Meaning in the current shell |
|---|---|---|
| `launch.cold` | `ui.first_frame` | first frame drawn, empty folder, fresh app data |
| `ttw.s1` | `editor.file_visible` | first frame in which the project tree **and** the restored active file (tab, focus, syntax highlighting) were drawn |
| `ttw.s2` | `index.syntactic_ready` | workspace files walked and outlined (tree-sitter), outline applied; symbol search answers from it. Workspace only: `deps/` indexing arrives with C-02/C-04 and moves this marker (numbers before/after not comparable) |
| `ttw.s3` | `lsp.expert_ready` | first **non-empty** definition answer from Expert for a call in the restored file (trusted project only) |
| `ttw.s4` | `run.first_runnable` | toolchain resolved and the ExUnit formatter compiled/cached for it: `mix test` can start (trusted project only) |

Trust: until C-01, s3/s4 run only under the perf-harness-only `IRIDIS_TRUST_FOR_PERF=1`
(logged as a warning, shown in About). Cold = fresh `IRIDIS_DATA_DIR`, project `_build/`
and `.expert/` deleted, file passed on the command line. Warm = reopen with the same data
dir: the session file restores folder, tabs and active file. Expert's own engine cache and
Mix/Hex caches are *not* reset in either (ADR 0112).

## Speed-of-light: `ttw.s1`

```text
Operation:          Open the library fixture with lib/sample_bank/account.ex as the active
                    tab: process start, window, project tree, file shown highlighted.
Data volume:        session file < 1 KiB; 20 workspace files (19 KiB of .ex/.exs);
                    account.ex 2,630 B / 86 lines (one screen = 60 lines).
Minimal work:       exec + dynamic loading; UI framework init; one window + GPU surface;
                    one session read; one directory walk (20 entries); one file read;
                    one parse + one-screen highlight; one frame drawn.
Hardware bounds:    NVMe/page-cache reads of a few KiB: µs. Parse of 2.6 KiB with
                    tree-sitter: ~0.5 ms. The window/GPU path is the large term and
                    cannot be computed from first principles here: it is measured.
Floor:              since P-05 (ADR 0332): `iridis --perf-floor` (scenario ttw-floor) is
                    exec + GPUI init + one window with one line of text + its first frame,
                    with no IDE work. floor = launch → first frame. (Before P-05 it also
                    read the session and file and highlighted the first screen on a second
                    thread, floor = launch → max(first frame, highlighted); the numbers
                    below are from that definition.)
Target:             ttw.s1 ≤ 1.5 × floor (no budget yet; A-03 sets ttw.s1 targets).
Known overheads:    the real workspace builds more UI (tree, tabs, editor, outline, status
                    bar), and gpui-component's editor highlights with its own
                    tree-sitter highlighter (see the findings).
```

Floor, 10 runs (p50 / p95, ms):

| Part | p50 | p95 | Notes |
|---|---:|---:|---|
| `floor.exec` (launch → `main()`) | 2.0 | 2.0 | exec, loader, Rust runtime |
| `floor.ui` (`main()` → first frame) | 83.0 | 86.8 | GPUI init 11.5, window + GPU surface ~70, first frame 1 |
| `floor.highlight` (`main()` → highlighted, other thread) | 80.0 | 82.7 | session read 0.1, file read 0.01, parse 0.4–0.6, highlight 0.2–0.3, **`ide_index::Highlighter::new` ~78** (one-time query compile) |
| **`floor.ttw_s1`** | **85.0** | **88.8** | the UI path is the long pole, the query compile runs beside it |

On this machine the floor is window creation under software rendering. The
tree-sitter highlight-query compile (~78 ms) is nearly as long and would become the floor
on a machine where the window opens faster, unless it is cached or replaced on the first
screen (for example by the cold scanner's tokens, A-10b).

## Results (Linux, Xvfb, llvmpipe; p50 / p95 ms)

`launch.cold` (fixture `empty`, 10 runs): **86.0 / 88.9 ms, budget 500 ms: ok.**

| Stage | Cold p50 | Cold p95 | IDE p50 | Toolchain p50 | Warm p50 | Warm p95 | IDE p50 | Toolchain p50 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `ttw.s1` | 207.1 | 217.0 | 207.1 | 0 | 211.8 | 220.6 | 211.8 | 0 |
| `ttw.s2` | 99.9 | 108.2 | 99.9 | 0 | 105.2 | 111.1 | 105.2 | 0 |
| `ttw.s3` | 3,333.6 | 3,517.4 | 2.8 | 3,328.9 | 2,326.6 | 2,456.9 | 4.7 | 2,323.2 |
| `ttw.s4` | 644.1 | 646.6 | 2.8 | 641.6 | 235.8 | 247.0 | 42.8 | 192.4 |

Cold 5 runs, warm 5 runs (one warm-up each). `ttw.s1` / floor: **2.44× cold, 2.49×
warm.** Toolchain time = the union of `toolchain.*` spans inside the stage (ADR 0111):
`toolchain.resolve` (one `elixir`/`erl` probe, 192 ms), `toolchain.exunit_formatter`
(449 ms cold compile; 0.1 ms cached), `toolchain.expert` (Expert spawn → first useful
definition: 3.1 s cold, 2.1 s warm, including Expert's project build).

Median timeline, cold (ms from launch):

```text
  2.1  process.start                 (exec)
  2.2  workspace.session_read        (session file read in main)
  2.6  toolchain.resolve.start       (prefetch thread, trusted)
 13.0  ui.app_init                   (GPUI platform init)
 98.2  ui.window_opened              (window + GPU surface ~70; workspace built ~15)
 99.9  index.syntactic_ready         (walk + outline, prefetched in main, applied in 1.6)
194.8  toolchain.resolve.end → formatter prepare and Expert spawn start in parallel
207.1  ui.first_frame = workspace.restored = editor.file_visible        ttw.s1
542.7  lsp.expert_initialized
644.1  exunit.formatter.end = run.first_runnable                        ttw.s4
3333.6 lsp.expert_ready                                                 ttw.s3
```

### Where `ttw.s1`'s 122 ms above the floor go

| Cost | ms | Evidence |
|---|---:|---|
| gpui-component `SyntaxHighlighter::new("elixir")` compiling its tree-sitter highlight queries on the UI thread during the first frame | ~90 | the same launch with `README.md` as the active file reaches s1 in 84–85 ms (= floor); with `account.ex` 174–175 ms, untrusted |
| Contention with the toolchain processes started at the same time (`elixir` probe, then BEAM for Expert and the formatter, vs llvmpipe's render threads) | ~30 | the same launch untrusted: 175 ms; trusted: 207 ms |
| Building the workspace UI and laying out its first frame (tree, tabs, editor, outline) | ~15–20 | `window_opened` − empty launch's; first frame − 90 ms compile |

Everything before the first frame is already prefetched: in `main()` the session is read,
the walk + outline, the active file's read and (trusted) the toolchain resolve start on
threads before GPUI initialises, and the workspace applies them synchronously. Before the
prefetch, tree and file arrived one to two frames after the first frame (s1 +60–70 ms).

## Findings

1. **The editor's highlighter compile dominates `ttw.s1` IDE overhead (~90 ms, per Elixir
   tab).** gpui-component's `SyntaxHighlighter::new` compiles the highlight/injection
   queries on every call with no cache, on the UI thread. Fix belongs with B-02 (editor
   integration): cache the compiled `Query` per language process-wide and build it on a
   background thread at startup (the language is known from the session before the window
   exists), or highlight the first screen from the cold scanner's tokens while it compiles.
   Expected: s1 ≈ floor + ~20 ms.
2. **`ttw.s4` warm has 43 ms of IDE overhead**: the formatter is cached (0.1 ms) at 197 ms,
   but `run.first_runnable` is marked on the UI thread, which is busy with the first frame
   (finding 1) until ~212 ms, then the result hop lands one frame later. Fixing finding 1
   removes most of it; marking readiness off the UI thread would remove the rest, but the
   Run button is a UI state, so the mark stays where the user can act.
3. **`ttw.s3` is Expert's own time** (IDE 3–5 ms: the 20 ms poll and the probe hop). Cold
   vs warm differ by ~1 s because cold deletes the project's `.expert/` and `_build/`.
   Expert answers `null` until its project build is done; the first useful answer is
   2.1–3.1 s after spawn even with its engine cached. Improving it means starting Expert
   earlier (it already starts as soon as the toolchain is resolved, 195 ms) or a faster
   server — out of the IDE's hands; the cold syntactic index (s2) covers navigation until
   then.
4. **The toolchain resolve (192 ms) gates s3 and s4.** It is one `elixir` probe process
   (BEAM boot). Caching the probe result per `PATH`/version file (C-01/C-03) would take
   ~190 ms off warm s3/s4.
5. **Locale trap:** with a non-UTF-8 locale `elixir` prints a latin1 warning that Expert
   0.2.6 cannot parse ("Failed to determine Elixir/OTP runtime for project"); the harness
   and nightly set `LANG=C.UTF-8`. C-04 should set `ELIXIR_ERL_OPTIONS=+fnu` (or a UTF-8
   `LANG`) for the Expert child.
6. **A floor-run crash fixed on the way:** exiting the process from a worker thread while
   the main thread rendered crashed (SIGSEGV) in ~1 of 40 runs under llvmpipe; the app now
   always quits from the UI thread.

## Windows (hosted runner, informational)

Demo workflow run <https://github.com/jwsinner/iridis/actions/runs/50224197468> (hosted
`windows-2025`, no GPU, no Elixir: `ttw.s3`/`s4` skipped; the packaged release binary via
`perf-e2e --exe`). p50 / p95 ms:

| Metric | p50 | p95 | ×floor |
|---|---:|---:|---:|
| `floor.ttw_s1` | 246.3 | 249.8 | |
| `floor.exec` | 28.3 | 34.8 | |
| `floor.ui` | 164.3 | 180.3 | |
| `floor.highlight` | 216.2 | 222.1 | |
| `launch.cold` (budget 500) | 189.4 | 241.1 | ok |
| `ttw.s1.cold` | 368.5 | 372.6 | 1.50 |
| `ttw.s2.cold` | 201.8 | 203.5 | |
| `ttw.s1.warm` | 371.4 | 374.1 | 1.51 |
| `ttw.s2.warm` | 205.1 | 210.3 | |

On this runner the floor is the highlight thread (216 ms, again dominated by the query
compile), not the window: finding 1 applies with more weight, and the ide-index highlighter
compile itself becomes the floor's long pole. `floor.exec` is 28 ms (process creation and
image loading on a hosted VM, Defender state unknown). The harness, the trace exit and the
GUI ran unchanged on Windows.

## Not covered

- macOS and Windows reference-machine numbers: founder, `perf/machines.md`.
- Page cache not dropped in cold runs (needs root).
- `ttw.s2` covers workspace sources only; deps indexing (C-02/C-04).
