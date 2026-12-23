# 0784 — Editor groups perf: how `edit.input`, `edit.open` and `ttw.s1` were measured with 1 and 3 groups, and the results

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for B-08, under spec §13.0 · **Tickets:** B-08 · **Related:** ADRs 0153, 0430, 0771, 0773, 0775

## Context
B-08's budgets: `edit.input` and `edit.open` unchanged, `ttw.s1` unchanged with a restored
split, measured as paired main/branch runs on both renderers with 1 and with 3 groups.
Inactive groups must not re-render on keystrokes. `perf/*.toml` is lead-only.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. New perf-e2e scenarios with groups | the real harness | needs `perf/e2e.toml` changes (lead-only), and Expert for the warm scenario's exit points | — | not runnable in the run image, which has no Elixir |
| B. Groups as modes of the existing in-app driver (`IRIDIS_PERF_EDIT_GROUPS`) plus a restore hook (`IRIDIS_PERF_GROUPS`), with paired launches in one container | same metrics as `edit.input`/`edit.open`, same code path; counts the inactive groups' renders and checks the views stay in sync | no protected file touched | — | the pairing script is not committed |

## Decision
B.

- **`IRIDIS_PERF_EDIT_GROUPS=3`**: before typing, the driver opens two 2,000-line files and
  puts them in two more groups side by side, with the measured file focused.
  **`=3same`**: the measured file is in all three (one owner, two mirrors).
  - The report adds `groups`, `same_file`, `inactive_group_renders` (renders of unfocused
    groups during the 200 keystrokes), `views`, `views_in_sync` (each view's rope equals the
    document after the typing pause) and `view_resyncs`.
- **`IRIDIS_PERF_GROUPS=n`** (2–4): once `ttw.s1` is reached, the app splits until there
  are `n` groups. The session then saves that layout, and the next launch restores it.
- **Setup:**
  - release builds of main d337e41 and the branch, Docker `iridis-linux-run:spike`, Xvfb;
  - llvmpipe, and Intel UHD (TGL GT1, ANV with `MESA_VK_WSI_DEBUG=sw`);
  - a fresh data folder per launch.
- **`edit.input`/`edit.open`:** 6 rounds per renderer, each with main, branch at 1 group,
  branch at 3 groups and branch at 3 groups of one file. The order is reversed every other
  round. Medians over the rounds, in ms (frames for "frames p95").
- **`ttw.s1` with a restored split:** each binary is first run twice with
  `library/lib/sample_bank/account.ex`. For the branch at 3 groups that run has
  `IRIDIS_PERF_GROUPS=3`, so the session holds three groups. Then 20 rounds per renderer,
  in alternating order: a copy of that data folder, launch with the folder only, quit at
  `editor.file_visible`. The trace shows `workspace.session_read` and `workspace.restored`
  before `editor.file_visible`.

## Results

**`edit.input` and `edit.open`, llvmpipe** (load 0.8–19, median 2.2):

| | work p50 | work p95 | handled p95 | painted p95 | frames p95 | lost | open p95 | open work p95 | inactive renders | views in sync | resyncs |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|---:|
| main, 1 group | 5.22 | 6.04 | 2.06 | 10.62 | 0.36 | 0 | 22.08 | 11.16 | – | – | – |
| branch, 1 group | 5.35 | 6.15 | 2.07 | 10.35 | 0.37 | 0 | 22.31 | 10.77 | 0 | yes | 0 |
| branch, 3 groups (3 files) | 5.40 | 6.12 | 2.04 | 6.38 | 0.37 | 0 | 21.71 | 10.93 | 2 | yes | 0 |
| branch, 3 groups (one file) | 8.12 | 8.89 | 2.07 | 9.55 | 0.53 | 0 | 22.10 | 10.01 | 404–408 | yes (3 views) | 0 |

**Intel UHD** (load 0.5–2.7):

| | work p50 | work p95 | handled p95 | painted p95 | frames p95 | lost | open p95 | open work p95 | inactive renders | views in sync | resyncs |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|---:|
| main, 1 group | 4.96 | 5.64 | 1.92 | 15.26 | 0.34 | 0 | 21.01 | 9.76 | – | – | – |
| branch, 1 group | 5.15 | 5.83 | 1.95 | 13.35 | 0.35 | 0 | 19.92 | 10.50 | 0 | yes | 0 |
| branch, 3 groups (3 files) | 5.12 | 5.83 | 1.92 | 11.12 | 0.35 | 0 | 19.27 | 10.36 | 2 | yes | 0 |
| branch, 3 groups (one file) | 7.88 | 8.69 | 2.02 | 9.51 | 0.52 | 0 | 20.30 | 9.75 | 406–408 | yes (3 views) | 0 |

- All 48 runs typed the same text (one buffer hash).
- With 1 group and with 3 groups of different files, `edit.input` is within 0.2 ms of main
  at p95, and `edit.open`'s work p95 within 0.8 ms (budget 16 ms).
- The 2 inactive renders are the first keystroke's: the file turns dirty, `Editors`
  notifies, and each other group repaints once (ADR 0773).
- One file in three groups costs about 2.7 ms more per keystroke. The two mirrors replay
  the edit and repaint, about 400 renders for 200 keys. That is still 0.53 frames at p95
  (budget 1.0). This is the price of two more visible views of the text being typed.

**`ttw.s1` with a restored split** (`launch` → `editor.file_visible`, 20 pairs, ms):

| Renderer | main p50 | branch p50, 1 group | branch p50, 3 groups restored | branch − main, median of pairs (1 / 3 groups) | branch slower (1 / 3 groups) |
|---|---:|---:|---:|---:|---:|
| llvmpipe (load 0.2–0.3) | 78.78 | 78.77 | 78.52 | +0.39 / +0.04 | 11/20 / 11/20 |
| Intel UHD (load 3.1–3.5) | 45.96 | 46.29 | 45.58 | +0.24 / −0.21 | 12/20 / 7/20 |

Unchanged: the restored file shows in the first frame with three groups as with one.

## Reasoning
1. Performance: the driver measures exactly what the budgets name, with the groups present.
   Paired, order-swapped rounds cancel the shared machine's load.
2. Developer experience: two environment variables, documented in `perf_edit.rs` and
   `perf.rs`; nothing in `perf/` changes.
3. UI polish: no difference.

## Consequences
- No budget change is proposed. If the lead wants groups in the suite, a future
  `edit.input` variant could run with `IRIDIS_PERF_EDIT_GROUPS=3` against the same 1-frame
  budget. That needs a `perf/e2e.toml`/`budgets.toml` change, which is the lead's call.
- The first measurement found leaked caret timers repainting unfocused groups (40
  renders). The fix is in ADR 0773.
