# A-12 — Runtime helper: 500-process refresh and payload costs

Ticket A-12 · Budgets: none (measured); the spec's limits (§8.8.2: 2,000 rows per refresh,
500 children per expansion, 1 MiB per response) are the scale targets · Crates:
`ide-runtime`, `helper/` · Decisions: ADRs 0100–0106

**Machine (Tier 0, informational per tickets §3.5):** Intel i7-11850H, 8 cores / 16
threads, 32 GiB RAM, NVMe; Ubuntu, Linux 6.8; rustc 1.100.1. Shared with other agents'
builds (load average 0.7–3.4 during the runs); frequency governor not pinned, so wall-clock
numbers carry roughly ±10% noise.

Reproduce (one cell's `elixir`/`erl` first on `PATH`):

```text
IRIDIS_ELIXIR_TESTS=1 cargo test --release -p ide-runtime --test helper_elixir \
  refresh_500 -- --ignored --nocapture
cargo run --release -p ide-runtime --example payload_bench
```

## Workload

`fixtures/otp` with `OTP_LAB_WORKERS=500`: `OtpLab.Supervisor` (8 children: a `Registry`,
six GenServers/gen_statem, `OtpLab.WorkerSup`, a mailbox process) and a `DynamicSupervisor`
with 500 workers; ~578 processes in the VM. One **refresh** is what RT-02's view needs to
redraw everything: `APPLICATIONS`, then the whole supervision tree of `otp_lab` (one
`CHILDREN` request per supervisor: 3 requests, ~510 child rows), then `PROCESSES` for every
process (no bound hit). Requests are issued one after another from one host thread, each
waited for (`PendingReply::wait`), and include host decoding into typed rows. 20 refreshes
per run.

## Results

| Cell, build | Rows | p50 | max | APPLICATIONS | tree (3 CHILDREN) | PROCESSES |
|---|---|---|---|---|---|---|
| 1.19 / OTP 27, release | 577 | **3.33 ms** | 4.56 ms | 0.17 ms | 1.21 ms | 2.03 ms |
| 1.20 / OTP 29, release | 579 | **3.60 ms** | 4.73 ms | 0.13 ms | 1.40 ms | 2.08 ms |
| 1.19 / OTP 27, debug | 577 | 21.8 ms | — | | | |
| 1.20 / OTP 29, debug | 579 | 23.5 ms | — | | | |

(Columns after "max" are means. An earlier release run on 1.20/OTP 29 gave p50 3.97 ms,
max 5.1 ms. The debug build's cost is almost all host-side decoding in unoptimised Rust;
the CI test asserts only max < 1 s.)

Inside the VM (OTP 29, measured with `timer:tc` around the operation functions):
`which_children` of the 500-worker supervisor 61 µs; the whole CHILDREN operation for it
(count, list, per-child name and supervisor check, bounding, `term_to_binary`) 0.84 ms;
PROCESSES over 544 processes 1.4 ms. Host decode of 2,000 process rows into `ProcessList`:
0.58 ms (0.29 µs/row); ETF payload ~147 B per row (ADR 0100).

## Floor analysis

```text
Operation:          One refresh: application list, supervision tree (3 supervisors,
                    ~510 children), metadata for ~580 processes.
Data volume:        ~85 KB ETF for process rows (147 B/row, measured), an estimated
                    30-50 KB for children, < 1 KB for applications; ~0.13 MB per refresh
                    over loopback.
Minimal work:       process_info of 11 items per process (~0.8-1 µs each, ~0.55 ms);
                    which_children (61 µs) plus a registered_name/'$initial_call' lookup
                    per child (~0.3 ms); term_to_binary of ~0.13 MB (~0.15 ms, ADR 0100
                    rates); loopback write/read (~20-50 µs per response); host decode
                    (~0.17 ms rows + ~0.15 ms children); 5 round trips.
Floor:              ~1.6 ms serial; ~1.1 ms if the tree and the process rows are
                    requested concurrently (the helper runs them in parallel workers).
Measured:           3.3-3.6 ms p50 serial (2.1-2.2x the serial floor).
Known overheads:    (1) per-row erlang:external_size/1 for the byte budget walks each row
                    a second time (~15% of PROCESSES); (2) behaviour detection reads
                    '$initial_call' and current_function per process and caches declared
                    behaviours per module; (3) one worker spawn and monitor per request
                    (~5-10 µs, x5); (4) requests are serial in this measurement: the GUI
                    can issue CHILDREN and PROCESSES together and pay max(), not the sum;
                    (5) each row tuple is built from a process_info list (allocation in
                    the worker, then copied into the encoded binary).
```

The refresh is far below any interactive threshold (one 60 Hz frame is 16.7 ms) at 500
processes; at the 2,000-row limit PROCESSES scales linearly to ~7 ms in the VM plus ~0.6 ms
host decode. No budget is set by this ticket; E-02 should add one (proposal: 2,000-row
refresh p95 ≤ 25 ms on the reference machine, i.e. ~3x the measured scaling).

## Payload encoding

Numbers and decision in ADR 0100: ETF is 14–19× cheaper to encode in the VM than
type-tagged JSON, 1.6–1.9× smaller, and 12–13× cheaper to decode on the host.

## Not measured here

- Windows and macOS timings (the Windows CI job checks function, not speed).
- `sys:get_state` of a large state: bounding a 1 MiB-budget snapshot of the benchmark state
  takes 0.98 ms in the VM plus 0.18 ms host decode (ADR 0100); the state call itself
  depends on the target process.
