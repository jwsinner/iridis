# A-10b — Cold scanner: speed-of-light analysis and measurements

Ticket A-10b · Budget: `index.cold` (≤ 3× floor, fixture `phoenix-with-deps`) · Crate:
`ide-index` · Decisions: ADR 0070 (tokenizer), 0071 (scope, coexistence with tree-sitter),
0072 (parallel pipeline) · Predecessor: [a-10-index.md](a-10-index.md)

**Machine (Tier 0, informational per tickets §3.5):** Intel i7-11850H, 8 cores / 16 threads,
L1d 48 KiB/core, L2 1.25 MiB/core, L3 24 MiB, 32 GiB RAM, NVMe; Linux 6.8; rustc 1.100.1,
release profile. The machine was shared with other agents' builds (load average 1–7 during
the session), so wall-clock numbers are best of 20 and carry roughly ±5–10% noise. Warm page
cache throughout (the cold-SSD case is discussed under Known overheads).

Reproduce:

```text
cargo run --release -p ide-index --example corpus -- /path/to/corpus      # floors + both engines
cargo xtask bench instr --package ide-index                               # instruction counts
cargo test -p ide-index --test alloc -- --nocapture                       # allocations per file
IRIDIS_CORPUS=/path/a:/path/b cargo test -p ide-index --release \
    --test scan_diff --test workspace_merge -- --include-ignored --nocapture   # differential
SCAN_PROPS_CASES=5000 cargo test -p ide-index --release --test scan_props     # generated programs
```

Corpora (downloaded release tarballs, not committed; Elixir and Ecto Apache-2.0, Phoenix and
LiveView MIT): Elixir 1.20.5 (`lib`, tests, tools), Phoenix 1.8.19 + Phoenix LiveView 1.2.18
+ Ecto 3.4.5 (the stand-in for `phoenix-with-deps`, as in A-10), and both together (the full
conformance corpus).

## Speed-of-light analysis

```text
Operation:          Cold structural index of a source tree: walk, read every .ex/.exs,
                    extract modules/functions/clauses/specs/tests/~H/deps, build the
                    finished SymbolTable. Fixture: the corpora above (phoenix-with-deps
                    stand-in: Phoenix + LiveView + Ecto).
Data volume:        stdlib 567 files, 8.66 MB, 1.19 M tokens, 17,454 rows;
                    Phoenix set 535 files, 5.66 MB, 0.74 M tokens, 11,190 rows;
                    full corpus 1,102 files, 14.32 MB, 1.93 M tokens, 28,644 rows.
Minimal work:       One directory walk (every entry, not only .ex/.exs); open + read +
                    read(EOF) + close per file; one pass over every byte; O(rows) interning
                    and one sort of the rows and names.
Hardware bounds:    Warm page cache: read + one memchr pass runs at ~21 GB/s on 16 threads
                    (measured). The walk is a dependency chain (a directory's children are
                    known only after it is read): measured 0.63 ms serial for the stdlib tree,
                    1.5 ms for the full corpus. Syscalls ~0.5–1 µs each.
Floor:              Measured with examples/corpus.rs, best of 20:
                      stdlib       walk 0.63 + read/scan 0.41 = 1.03 ms
                      Phoenix set  walk 0.72 + read/scan 0.37 = 1.09 ms
                      full corpus  walk 1.51 + read/scan 0.69 = 2.20 ms
                    "A-10b floor" = walk + read/scan (A-10's floor was read/scan only, which
                    left out the walk any indexer has to do). Because reads can overlap the
                    rest of the walk, a tighter bound is max(walk, read/scan) ≈ walk; both
                    ratios are reported below.
Target:             index.cold ≤ 3× floor (perf/budgets.toml, fixture phoenix-with-deps).
Data layout:        Tokens: one reused Vec of 16-byte records (start, end, link, kind, sub,
                    flags) per worker; every group opener links to its closer so the walk
                    skips any (…)/[…]/{…}/do…end/fn…end/interpolation in O(1). Per-file
                    facts: the existing FileSymbols (spans into the text). Per-worker shard
                    SymbolTable (own interner), merged in parallel (ADR 0072).
Known overheads:    Tokenizing is branchy, ~12 ns per token (~380 MB/s per core) against
                    the memchr floor's GB/s: it dominates (~60% of worker CPU). The walk
                    thread is slowed ~2.5× by the scanning threads' syscalls; hyperthreads
                    give ~1.25× over 8 threads. Parallel merge ~0.4 ms.
```

## Results

**Cold index (`index_workspace`, 16 threads, best of 20):**

| Corpus | Floor (walk + read/scan) | tree-sitter (A-10 path) | **Scanner** | Achieved ÷ floor | ÷ tighter floor (walk only) | ÷ A-10 floor (read/scan) |
|---|---|---|---|---|---|---|
| Phoenix + LiveView + Ecto (`phoenix-with-deps` stand-in) | 1.09 ms | 92.8 ms | **3.09 ms** | **2.8×** | 4.3× | 8.3× |
| Full conformance corpus | 2.20 ms | 230.6 ms | **5.96 ms** | **2.7×** | 4.0× | 8.6× |
| Elixir stdlib alone | 1.03 ms | 176.9 ms | **3.70 ms** | **3.6×** | 5.9× | 9.1× |

The budget (≤ 3× floor on `phoenix-with-deps`) is met on the stand-in fixture and on the full
corpus; the stdlib alone is above it (3.6×). All are below the 10× design-review trigger. The
scanner is 30–60× faster than the tree-sitter path end to end.

**Phase split (stdlib, 16 threads):** walk 1.7 ms on the calling thread, overlapped with
scanning; last worker done scanning at 3.2 ms; parallel shard merge + assembly 0.4 ms. Earlier
steps of this ticket, for the record: walk-then-scan with a serial merge was 6.5 ms; with the
parallel merge but a mutex/condvar barrier 5.0 ms; overlapping the walk 4.3 ms; tokenizer
fast paths and a faster merge 3.6–3.7 ms.

**Scaling (stdlib):**

| Threads | 1 | 2 | 4 | 8 | 16 |
|---|---|---|---|---|---|
| Total | 29.4 ms | 15.6 ms | 8.3 ms | 4.6 ms | 3.6 ms |

The work is CPU-bound (single-thread scan of preloaded text 22.9 ms vs 0.41 ms to read and
touch every byte), so parallelism is justified under tickets §3.4.

**Single thread, preloaded text (stdlib):** scanner 22.9 ms (378 MB/s), of which tokenizer
13.9 ms (623 MB/s, 11.7 ns/token) and the token walk ~9 ms; tree-sitter parse + extract
1,082 ms (8.0 MB/s): **47×**.

**Instruction counts** (`benches/instr_scan.rs`, gungraun/Callgrind, warmed scanner):

| Benchmark | Instructions |
|---|---|
| `scan_file.generated_3k` (73 KB generated file) | 3,603,442 (49 per byte) |
| `tokenize_file.generated_3k` | 2,021,889 |
| `scan_library.sample_library` (16 files, 12 KB) | 756,496 |
| for comparison, `instr_index extract.whole_3k` (tree-sitter extraction alone, tree already parsed) | 6,944,479 |

**Allocations:** a warmed `Scanner` allocates **0** times per file over every fixture plus the
generated 3k-line file (`tests/alloc.rs`). Workers reuse one read buffer, one scanner and one
shard table across files; the pipeline allocates per file only the walk's `PathBuf` and the
shard table's growth.

## Differential results

`tests/scan_diff.rs` compares the full `FileSymbols` (every span, kind, arity, flag, error
count) of the scanner and of the tree-sitter path, file by file:

| Corpus | Files | Bytes | Differing |
|---|---|---|---|
| Elixir 1.20.5 + Phoenix 1.8.19 + LiveView 1.2.18 + Ecto 3.4.5 | 1,102 | 14,322,107 | **0** |
| `fixtures/` (26 files, 22,723 bytes) without tree-sitter errors | 25 | — | **0** |
| `fixtures/parse/incomplete_mid_edit.ex` (tree-sitter reports errors) | 1 | — | differs (expected: error recovery) |

`tests/workspace_merge.rs` checks that `index_workspace` with either engine and 1, 2, 3, 7 or
16 threads produces exactly the table of a serial `add_file` + `finish` (rows and names), on
the fixtures and the corpus.

`tests/scan_props.rs`: 77 lexical edge cases (each followed by marker definitions) and 5,000
generated programs (nested strings, charlists, sigils with every delimiter and modifier,
uppercase and multi-letter sigils, heredocs and sigil heredocs, interpolation nested inside
literals, comments, `?x` characters, quoted atoms, keyword keys, `do`/`end`, `fn`/`end`,
keyword `do:` forms, definition heads with and without parentheses, describe/test, nested
modules): all valid for tree-sitter, all identical. Truncations at every 7th byte, random
byte deletions/insertions and random bytes never panic; modules after broken code are found.

**Intentional differences** (none occurs in the corpus; ADR 0071):

1. *Invalid code.* tree-sitter recovers with `ERROR`/`MISSING` nodes; the scanner extends an
   unclosed group to the end of the file and lets a stray closer unwind to its matching
   opener. Both keep later modules, but nesting and spans after the error can differ.
   `error_nodes` counts the scanner's structural problems (unclosed or stray delimiters,
   unterminated literals); `missing_nodes` is always 0.
2. *`quote do: …` keyword form at module level.* The tree-sitter extractor's pruned walk skips
   it unless it contains `~H`, while its exhaustive walk would record a `def` inside; the
   scanner treats it like `quote do … end` (nothing inside is recorded), matching the pruned
   walk that A-10 ships.

One difference found during this ticket was a scanner bug and is fixed: definition heads
written as calls without parentheses (`def foo a, b do`, `def foo (x)`), which tree-sitter
parses as a nested call taking the rest of `def`'s arguments.

## Follow-ups

1. **stdlib-size trees above 3×:** the remaining gap is tokenizer CPU. Next steps, in order of
   expected gain: SIMD classification of structural bytes (quotes, `#`, brackets, newlines) to
   skip literal and comment bodies in bulk; a narrower walk that reads only tokens the walk
   acts on (recorded by the tokenizer); fewer syscalls per file (open + read + close, using
   the size from a short read).
2. **Cold SSD:** A-10's estimate (8.66 MB / 3 GB/s + syscalls ≈ 3.3 ms) is close to the warm
   result; the pipeline already reads on all threads. Measure on the Tier 1 runner (A-02).
3. Re-measure on the reference machines (Windows, macOS): thread start-up and syscall costs
   differ most there.
