# B-05 — Project search: speed-of-light analysis and measurements

Ticket B-05 · Budget: `search.project` (≤ 2× ripgrep CLI on the same corpus, fixture
`phoenix-with-deps`) · Crate: `ide-search` (hot, tickets §3.4) · Decisions: ADRs 0161, 0162

**Machine (Tier 0, informational):** Intel i7-11850H, 8 cores / 16 threads, 32 GiB RAM,
NVMe; Ubuntu, Linux 6.8; rustc 1.100.1, release. Load average 4–7 from other agents during
the runs. ripgrep 16.0.0 (`cargo install ripgrep`, `~/.cargo/bin/rg`), run with
`--no-config -n`, output to a file. Warm page cache (each pattern runs 2 warm-ups first).

Reproduce:

```text
cargo run --release -p ide-search --example search_report -- project --rg ~/.cargo/bin/rg DIR...
cargo xtask bench instr --package ide-search          # benches/instr_search.rs (CPU share)
cargo test -p ide-search --test search
```

## Speed-of-light analysis

```text
Operation:          Search every file of the project for a literal or regex; report each
                    match with line number, preview line and byte range.
Data volume:        Corpus (stand-in for phoenix-with-deps: Elixir 1.20.5, Phoenix 1.8.19,
                    LiveView 1.2.18, Ecto 3.4.5): 1,776 files, 27.1 MB — the files
                    `rg --files` lists. Scale check: ~/.cargo/registry/src, 70,697 files,
                    1,628.5 MB.
Minimal work:       Per file: open, read into a reused buffer, close (3–4 syscalls), one
                    pass of the matcher's literal prefilter over the bytes (memchr/Teddy
                    SIMD), line bookkeeping only around matches. No per-match allocation.
Hardware bounds:    Warm page cache: read + one memchr pass ≈ 21 GB/s on 16 threads
                    (measured for A-10b on this machine); syscalls ~1 µs each. Cold: NVMe
                    ~3 GB/s.
Floor:              27.1 MB / 21 GB/s ≈ 1.3 ms, plus 1,776 × ~4 µs syscalls / 12 threads ≈
                    0.6 ms → ≈ 1.9 ms warm (the data and syscall parts overlap, so 1.3–1.9).
                    Scale check: 1,628.5 MB / 21 GB/s ≈ 78 ms.
Target:             ≤ 2× ripgrep CLI (`search.project`), and ≤ 2× the floor.
Data layout:        The caller's file list (`&[impl AsRef<Path>]`, ide-fs's walk) is handed
                    out in chunks of 8 by one atomic counter to a fixed pool of
                    min(cores, 12) scoped threads; each has one read buffer, one regex
                    cache and one result batch (flat arrays: files, lines, submatches,
                    preview bytes). Batches move to the caller through a bounded channel.
Known overheads:    The IDE gets the file list from its walker (no walk inside the search);
                    ripgrep walks. Previews are copied (≤ 256 B per matching line). Files
                    with matches are hashed (xxh3, ~30 GB/s) for replace's conflict check.
```

## Wall clock vs ripgrep (corpus, 27.1 MB, median of 20 runs)

| Pattern | matches | ide-search | rg CLI (walks) | rg CLI (given the file list) | ÷ rg | ÷ floor (1.3 ms) |
|---|---:|---:|---:|---:|---:|---:|
| literal `transaction_isolation`, case-sensitive | 0 | 1.52 ms | 7.90 ms | 14.61 ms | 0.19 | 1.2 |
| literal `defmodule` | 4,110 | 1.59 ms | 8.79 ms | 10.28 ms | 0.18 | 1.2 |
| literal `genserver`, `-i` | 802 | 1.57 ms | 8.03 ms | 10.42 ms | 0.20 | 1.2 |
| regex `def \w+_\w+\(` | 4,770 | 2.19 ms | 10.90 ms | 13.34 ms | 0.20 | 1.7 |
| regex `repo\.(get\|insert)!?`, word, `-i` | 133 | 1.62 ms | 7.53 ms | 10.84 ms | 0.22 | 1.2 |

**`search.project`: 0.18–0.22× ripgrep CLI** (budget ≤ 2×). The comparison favours us on
this small corpus: ripgrep's time includes process start (~1 ms), argument parsing, its
own walk and gitignore matching, and printing; ours starts from the caller's file list in a
running process. The fair core-to-core comparison is the scale check, where data volume
dominates:

## Scale check (~/.cargo/registry/src, 70,697 files, 1,628.5 MB, median of 5 runs)

| Pattern | ide-search | rg CLI (walks) | ÷ rg | ÷ floor (78 ms) |
|---|---:|---:|---:|---:|
| literal rare | 95.2 ms | 98.6 ms | 0.97 | 1.2 |
| literal common | 100.7 ms | 102.2 ms | 0.98 | 1.3 |
| literal `-i` | 103.0 ms | 102.8 ms | 1.00 | 1.3 |
| regex | 98.6 ms | 102.3 ms | 0.96 | 1.3 |
| regex, word, `-i` | 98.4 ms | 104.6 ms | 0.94 | 1.3 |

Both are memory-bandwidth bound at ~16 GB/s; we match ripgrep's engine throughput.

**One finding worth keeping:** the first version used `regex::bytes::Regex::find_at` from 12
threads at once and measured 9–12 ms on the corpus (1.1–0.5× rg). The regex crate keeps
per-thread search caches in a pool whose fast path belongs to one owner thread; other
threads contend for the shared stack. Moving to `regex_automata::meta::Regex` with one
explicit `Cache` per worker (same engine, same dialect) cut it to 1.5–2.2 ms (ADR 0161).

## Instruction counts (Callgrind, 2 MiB of Elixir-shaped text in memory, one thread)

| Benchmark | Ir | Ir per byte |
|---|---:|---:|
| rare literal (0 matches) | 983,908 | 0.47 |
| common literal, case-insensitive (~25k matches) | 23,950,634 | 11.4 (≈ 950 per match) |
| regex `def \w+_\w+\(` | 11,892,302 | 5.7 |

The no-match case runs at the prefilter's SIMD rate (0.47 instructions per byte). With many
matches the cost is per match (regex re-entry, line counting over the gap, preview copy):
≈ 950 instructions each; at 20,000 matches (the default cap) that is ≈ 5 ms of one core,
spread over the workers.

## Streaming, cap, cancellation

- Each worker hands over its first non-empty batch at once (first results appear as soon
  as any file matches), then every 256 lines or 15 ms.
- The default cap is 20,000 matches; reaching it stops every worker and sets
  `SearchSummary::truncated` (exactly `max_matches` are reported).
- `CancelToken::cancel` stops workers before their next file (and every 4,096 matches
  inside a huge file).
