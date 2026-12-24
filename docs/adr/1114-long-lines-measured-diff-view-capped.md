# 1114 — Long lines: measured; the diff view shows lines over 10,000 characters shortened; a perf scenario proposed

**Status:** accepted. Lead note, 2026-12-24: both budgets were applied to `perf/budgets.toml` as proposed. `long-line-1mb` was added to `fixtures/manifest.toml` as kind `harness`, not `generated`: the edit benchmark builds it in memory, and `generated` entries must be elixir_gen specs with a pinned sha256.
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch K1, under spec §13.0 · **Tickets:** hardening K1; VSC-07 (im1), JB-07 (im3), ZED-07 and VIM-14 (im2) · **Related:** ADRs 0153, 0430, 0684, 1100

## Context
A minified asset (`priv/static/assets/app-<hash>.js` after `mix assets.deploy`), a
one-line JSON fixture or a log with megabyte lines freezes typing, scrolling, search
previews or diffs in other editors. The catalogue rated Iridis Unknown: no perf scenario
had a long line.

## Measurements
`IRIDIS_PERF_EDIT_LONG=<bytes>` is new in the in-app benchmark (ADR 0153). It puts a line of
that many bytes, a list literal `    _ = [0, 1, 2, …]`, in the middle of the generated
10,000-line file, where the cursor goes, and types at its end. With it, the benchmark also
times Compare with Disk on that file; the buffer differs by the typed text, on the long
line.

Setup: release builds, llvmpipe under Xvfb in `iridis-linux-run:spike`, 2026-12-24, runs
paired and alternating, with the load average taken before each run.

| Case | main | branch | Load |
|---|---:|---:|---|
| Typing, 10k lines, no long line: `input_work_frames_p95` (3 pairs) | 0.40, 0.39, 0.39 | 0.40, 0.39, 0.38 | 3.6–12.0 |
| Typing at the end of a 1 MB line: work p95, ms (2 pairs) | 16.60, 16.79 | 16.64, 16.22 | 1.3–3.0 |
| The same with Vim on (2 pairs) | 16.86, 15.37 | 16.40, 16.15 | 1.4–8.1 |
| Open of that file: `open_work_ms` p95 | 15.65, 14.21 | 16.51, 16.43 | 1.3–3.0 |

The branch with the long-line mode, one run per size:

| Line | Typing work p95 | Its draw p95 | Handlers p95 | Compare: UI stall, before → after the cap | Load |
|---|---:|---:|---:|---:|---|
| 250 KB | 8.88 ms | 6.75 ms | 2.39 ms | 234 ms → — | 17.7 |
| 1 MB | 14.51 ms | 12.68 ms | 2.24 ms | 903 ms → 17.6 ms | 13.3 / 21.8 |
| 2 MB | 18.02 ms | 15.53 ms | 2.51 ms | 1,685 ms → 19.3 ms | 9.1 / 15.6 |

What the measurements show:
- **Typing** grows linearly with the line's length, by about 4.5 ms per MB. All of the
  growth is in the frame's draw; our handlers stay at about 2.4 ms. The draw is gpui-base's
  layout of the edited line: it re-indexes a long line's cells whenever its text changes
  (`input/base/long_lines.rs`, an O(line) walk). It is linear, not quadratic, and it is
  the same on main. At 1 MB it is one frame; at 2 MB it is 1.1–1.2 frames.
- **Highlighting** is Immune. gpui-base skips lines over 10,000 bytes
  (`MAX_HIGHLIGHT_LINE_LENGTH`), so they are drawn plain.
- **Shaping** is windowed to the visible columns plus or minus 128 (`long_lines.rs`), so
  horizontal scrolling shapes about a screen's width.
- **Find in Files** is Covered. Previews are windowed to 256 bytes around the match
  (`ide-search` `long_lines_are_windowed`).
- **Vim** (VIM-14) is Covered. A 1 MB line costs the same with Vim on as off.
- **The diff view was Exposed.** gpui-component's `Diff` shapes the widest lines whole to
  size its columns, then lays out rows of full lines: about 0.85 ms per KB on the UI thread.

## Alternatives for the diff view

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Show lines over 10,000 bytes cut, with " …" and a header note; the patch copied and the staging keep the whole lines** | 17–19 ms worst stall at 1–2 MB | One function, before `DiffFile::parse` | The view says so: "1 line over 10,000 characters is shortened here" | A change past 10,000 characters isn't visible in this view; Copy as Patch has it |
| B. Refuse to diff files with long lines | Nothing to draw | Small | The user can't see any change in the file | Loses the short lines' diff too |
| C. Patch gpui-component to measure by cell count | Ideal | A fork to keep | Full lines | We don't fork gpui-kit (ADR 0433) |
| D. Soft wrap long lines (`Diff::soft_wrap`) | Wrapping still lays out the whole line | — | A 1 MB line becomes thousands of rows | No better |

## Decision
- **The diff view: A.** `LONG_LINE` is 10,000 bytes, the editor's own highlighting cap.
  The same cap applies to the git and disk-conflict diffs (`from_diff`) and to commits
  (`from_commit`).
- **Typing:** no change. It is linear and within a frame at 1 MB. The cost is in gpui-base,
  which would have to re-index only the changed part of a long line (upstream, below).

## Proposed perf scenario (for the lead; `perf/budgets.toml` and `fixtures/manifest.toml` are protected)

```toml
# perf/budgets.toml. Typing at the end of a 1 MB line in the 10k-line file (ADR 1114):
# IRIDIS_PERF_EDIT=<out> IRIDIS_PERF_EDIT_LINES=10000 IRIDIS_PERF_EDIT_LONG=1000000,
# `files[0].input_work_frames_p95`. 2026-12-24, llvmpipe: 0.97–1.01 at load 1.3–3.0.
[[budget]]
metric = "edit.input"
fixture = "long-line-1mb"
percentile = 95
unit = "frames"
threshold = 1.5

# The same run's Compare with Disk, `files[0].compare.max_stall_ms`: 17.6 ms after the
# cap (903 ms before). JB-07's target: the UI thread never blocked over 100 ms.
[[budget]]
metric = "diff.open_stall"
fixture = "long-line-1mb"
percentile = 100
unit = "ms"
threshold = 100.0
```

```toml
# fixtures/manifest.toml (generated in memory by the benchmark, like large-file-10k)
[[fixture]]
name = "long-line-1mb"
kind = "generated"
generator = "perf_edit with_long_line v1 over elixir_gen v1"
seed = 10000
lines = 10001  # large-file-10k's lines and the long one
file = "large_10000.ex"
spec = "ADR 1114: VSC-07, JB-07, ZED-07"
description = "large-file-10k with a 1 MB list literal as line 5,000"
licence = "LicenseRef-Proprietary (Iridis)"
size = "1.24 MB (the 10k-line file and a 1 MB line)"
budgets = ["edit.input", "diff.open_stall"]
produced_by = "IRIDIS_PERF_EDIT_LONG=1000000 (in memory; no file to fetch)"
```

`diff.open_stall` is a new metric name. `cargo xtask perf check-budgets` checks the
entries' form; run it after adding them.

## Consequences
- **Test:** `diff_view::tests::long_lines_are_shortened_in_the_view_only` (the patch and
  the staged diff are whole, the view is cut, cuts are at character boundaries). The perf
  evidence is the table above: main stalled for 0.9 s at 1 MB, the branch for 17.6 ms.
- **Upstream, worth filing with gpui-kit** (not filed; GitHub is read-only for us):
  - gpui-base re-indexes the whole of a long line on every edit to it;
  - gpui-component's `Diff` shapes its widest lines whole to measure the column width.
- **Not measured here:** vertical scrolling through a file of many long lines, which is
  windowed per line, and readable output (`ide-output`) with megabyte lines.
