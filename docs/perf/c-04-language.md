# C-04 language features: performance

Measured 2026-12-18 on the shared Linux machine (software rendering under Xvfb, run image
`iridis-linux-run:spike`), release builds. **base** is `main` a4b854c; **new** is
`ticket/c-04-language` after merging it. Fixtures: `library` (sample_bank), and
`umbrella-with-deps` for definition into `deps/`. Expert 0.2.6 from the test cache.

## Startup (`cargo xtask perf-e2e --exe … --runs 5`), two interleaved rounds

| Metric (p50, ms) | base r1 | new r1 | base r2 | new r2 |
|---|---:|---:|---:|---:|
| `floor.ttw_s1` | 87.4 | 85.8 | 85.1 | 85.8 |
| `launch.cold` (budget 500) | 89.4 | 92.1 | 89.9 | 89.7 |
| `ttw.s1.cold` | 107.5 | 107.6 | 109.6 | 110.8 |
| `ttw.s1.cold` ×floor | 1.23 | 1.25 | 1.29 | 1.29 |
| `ttw.s3.cold` (IDE share) | 3465.5 (2.5) | 3503.4 (2.6) | 3042.2 (5.3) | 3098.5 (6.1) |

No regression: the differences are within run-to-run noise. Expert's session now starts
with a waker instead of the 20/250 ms poll (ADR 0241), and the `ttw.s3` IDE share is
unchanged.

## Editor (`IRIDIS_PERF_EDIT`, ADR 0153)

Outside the project (no language client involved), two rounds each:

| Binary, round | 10k `edit.open` p50 / p95 | 10k `edit.input` painted p50 / p95 | 50k open p50 / p95 | 50k painted p95 |
|---|---:|---:|---:|---:|
| base 1 | 16.17 / 23.10 | 4.75 / 18.93 | 16.63 / 24.10 | 19.92 |
| new 1 | 18.32 / 25.70 | 2.82 / 13.29 | 19.64 / 20.83 | 11.22 |
| base 2 | 19.48 / 26.54 | 5.96 / 10.61 | 19.85 / 21.23 | 11.53 |
| new 2 | 17.60 / 25.79 | 6.13 / 9.90 | 8.73 / 21.65 | 12.45 |

Both binaries are equally noisy on this machine. Open p95 is over 16 ms for both (frame
pacing under Xvfb, as in `c-01-gui.md`). Input stays within a frame except base round 1's
p95.

**Inside a trusted project, with Expert** (`IRIDIS_PERF_EDIT_DIR=<project>/lib`, a 10k-line
file Expert syncs, 200 keystrokes at ~30 ms intervals):

| Round | painted p50 / p95 (ms) | LSP work in the keystroke p50 / p95 / max (µs) | per flush p50 / p95 / max (µs) | flushes | diagnostics in file |
|---|---:|---:|---:|---:|---:|
| 1 | 3.17 / 13.57 | 1.24 / 251 / 381 | 4.05 / 13.6 / 27 | 186 | (not recorded) |
| 2 | 3.32 / 12.88 | 1.37 / 263 / 445 | 4.09 / 12.4 / 21 | 189 | (not recorded) |
| 3 | 3.28 / 13.46 | 1.12 / 244 / 401 | 4.25 / 13.5 / 58 | 188 | 129 |
| 4 | 3.24 / 13.61 | 1.12 / 276 / 437 | 3.90 / 11.6 / 85 | 187 | 129 |

- **Per keystroke, without diagnostics: ~1.1–1.4 µs** (a flag check, the throttle timer at
  most once per 40 ms).
- **Per flush: ~4 µs p50** (reading the ide-doc log, building the incremental change,
  posting it to the session thread). Expert sees each edit within 40 ms.
- **With diagnostics in the file**, each keystroke also moves them and re-applies them to
  the editor, because gpui-base's editor clears its `DiagnosticSet` on every edit. With
  the generated file's 129 diagnostics that is ~250 µs p95 (~2 µs per diagnostic, mostly
  the editor's sum-tree rebuild). It is linear in the count, and the frame is unaffected
  (painted p95 13.5 ms, same as outside the project). Rounds 3–4 ran after the gutter
  merge was made linear (it was quadratic); the p95 did not move, so the cost is the
  re-push. Follow-up: a gpui-base API to keep diagnostics
  across edits (shift instead of reset) would remove it.

## Save to first diagnostics (`s2f.diag`)

Debug build with the in-app driver, library fixture, `account.ex` with one warning, six
saves in one session. The log line `s2f.diag: … drawn N ms after save (Expert …, IDE …)`
splits it at the moment the set reached the session thread:

| Save | total (ms) | Expert (ms) | IDE (ms) |
|---|---:|---:|---:|
| 1 | 275.0 | 260.3 | 14.7 |
| 2 | 256.3 | 244.2 | 12.1 |
| 3 | 271.2 | 256.5 | 14.6 |
| 4 | 268.8 | 253.8 | 15.0 |
| 5 | 249.8 | 243.3 | 6.5 |
| 6 | 247.2 | 246.9 | 0.3 |

The IDE's share (waking the UI thread, mapping, the editor, the Problems list, and the
frame that shows it) is 0.3–15 ms. Most of it is waiting for the next frame at 60 Hz. The
rest is Expert's compile. Two earlier runs with two diagnostics: 364 ms (IDE 24.9) and 262
ms (IDE 5.6).

## Other observations

- Crash recovery: after `kill -9` of Expert's process tree, the status bar showed the crash,
  and Expert was ready again 0.8 s later (first backoff 0.5 s, then initialize).
- Definition into `deps/` on `umbrella-with-deps` answered once Expert had built the
  project (under 3 minutes cold on this machine; the screenshot run waited 180 s).

## Checks run locally (no CI)

- Host: `cargo fmt --all --check`, workspace clippy and tests (excluding ide-ui),
  `cargo xtask check-hot`, `cargo deny check`, `cargo xtask matrix --check`.
- GUI Docker (after `cargo clean -p` of the workspace crates): `cargo clippy -p ide-ui
  --all-targets -- -D warnings` and `cargo test -p ide-ui` (31 passed, 1 ignored).
- Windows (`iridis-xwin:spike`, `cargo xwin clippy --target x86_64-pc-windows-msvc`):
  `-p ide-lsp -p ide-doc -p ide-hex --all-targets -D warnings` and `--no-deps -p ide-ui
  -D warnings` both pass. This is a compile check only. gpui's debug build uses placeholder
  shaders, so nothing has run on Windows.
