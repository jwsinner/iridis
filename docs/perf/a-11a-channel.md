# A-11a — Framed channel: speed-of-light analysis and measurements

Ticket A-11a · Budgets: none (the channel is on the path of `s2f.test` and, later,
`s2f.app`, but has no budget of its own) · Crate: `ide-runtime` (hot, ADR 0063) ·
Decisions: ADR 0060–0063 · Wire format: `docs/protocol/framed-channel.md`

**Machine (Tier 0, informational per tickets §3.5):** Intel i7-11850H, 8 cores / 16
threads, L1d 48 KiB/core, L2 1.25 MiB/core, L3 24 MiB, 32 GiB RAM; Ubuntu, Linux 6.8;
rustc 1.100.1, bench profile (release + thin LTO). Shared with other agents' builds during
the runs (load average 2–4), governor not pinned: wall-clock numbers carry roughly ±10%
noise. Instruction counts are exact.

Reproduce:

```text
cargo xtask bench instr --package ide-runtime          # gungraun / Callgrind
cargo bench -p ide-runtime --bench wall_channel         # criterion, includes the floor group
cargo test  -p ide-runtime --test codec                 # zero-allocation assertions
cargo test  -p ide-runtime --test memory -- --nocapture # slow-consumer heap bound
```

The wall benchmark contains its own **floor group**: the same transfers over raw loopback
sockets with no framing, threads or queues, measured in the same process and run. Ratios
below are achieved ÷ that measured floor, so they hold on whichever machine runs them.

## (a) Event stream: 10,000 ExUnit events per second

```text
Operation:          The child (ExUnit formatter) streams test events to the host, ~200-byte
                    payloads, sustained 10k events/s (a large suite with fast tests), bursts
                    much higher.
Data volume:        10k × (200 + 20 B) = 2.2 MB/s; per event 220 B.
Minimal work:       Kernel copies the bytes once into the host (recv); the host reads the
                    20-byte header (one length check, kind/flag checks, 4 fields), copies the
                    200-B payload out of the read buffer, and hands it to the consumer thread.
                    One recv syscall per ~64 KiB (~290 events) when the host is behind; zero
                    allocations in steady state (buffers recycled).
Hardware bounds:    memcpy 27 GiB/s in cache (measured floor/memcpy_1mib: 36 µs per MiB);
                    loopback TCP: raw 220-B writes 2.5 µs each (floor/writes_10k_220b), raw
                    batched transfer 32 ns per 220 B (floor/writes_2mib_batched: 320 µs per
                    10k).
Floor:              Host side ~32 ns/event (the raw socket floor for 220 B, batched), i.e.
                    0.32 ms of CPU per second at 10k events/s. With one write per event the
                    floor is the child's syscall, ~2.5 µs/event.
Target:             ≤ 3× floor per event on the host; no budget (none named by A-11a).
Data layout:        Fixed 16-byte header after a 4-byte {packet,4} length (ADR 0061); payload
                    opaque bytes in a recycled Vec<u8>; items handed over in batches of up to
                    256 per socket read (ADR 0062); bounds counted in one packed atomic.
Known overheads:    One payload copy out of the 64 KiB read buffer (keeps small frames to one
                    syscall per many frames); per-item bookkeeping (pool pop, queue charge);
                    a cross-thread hand-over per batch.
```

**Measured** (criterion medians; `channel/*` through the channel, `floor/*` raw sockets):

| Benchmark (10,000 events of 200 B) | Achieved | Floor | Achieved ÷ floor |
|---|---:|---:|---:|
| `events_10k_200b`: child writes each event separately (like `gen_tcp:send/2`) | 23.9 ms (2.39 µs/event) | `writes_10k_220b` 25.3 ms | **0.95×** (noise; the child's syscalls are the floor) |
| `events_10k_200b_batched`: child batches into 64 KiB writes (host cost isolated) | 719 µs (72 ns/event) | `writes_2mib_batched` 320 µs (32 ns) | **2.25×** |

At 10k events/s the host spends about **0.7 ms of CPU per second** (0.07% of a core);
it sustains about 14 M events/s when the child batches and about 420 k/s when it does not,
40× the 10k/s workload. The formatter's own cost is dominated by one syscall per
`gen_tcp:send` (2.4 µs); A-11 can batch (iolists, `delay_send`) if test runs ever show it.

Iterations of this design (same machine, `events_10k_200b_batched`): per-item channel
hand-over and per-buffer pool channel **2.22 ms** (7.0×) → batched hand-over **1.42 ms**
(4.4×) → batched buffer recycling and lazy queue release **0.72 ms** (2.25×). The profile of
the first version was dominated by the std channel's waker registration and cache-line
traffic on shared counters (`perf record`), which the batching removed.

## (b) 1 MiB snapshot response (spec §8.8.2 total-response bound)

```text
Operation:          Host REQUEST → child RESPONSE carrying 1 MiB (largest bounded
                    `sys:get_state` / children snapshot), round trip.
Data volume:        16-B request; 1 MiB + 20 B response.
Minimal work:       Two kernel copies (child user → socket buffer → host user) plus TCP
                    processing; host-side user work: one header parse, payload read directly
                    into the destination buffer (no intermediate copy).
Hardware bounds:    floor/rtt_1mib (raw sockets, read_exact into a reused buffer): 119 µs;
                    memcpy of 1 MiB: 36 µs.
Floor:              119 µs round trip.
Target:             ≤ 2× floor.
Data layout:        Payloads ≥ 32 KiB bypass the read buffer: `FrameReader` reserves the
                    validated length once and reads straight into it.
Known overheads:    A thread hop each way (caller → writer thread, reader → waiting caller);
                    a fresh 1 MiB buffer per response (not pooled, by design: pooling 1 MiB
                    buffers would pin memory).
```

| Benchmark | Achieved | Floor | Achieved ÷ floor |
|---|---:|---:|---:|
| `response_1mib` | 181 µs | `rtt_1mib` 119 µs | **1.52×** |
| `request_small` (16-B answer) | 13.2 µs | `rtt_16b` 8.2 µs | **1.61×** |

Of the 62 µs above the floor for 1 MiB, ~37 µs is the Rust test client's own copy of the
payload into its write buffer (a child-side cost the Erlang helper avoids with iolists);
the host adds ~25 µs. The 5 µs above the floor for small requests is the two thread hops
(ADR 0060 accepts them for a non-blocking, runtime-free API).

## (c) Encode and decode instruction counts (gungraun / Callgrind, exact)

Measured bodies are steady state: buffers and the reader are set up outside, so nothing is
allocated (also asserted by `tests/codec.rs`). Each single-frame row includes the drop of
the benchmark input (two or three `free` calls, ~250 Ir), so per-frame costs come from the
100-frame batches.

| Benchmark | Ir | Per frame | Floor | Achieved ÷ floor |
|---|---:|---:|---:|---:|
| `encode_batch.events_100x200b` | 9,383 | 94 | ~40 (20 header bytes + 200-B AVX copy) | **2.3×** |
| `decode_batch.events_100x200b` | 39,569 | 176 excluding the 22,000-Ir source copy¹ | ~45 (length/kind/flag checks, 4 fields, 200-B copy) | **3.9×** |
| `encode_one.response_1mib` | 91,458 | — | one 1 MiB copy (AVX, ~90 k Ir) | **1.0×** |
| `decode_one.response_1mib` | 1,107,513 | — | one 1 MiB copy (`rep movsb`, ~1.05 M Ir²) | **1.06×** |
| `encode_one.event_200b` | 285 | — | — | (includes input drop) |
| `decode_one.event_200b` | 629 | — | — | (includes input drop) |
| `token_ct_eq.match_64` | 476 | — | — | once per connection |

¹ In the benchmark the bytes come from a slice; the 22 KB copy into the read buffer
(`rep movsb`, ~1 Ir per byte under Callgrind) stands in for the kernel's copy in `recv` and
is not channel work. ² Callgrind counts each `rep movsb` iteration as an instruction, so a
large glibc copy shows ~1 Ir per byte; the 1 MiB decode is 99.9% that single copy.

The decode overhead above the floor (~130 Ir/frame) is bounds and buffer bookkeeping in
`FrameReader::read_frame` (compaction checks, `Vec` clear/reserve/extend). It costs about
30 ns per event, under 0.03% of a core at 10k events/s, so it is accepted.

## (d) Memory and allocation

| Check | Result |
|---|---|
| Steady-state encode into a reused buffer (200 B, 1 frame and 100 frames) | **0 allocations** (`assert_allocs!(0, …)`) |
| Steady-state decode into a reused buffer (200 B; 100 frames per read; 1 MiB in 1, 1,500-B and 64 KiB chunks) | **0 allocations** |
| Oversized declared length (`u32::MAX`, max + 1) | rejected, **0 allocations**, payload capacity stays 0 |
| Garbage input (proptest, 256 cases) | no panic; payload capacity ≤ 2 × the 512-B limit |
| Slow consumer, `Overflow::Block`, child floods 64 MiB with a 1 MiB queue bound | peak live heap (all threads) **+1.27 MB**; child blocked by TCP; all 65,536 events delivered in order afterwards |
| Slow consumer, `Overflow::DropNewest`, same flood | peak live heap **+1.27 MB**; 64,573 dropped, 963 kept, one DROPPED marker with the exact count |

The 0.27 MB above the queue bound is fixed cost (read buffer, socket clones, recycled
buffers, channel blocks), independent of the flood size.

## Questions

None. The channel has no budget; if A-11's end-to-end `s2f.test` measurements show the
formatter's per-event `send` as significant, batching on the formatter side is the lever
(the host already handles batched input at 72 ns/event).
