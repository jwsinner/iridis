# Phase E — runtime workspace: refresh cost, helper overhead, inspector latency

Tickets E-01..E-05 · Budgets: proposed in ADR 0297 (`runtime.refresh.incremental`,
`runtime.refresh.full`, `runtime.state`) · Crates: `ide-runtime`, `helper/` · Decisions:
ADRs 0290–0297

**Machine (Tier 0, informational per tickets §3.5):** Intel i7-11850H, 8 cores / 16 threads,
32 GiB RAM, NVMe; Ubuntu, Linux 6.8; rustc 1.100.1; OTP 29.2 / Elixir 1.20.5. Shared with
other agents' builds and an Expert language server (load average 6–17 during the runs);
governor not pinned: wall-clock numbers carry ±10–30% noise. Instruction counts are exact.

Reproduce (one cell's `elixir`/`erl` first on `PATH`):

```text
IRIDIS_ELIXIR_TESTS=1 cargo test --release -p ide-runtime --test phase_e -- --ignored --nocapture
cargo xtask bench instr --no-base --package ide-runtime
```

## Workload

A copy of `fixtures/otp` (the fixture is protected; the copy is compiled into the test's
temp directory) run as `mix run --no-halt tests/support/lab.exs` through `RuntimeRun`,
instrumented. `OTP_LAB_WORKERS=10000` gives `OtpLab.WorkerSup` 10,000 idle GenServer
workers, ~10,100 processes in the VM. The lab script's status loop reads only cheap facts
(no signal-path `process_info`, no supervisor calls), so it does not disturb the stamps.

Refresh kinds, each from one host thread, request to applied model:

- **Tree, full:** a new `SupervisionTree`, `refresh_tree(.., ExpandPolicy::All)`:
  APPLICATIONS, then CHILDREN for all 11 supervisors (the 10,000-child one lists 500).
- **Tree, incremental:** the same tree refreshed again (every supervisor unchanged).
- **Processes, full:** PROCESSES for all, 2,000 rows (limit), decoded and applied to a new
  `ProcessTable`.
- **Processes, incremental:** `refresh_processes` on a table that already holds the rows.

## Results (release host build, 15 refreshes per kind, three runs)

| Refresh | p50 | p95 | On the wire |
|---|---|---|---|
| Tree, full | 2.4–2.8 ms | 4.4–4.5 ms | 46 + 500 child rows |
| Tree, incremental | **0.22–0.25 ms** | 2.0–2.4 ms | 11 "unchanged" answers |
| Processes, full | 6.1–8.7 ms | 7.8–11.7 ms | 2,000 rows (~324 KB) |
| Processes, incremental | **1.52–1.60 ms** | 1.88–2.12 ms | ~1 row per refresh |
| Host apply of a full 2,000-row answer (after decode) | 68–80 µs | | |

The first incremental answer after 15 full reads by another request resent all 2,000 rows
(each full read costs every listed process one reduction, ADR 0292); the steady state
follows. Debug host builds: full processes p50 26–34 ms, incremental 3.9–4.3 ms (host decode
is unoptimised there).

A-12's 500-process refresh (`helper_elixir::refresh_500_process_fixture`, release, one full
refresh each time): p50 2.27 ms, max 4.18 ms (A-12 recorded 3.33–3.60 ms on a quieter day).

### Inside the helper (scratch microbenchmarks, `timer:tc`, 10,000-worker VM)

| Operation | Full | Incremental |
|---|---|---|
| CHILDREN of the 10,000-child supervisor | 1,170 µs | 1.3 µs (unchanged) |
| PROCESSES, 2,000 rows | 7.06–7.34 ms | 1.07–1.12 ms (steady), 896 B instead of ~324 KB |

Per-item `process_info` costs and the one-reduction observer effect are in ADR 0292.

## State inspector (release host)

| Snapshot → ready `TermView` | p50 | p95 |
|---|---|---|
| `OtpLab.Machine` (small gen_statem state), 50 requests | 62–188 µs | 335–447 µs |
| `OtpLab.Big` (bounded: 100-element pages, depth 8, 4 KiB binary prefix), 20 requests | 1.35 ms | 1.8–2.0 ms |

## Helper overhead in the VM (E-01)

Measured by the lab script's `probe` command in the 10,000-worker VM after the refreshes:

| | |
|---|---|
| Helper processes while idle | 1 (the connection process; workers exist only during requests) |
| Their memory | 18,132 B |
| Delta cache (ETS, one 2,000-row stream) | ~109 KB (~54 B per stamped row) |
| Code (three beams on disk) | 35,764 B |
| Idle CPU | 1 reduction over ~2 s with no requests |

After detach: no helper process, no registration, no cache table.

## Host models (instruction counts, Callgrind, `benches/instr_runtime_models.rs`)

| Benchmark | Ir |
|---|---|
| `processes_decode.rows_2000` (ETF → `ProcessList`) | 11,509,534 |
| `processes_apply.full_2000` (into an empty table) | 611,408 |
| `processes_apply.delta_20_of_2000` | 165,030 |
| `children_decode_apply.first_500` | 2,597,828 |
| `children_decode_apply.half_replaced_500` (250 exited, 250 new) | 2,489,265 |
| `state_view_build_and_render.big_state` (≈ 5,300 rows, expand all, render every row) | 5,506,134 |

The state view benchmark was 112,094,690 Ir before `TermView::expand_all` (one rebuild per
level instead of per toggled row) and a sorted expanded set (binary search instead of a
linear scan per row): 20× fewer. Decoding a full 2,000-row answer (~5.7 k Ir per row; atom
hashing ~8% of it) is the largest host cost left; the incremental path avoids it.

## Not measured here

- GUI render time of the tree, table and inspector (no GUI yet; checklist step 8).
- Windows and macOS (compile-checked for Windows only).
