# P-08 — Large-file work on the UI thread: open and whole-file edits

Ticket P-08 · Budgets: `edit.open` (`large-file-10k`, p95 ≤ 16 ms), `edit.input` · Crates:
`ide-ui`, `ide-index` · Decisions:
- [ADR 0430](../adr/0430-edit-open-breakdown-and-the-frame-pacer.md): where `edit.open` goes; the 160-line first-screen parse; **proposed** budgeting of the open's work (exact `perf/budgets.toml` text);
- [ADR 0431](../adr/0431-detached-reparse-for-bulk-edits.md): bulk edits reparse off the UI thread;
- [ADR 0432](../adr/0432-regions-for-undo-redo-and-replace.md): undo, redo and project replace as regions;
- [ADR 0433](../adr/0433-gpui-kit-batched-edits-shim-not-fork.md): gpui-kit's batched edit is crate-private, so we keep the shim and recommend it upstream;
- [ADR 0434](../adr/0434-bulk-edit-frames-and-the-present.md): the stalls over 16.7 ms that remain are GPUI's present (idle control);
- [ADR 0435](../adr/0435-depcache-open-cached-sort-codegen.md): one instruction-count change that is codegen only; **proposed** waiver.

> Agent measurements, informational (tickets §3.5). Machine: i7-11850H (8C/16T), 32 GiB,
> Ubuntu 24.04, Linux 6.8. Docker `iridis-linux-run:spike` with Xvfb 1440×900×24 and
> Mesa 25.2.8. Release builds. **software** = lavapipe; **Intel** = Mesa ANV on the UHD
> iGPU, presenting through `MESA_VK_WSI_DEBUG=sw` (ADR 0331).
> - **main** = `e2445f2` plus this ticket's instrumentation only (`perf_edit.rs` and the
>   per-handler timing hooks). **P-08** = this branch.
> - Both builds ran in one container per round, alternating which went first. The driver
>   is `IRIDIS_PERF_EDIT` (ADR 0153, extended here).
> - The host is shared with two other lanes. Load averages, 1 min, per set: acc1 5.5–38.0; acc2 3.4–22.0; acc3 3.7–22.5; acc4 0.8–14.4.

## Where `edit.open` goes

`edit.open` is open request → the end of the first highlighted paint (ADR 0153). The
driver now splits it into parts:
- **queue:** request → the background load starts;
- **read** and decode;
- **copy:** the editor's text copy;
- **parse:** the first-screen parse;
- **hop:** the load is done → the UI thread has it;
- **insert:** the tab and gpui-kit's `EditorState`;
- **wait:** inserted → the next frame starts;
- **draw:** frame start → the editor's paint end.

It also measures the frame tick's period (`pacer_ms`) and the same open for a two-line
file (`floor_open_*`). **work** = the open without the wait.

**10k-line file** (medians of the rounds' p95 unless noted):

| Renderer | Build | Rounds | p50 | **p95** (median; range) | rounds ≤ 16 ms | work p95 | load p95 | insert p95 | wait p95 | draw p95 | 2-line floor p95 |
|---|---|---:|---:|---|---:|---:|---:|---:|---:|---:|---:|
| software | main | 14 | 19.1 | **25.7**; 16.8–29.1 | 0 | 12.8 (4.9–14.9, 7 rounds) | 6.4 | 0.3 | 14.7 | 6.0 | 17.2 |
| software | P-08 | 14 | 13.2 | **20.5**; 16.4–25.8 | 0 | 10.0 (4.2–12.8, 7 rounds) | 2.8 | 0.3 | 13.6 | 6.2 | 16.8 |
| intel | main | 14 | 15.8 | **23.9**; 18.3–27.9 | 0 | 14.0 (7.2–16.3, 7 rounds) | 6.6 | 0.3 | 14.1 | 6.4 | 14.5 |
| intel | P-08 | 14 | 14.0 | **20.6**; 10.1–26.6 | 2 | 10.1 (4.2–14.1, 7 rounds) | 3.3 | 0.3 | 14.0 | 5.8 | 14.4 |

**Parts** (p50, medians of rounds), ms:

| Renderer | Build | queue | read | copy | parse | hop | insert | draw | draw, 2-line file |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|
| software | main | 0.15 | 0.29 | 0.08 | 4.12 | 0.06 | 0.28 | 4.71 | 2.37 |
| software | P-08 | 0.12 | 0.21 | 0.09 | 1.45 | 0.05 | 0.22 | 4.13 | 2.38 |
| intel | main | 0.11 | 0.27 | 0.14 | 3.85 | 0.03 | 0.27 | 4.16 | 2.20 |
| intel | P-08 | 0.11 | 0.19 | 0.12 | 1.52 | 0.06 | 0.24 | 4.17 | 1.98 |

What this shows:
- **The open itself is not the problem.** P-08's work p95 is 10.0–10.1 ms (median of
  rounds) and under 16 ms in every round on both renderers (worst 14.1 ms; main's worst
  16.3).
- **Load.** It runs entirely on the background executor. It went from ~4.4 to ~2.1 ms
  p50, because the first-screen parse went from 400 to 160 lines: 3.9–4.1 → 1.5 ms
  (ADR 0430). Read, copy, queue and hop are ≤ 0.3 ms each. The rope is built inside
  insert, which takes ≤ 0.4 ms.
- **Draw.** A 10k-line file's first frame draws in ~4 ms p50 against ~2 ms for a
  two-line file: about 45 more lines to shape and paint. Highlighting the visible lines is
  ~0.2 ms of that (`highlight.window_60_lines`, 702k Ir). Soft wrap is already off
  (ADR 0150).
- **The miss is the wait for GPUI's frame tick.** GPUI draws only on its X11 refresh timer
  (16.0 ms here, `pacer_ms`). Nothing public draws now: `schedule_frame` is a no-op on
  X11 and `present` is private. A tab that is ready at a random phase of the tick waits
  U[0, 16] ms, so p95 ≥ ~15 ms + draw. The two-line file's open, with almost no work, has
  p95 14.4–17.2 ms (median of rounds). That is the budget.
- **Proposal.** ADR 0430 proposes budgeting the open's work and reporting the wait beside
  it. That puts the request-to-paint metric on the same footing as `edit.input`, which is
  already measured as frames of work. The threshold is unchanged; the proposal is the
  lead's call. Until then, the request-to-paint p95 is reported as measured above: 20.5
  and 20.6 ms against main's 25.7 and 23.9 (3–5 ms lower). It is within 16 ms in only
  2 of 28 rounds, those where the tick's phase happened to be favourable.

### Timeline of one 10k open (P-08, lavapipe, p50 values)
```
request ─ queue 0.1 ─ read 0.2 ─ copy 0.1 ─ parse(160 lines) 1.4 ─ hop 0.05     [background]
        ─ insert 0.2 ─────────── wait for the tick (U[0,16], p50 ~5.4) ─── draw ~4.1 ─ painted
                                                                    [UI thread: insert, draw]
```

## Whole-file edits

The scenario is the 10k-line file, disturbed like `ide-lsp`'s `format_overhead`
example: indentation removed on 5 lines in 15, and `", "` doubled on 2. On it the driver:
- runs a whole-file reformat (2,863 hunks, planned off the UI thread, applied through
  `apply_reformat`);
- then ctrl-z and ctrl-y;
- then a project replace of `Generated.` → `Gen.` in the file (387 hunks, B-05's
  `apply_file_plan`) and its undo;
- and an idle control.

Recorded for each:
- the handler's time on the UI thread;
- every UI-thread stall over 2 ms in the next 1.5 s, from a 1 ms heartbeat;
- for the later sets, each stall split into our work and the rest (ADR 0434);
- when the background parse is exact again (`settled`).

**Where main's time went** (per-handler parts): the highlighter's reparse was 48–50 ms of
the reformat's 50–54 ms on a quiet host. That is one span reparse, because 2,863 regions
were over the old 256 cap. gpui-kit's `replace` took ~3–4 ms and `on_edits` 0.1 ms. Then
the pause handler took 8–15 ms (symbols, outline and folds on the UI thread). Undo and
redo were whole-span reparses with no regions at all. Project replace sent no hint.

**The handler on the UI thread** (14 rounds per renderer; median and range), ms:

| Edit | sw main | sw P-08 | Intel main | Intel P-08 | P-08 settled (sw / Intel) |
|---|---|---|---|---|---|
| reformat | 73.2 (51.1–148.6) | 5.4 (4.7–10.9) | 60.0 (49.9–111.6) | 6.5 (4.5–10.4) | 46.9 / 62.4 |
| undo | 69.6 (56.2–124.1) | 7.9 (4.6–9.5) | 59.1 (55.5–120.1) | 5.4 (4.5–11.6) | 73.2 / 91.0 |
| redo | 53.2 (46.7–102.4) | 7.0 (4.6–38.5) | 55.0 (46.4–101.8) | 5.2 (4.2–9.1) | 79.2 / 56.3 |
| replace | 73.1 (45.9–102.3) | 6.0 (3.6–7.5) | 49.9 (45.8–103.1) | 3.9 (3.5–7.3) | 42.0 / 48.5 |
| replace_undo | 66.9 (45.7–104.6) | 5.8 (3.5–6.4) | 56.5 (45.9–105.7) | 3.7 (3.3–7.4) | 30.0 / 33.3 |

**Stalls, split into our work and the rest** (7 rounds with the split, from sets acc3 and acc4; ranges over rounds), ms:

| Renderer | Build | Edit | handler | max work in a stall | max rest of a stall | longest stall | stalls > 16.7 ms in 1.5 s (median) |
|---|---|---|---|---|---|---|---:|
| intel | main | reformat | 51.0–111.6 | 52.6–114.2 | 15.5–23.7 | 72.6–128.8 | 3 |
| intel | main | undo | 55.5–120.1 | 57.3–122.2 | 16.0–39.2 | 68.2–129.5 | 10 |
| intel | main | redo | 46.7–98.8 | 48.5–102.2 | 15.0–38.8 | 54.5–131.2 | 13 |
| intel | main | replace | 46.0–103.1 | 47.9–107.0 | 14.3–32.6 | 54.1–119.6 | 9 |
| intel | main | replace_undo | 46.1–105.7 | 47.8–109.2 | 9.5–27.2 | 52.6–136.4 | 3 |
| intel | main | idle | – | 1.2–6.2 | 16.6–43.5 | 17.7–46.5 | 14 |
| intel | P-08 | reformat | 4.6–10.4 | 4.6–14.7 | 15.4–32.6 | 16.8–34.1 | 3 |
| intel | P-08 | undo | 4.6–11.6 | 6.6–15.5 | 16.2–50.6 | 17.3–53.4 | 10 |
| intel | P-08 | redo | 4.2–9.1 | 5.8–12.5 | 24.1–39.8 | 25.2–41.8 | 18 |
| intel | P-08 | replace | 3.7–6.8 | 3.9–14.5 | 17.0–28.2 | 18.8–31.6 | 12 |
| intel | P-08 | replace_undo | 3.3–7.1 | 3.6–7.8 | 15.1–26.3 | 18.8–32.1 | 3 |
| intel | P-08 | idle | – | 1.2–5.1 | 16.2–39.8 | 17.6–45.0 | 15 |
| software | main | reformat | 56.2–93.7 | 57.6–96.9 | 3.7–11.9 | 60.9–106.2 | 1 |
| software | main | undo | 56.2–77.4 | 58.0–79.8 | 4.4–7.6 | 61.3–84.2 | 2 |
| software | main | redo | 46.7–73.0 | 48.5–75.3 | 4.3–15.6 | 52.5–81.6 | 1 |
| software | main | replace | 45.9–94.3 | 47.8–98.2 | 5.0–19.2 | 52.0–117.5 | 2 |
| software | main | replace_undo | 45.7–99.1 | 47.4–102.5 | 4.3–18.2 | 50.6–113.8 | 1 |
| software | main | idle | – | 1.3–2.4 | 4.2–9.1 | 5.4–11.4 | 0 |
| software | P-08 | reformat | 4.7–10.8 | 4.8–13.5 | 4.0–53.1 | 6.2–55.7 | 0 |
| software | P-08 | undo | 4.6–9.5 | 4.8–13.6 | 4.2–26.4 | 6.0–29.0 | 3 |
| software | P-08 | redo | 4.6–38.5 | 4.7–41.7 | 7.5–30.6 | 9.2–54.0 | 9 |
| software | P-08 | replace | 3.6–7.5 | 3.7–12.2 | 6.8–24.9 | 8.8–36.8 | 5 |
| software | P-08 | replace_undo | 3.5–6.4 | 3.9–9.5 | 3.9–30.5 | 5.7–40.0 | 3 |
| software | P-08 | idle | – | 1.3–5.9 | 4.1–23.7 | 5.2–26.0 | 0 |

**Our parts in P-08**, longest single call over all rounds, ms:

| Renderer | Edit | highlighter | on_edits | pause | install |
|---|---|---:|---:|---:|---:|
| software | reformat | 2.1 | 0.2 | 1.0 | 4.0 |
| software | undo | 3.2 | 3.4 | 1.2 | 4.3 |
| software | redo | 4.6 | 0.5 | 2.1 | 3.9 |
| software | replace | 0.8 | 0.3 | 1.1 | 0.2 |
| software | replace_undo | 0.8 | 0.3 | 1.0 | 1.5 |
| intel | reformat | 3.7 | 0.2 | 1.0 | 5.1 |
| intel | undo | 4.2 | 0.6 | 1.9 | 4.1 |
| intel | redo | 4.2 | 0.5 | 1.1 | 0.2 |
| intel | replace | 0.9 | 0.2 | 2.7 | 0.3 |
| intel | replace_undo | 0.8 | 0.8 | 1.0 | 0.2 |

What changed (ADRs 0431, 0432):
- The edit's text, line index and tree move in one pass on the UI thread: 0.44–0.68 ms
  for 2,976 edits. Exact near the view, one small tree edit per run outside it.
- The reparse, symbols, folds and outline run on a worker. Its result is installed by a
  pointer swap, and the replaced tree is dropped off-thread.
- Undo and redo find their regions in a ring of recent bulk edits and their inverses.
  Project replace sends the same hint.
- The handler is now **3.3–11.6 ms** (one redo outlier at 38.5 ms, at load ~17, in
  gpui-kit's replay). Of that, our highlighter is ≤ 4.6 ms, `on_edits` ≤ 3.4 ms and the
  pause handler ≤ 2.7 ms. The rest is gpui-kit's `replace` or replay (ADR 0433). The
  background parse's install handler took ≤ 0.3 ms in 49 of 56 edits and 1–5 ms in 7.
- Highlighting near the view is right immediately. The rest of the file, symbols, the
  outline and the bracket pair are right after `settled`.

### Against the acceptance (no UI-thread frame over 16.7 ms on Intel)
- **The edit's own work** (handler + gpui-kit + the frame's draw) is under 16.7 ms in
  every stall, on both renderers, with one exception: a lavapipe redo at 41.7 ms. That was
  gpui-kit's replay in a round at load ~17; our parts in it were under 5 ms.
- **The present.** The longest stalls are still over 16.7 ms on Intel (and often on
  lavapipe). The rest part is GPUI's present: the sw WSI copy-back on Intel, raster on
  lavapipe. The idle control, with no edit at all, has stalls of the same size and more
  of them over 16.7 ms.
- **The literal criterion.** It cannot hold under this harness's Intel path even for an
  idle window (ADR 0434). Present off the main thread is ADR 0392's upstream
  recommendation 1. A DRI3 X server would let the GPU present directly; that is suggested
  to the lead.

### Frame timeline of a reformat (P-08, Intel, quiet host, acc4 r1)
```
t=0     handler 4.6 ms (highlighter 0.9, on_edits 0.04, gpui-kit's replace ~3.6)
        ─ frame: draw 1.3 ms + the rest 15.5 ms (present; an idle frame's was 16.9)
        ─ pause handler 0.5 ms (no symbols while interpolated)
t≈37ms  background parse installed (0.07 ms), folds and outline from the worker; a frame
```

## No regression

**`edit.input`** (200 keystrokes mid-file; medians of the rounds' p95, ms; `work` = handled + that frame's draw):

| Renderer | Build | 10k work | 10k handled | 10k painted | 50k work | 50k handled |
|---|---|---:|---:|---:|---:|---:|
| software | main | 6.3 | 1.6 | 13.0 | 10.3 | 5.7 |
| software | P-08 | 6.0 | 1.5 | 13.1 | 10.1 | 5.4 |
| intel | main | 5.3 | 1.5 | 17.6 | 10.0 | 5.3 |
| intel | P-08 | 5.6 | 1.6 | 17.0 | 9.6 | 4.7 |

`edit.input` is not worse. P-08's medians are within the rounds' spread of main's on
both renderers. The keystroke path is unchanged:
- `keystroke_editor_path`: +0.01% Ir;
- `reparse_deferred_one_char.fixture_large_file_10k`: −0.00% Ir;
- an empty `recent` ring and no pending reparse cost one branch each.

**50k-line open** (medians of the rounds' p95, ms):

| Renderer | Build | p95 | load p95 | draw p95 | wait p95 |
|---|---|---:|---:|---:|---:|
| software | main | 28.7 | 7.8 | 10.2 | 12.1 |
| software | P-08 | 29.7 | 4.8 | 13.8 | 13.6 |
| intel | main | 25.0 | 7.1 | 9.6 | 13.3 |
| intel | P-08 | 22.3 | 4.2 | 10.4 | 12.6 |

The 50k-line file is not budgeted. Its load p95 is 4.2–4.8 ms (main: 7.1–7.8; first
screen only). Its first frame's draw grows with the line count: ~6 ms p95 at 10k lines,
10–14 ms at 50k. P-08 does not change the draw. The draw was not broken down further
here; soft wrap is already off (ADR 0150). The lavapipe p95 (29.7 against 28.7) is
within the rounds' spread: the wait and draw parts moved, not the load.

**Startup.** `launch-empty` and `ttw-library-cold`, the latter cut at
`index.syntactic_ready`. 10 runs per cell, 3 interleaved rounds per renderer, at load
2–3. Medians of the rounds' p50 / p95, ms:

| Renderer | Build | `launch.cold` | `ttw.s1.cold` | `ttw.s2.cold` |
|---|---|---|---|---|
| software | main | 75.2 / 77.7 | 77.9 / 81.3 | 71.8 / 75.2 |
| software | P-08 | 75.6 / 83.3 | 77.8 / 83.0 | 71.7 / 76.8 |
| intel | main | 40.7 / 45.6 | 43.2 / 45.7 | 37.1 / 38.4 |
| intel | P-08 | 40.7 / 43.3 | 42.7 / 44.1 | 36.6 / 37.9 |

Nothing on the startup path changed. The p95 differences are single runs.

**Instruction counts** (`cargo xtask bench instr --package ide-index`, head vs `e2445f2`):

| Benchmark | Base (Ir) | Head (Ir) | Change | |
|---|---:|---:|---:|---|
| `ide-index::instr_depcache::depcache::open_cached.library_plus_8_deps` | 2,296,222 | 2,325,550 | +1.28% | **REGRESSED** |
| `ide-index::instr_depcache::depcache::open_fresh.library_plus_8_deps` | 8,740,302 | 8,739,166 | -0.01% | ok |
| `ide-index::instr_index::index::bulk_detached.reformat_10k` | – | 4,469,942 | – | new |
| `ide-index::instr_index::index::bulk_disjoint_deferred.reformat_10k` | – | 318,273,299 | – | new |
| `ide-index::instr_index::index::bulk_many_deferred.reformat_10k` | – | 427,415,936 | – | new |
| `ide-index::instr_index::index::extract.whole_3k` | 6,944,561 | 6,944,561 | +0.00% | ok |
| `ide-index::instr_index::index::highlight.heex_component` | 190,885 | 190,881 | -0.00% | ok |
| `ide-index::instr_index::index::highlight.window_60_lines` | 702,302 | 702,306 | +0.00% | ok |
| `ide-index::instr_index::index::highlight_cold.first_screen_3k` | 654,431 | 654,443 | +0.00% | ok |
| `ide-index::instr_index::index::keystroke_editor_path.fixture_parse_3k` | 6,995,050 | 6,995,871 | +0.01% | ok |
| `ide-index::instr_index::index::reparse_deferred_one_char.case_heavy_1000` | 7,286,194 | 7,286,172 | -0.00% | ok |
| `ide-index::instr_index::index::reparse_deferred_one_char.fixture_large_file_10k` | 1,937,062 | 1,937,040 | -0.00% | ok |
| `ide-index::instr_index::index::reparse_deferred_one_char.fixture_parse_3k` | 974,565 | 974,543 | -0.00% | ok |
| `ide-index::instr_index::index::reparse_deferred_one_char.middle_3k` | 582,554 | 582,532 | -0.00% | ok |
| `ide-index::instr_index::index::reparse_one_char.fixture_parse_3k` | 1,680,550 | 1,680,530 | -0.00% | ok |
| `ide-index::instr_index::index::reparse_one_char.middle_3k` | 1,036,894 | 1,036,874 | -0.00% | ok |
| `ide-index::instr_scan::scan::scan_file.generated_3k` | 3,612,472 | 3,612,472 | +0.00% | ok |
| `ide-index::instr_scan::scan::scan_library.sample_library` | 758,318 | 758,302 | -0.00% | ok |
| `ide-index::instr_scan::scan::tokenize_file.generated_3k` | 2,021,881 | 2,021,881 | +0.00% | ok |

The one change over 1% (`open_cached`) is in code P-08 does not touch. It comes from codegen, as ADR 0435 shows with a per-function Callgrind diff, and the ADR proposes a waiver. The three new `bulk_*` benches cover ADR 0431's paths: detaching 2,976 edits costs 4.5 M Ir, against 318 M for the disjoint deferred reparse and 427 M for the per-edit one.

## Reproduce
```sh
# Release builds of main (+ this instrumentation) and P-08, then per binary, under Xvfb:
IRIDIS_DATA_DIR=$(mktemp -d) IRIDIS_PERF_EDIT=out.json IRIDIS_PERF_EDIT_LINES=10000,50000 \
  iridis fixtures/library          # VK_ICD_FILENAMES=…/lvp_icd.json (software) or
                                   # …/intel_icd.json + MESA_VK_WSI_DEBUG=sw (Intel)
# Only the bulk edits: add IRIDIS_PERF_EDIT_BULK_ONLY=1 (and IRIDIS_PERF_EDIT_LINES=10000).
# JSON: open_ms / open_work_ms / open_{load,insert,draw,queue,read,copy,parse,hop,wait}_ms,
# floor_open_*, pacer_ms, input_*, bulk.{reformat,idle,undo,redo,replace,replace_undo}.
cargo bench -p ide-index --bench instr_index      # bulk_detached / _disjoint_deferred / _many_deferred
cargo test -p ide-index --test incremental        # detached reparse against fresh parses
```
