# B-01 — Document store: speed-of-light analysis and measurements

Ticket B-01 · Budgets: `edit.input` (core share), `edit.open` (core share) · Crate:
`ide-doc` (hot, tickets §3.4) · Decisions: ADR 0120–0124

**Machine (Tier 0, informational per tickets §3.5):** the Linux reference, Intel i7-11850H,
8 cores / 16 threads, L1d 48 KiB/core, L2 1.25 MiB/core, L3 24 MiB, 32 GiB RAM, NVMe;
Ubuntu, Linux 6.8; rustc 1.100.1, bench profile (release + thin LTO). Instruction counts
are exact (Callgrind via `cargo xtask bench instr`); wall-clock numbers were taken while
other agents were building (load average 2–6) and carry roughly ±15% noise.

Reproduce:

```text
cargo xtask bench instr --package ide-doc     # instruction counts (benches/instr_doc.rs)
cargo bench -p ide-doc --bench wall_doc       # wall clock: open, save, snapshot on 50k lines
cargo test  -p ide-doc --test allocs          # zero-allocation assertions
```

**Fixture.** `tests/common/fixture.rs::large_file(50_000)`: 50,028 lines, 993,873 bytes of
Elixir-shaped text (modules, functions, docs, maps; 20 B/line; 13,644 non-ASCII bytes so
UTF-16 columns differ from byte columns), generated at test and bench time (nothing
committed; ide-doc's own generator, so it does not depend on ide-index's C tree-sitter
build and the crate cross-checks for Windows and macOS). The "1 MiB paste" is
`paste(1_048_576)`, exactly 1,048,576 bytes. Typing happens in the middle of the file.

**Rope shape.** ropey 2 leaves hold ≤ 1,024 bytes, internal nodes ≤ 16 children. The
fixture builds ~1,000 full leaves under a tree of depth 3 (16² < 1,000 ≤ 16³). After the
first keystroke splits a full leaf, the leaf at the cursor is about half full, so the
following keystrokes there neither split nor allocate — the steady state measured below.

**Two input paths.** The GUI's editor (gpui-kit `EditorState`) owns a `ropey::Rope` of its
own and applies keystrokes to it. ide-doc *adopts* that rope after every editor change (ADR
0121): the GUI path costs ide-doc no rope edit at all, only recording the change. Edits that
do not come from an editor view (headless: project-wide replace in unopened files,
recovery restore, tests, tools) are applied by ide-doc to its rope. Both are analysed.

## (a) Single-character insert (keystroke), 50k-line file

```text
Operation:          Insert one ASCII byte in the middle of the 50k-line fixture; record it
                    for undo (coalescing with the previous keystroke), for consumers (change
                    log), bump the version.
Data volume:        1 byte in; one ~512-byte leaf tail moved; 3 internal nodes' summaries.
Minimal work:       Headless: descend 3 levels by byte offset (≤ 16 child summaries each),
                    shift the leaf tail (avg 512 B = 8 × 64-B moves), add the byte to the leaf
                    and ancestor summaries (bytes, chars, LF lines, CR/LF lines, UTF-16 units:
                    the five metrics gpui-base's editor needs, ADR 0120), append 1 byte + one
                    16-byte record to the history and change log, bump the version.
                    View (GUI) path: the editor has already done the rope work; ide-doc
                    validates the edit's bounds (3 compares), copies the inserted byte out of
                    the editor's rope (one O(log n) chunk lookup), swaps its rope pointer for
                    the editor's (refcount +1/-1) and appends the log record.
                    No allocation in either case, no syscall.
Hardware bounds:    All touched data (~4 nodes, ≤ 2 KiB) is L1/L2-resident while typing; at
                    ~3 IPC an instruction costs ~0.07 ns at 4.8 GHz.
Floor:              Headless: descent 3 × ~30 instr + leaf move ~20 + 5 metrics × 3 levels
                    × ~2 instr + log/history/version ~40 ≈ 180 instructions (~60 ns).
                    View path: bounds 10 + chunk lookup 3 × ~25 + copy 10 + pointer swap 10
                    + log ~30 ≈ 140 instructions (~50 ns).
Target:             ≤ 10× floor in instructions (design-review threshold, §3.3); the
                    absolute `edit.input` budget (1 frame ≈ 16.7 ms at 60 Hz) is ~10⁵× away,
                    so this target is about not wasting the frame, not about meeting it.
Data layout:        B-tree rope (ropey) with per-node metric summaries; history and change
                    log are append-only arenas (one String of text + a Vec of 32-byte records
                    each), reused across keystrokes, so steady state allocates nothing.
Known overheads:    ropey recomputes a modified leaf's metrics by rescanning the whole leaf
                    (≤ 1 KiB × 5 metrics, SIMD) instead of adjusting them by the inserted
                    text; that is most of its ~1,400 instructions. Accepted because it is the
                    editor's rope: sharing it removes a second rope edit per keystroke on the
                    GUI path, which matters more than headless speed (ADR 0120).
```

## (b) Paste of 1 MiB into the 50k-line file

```text
Operation:          Insert 1,048,576 bytes at the middle (one edit, one version).
Data volume:        1 MiB in; ~1,024 new leaves; ~70 internal nodes.
Minimal work:       Copy 1 MiB into leaves once, compute the leaf metrics over 1 MiB (one
                    pass per metric, or one fused pass), allocate ~1,100 nodes, copy 1 MiB
                    into the change log (consumers replay it) and 1 MiB into undo history.
Hardware bounds:    memcpy in cache ~27 GiB/s (A-11a: 36 µs per MiB); metric counting with
                    32-byte vectors ~3 instructions per vector per metric; malloc ~60–100
                    instructions per small node.
Floor:              Instructions: 3 copies × 1 MiB / 32 B × 2 = 196k; 5 metrics × 32k vectors
                    × 3 = 492k; 1,100 allocations × 80 = 88k → ≈ 0.78 M instructions.
                    Time ≈ 3 × 36 µs (copies) + ~100 µs (metrics) ≈ 0.2 ms.
Target:             ≤ 10× floor; one frame (16.7 ms) absolute.
Data layout:        Leaves filled to capacity by chunked insertion; the log and history copy
                    the text once each into their arenas.
Known overheads:    ropey 2.0.0-beta.1 has no `append`/`split_off`: a large insert is split
                    into ~1 KiB chunks, each inserted at the same point (O(chunks × log n)
                    with node splits), about 11× the floor (measured below). The GUI path does
                    not pay it in ide-doc at all: the editor performs the paste on its own
                    rope and ide-doc adopts the result (it still copies the 1 MiB into the
                    change log).
```

## (c) Position conversion, 50k-line file

```text
Operation:          byte offset → (line, byte column) and back, for a position in the middle;
                    UTF-16 column for LSP; non-ASCII text in the line.
Data volume:        One root-to-leaf path (3 internal nodes + a ≤ 1 KiB leaf).
Minimal work:       Descend by byte (or by line) using the per-node line counts; count LF bytes
                    in the leaf prefix (≤ 1 KiB, avg 512 B: 16 × 32-B compares + popcounts);
                    for the column, subtract the line start. UTF-16 column: count UTF-16 units
                    in the line prefix (≤ line length, avg ~12 B).
Hardware bounds:    L1/L2-resident; ~3 instructions per 32-byte vector.
Floor:              Descent 3 × ~30 + leaf scan ~50 ≈ 140 instructions per direction.
Target:             ≤ 10× floor.
Data layout:        Line counts per node (ropey `LineType::LF`, same as gpui-base and
                    ide-index: a line ends at `\n`; the `\r` of CRLF is the last byte of its
                    line); columns are UTF-8 bytes, like ide-index's `Pos`.
Known overheads:    ropey's lookup is generic over metrics and finds the line start by a
                    second descent; ide-doc goes to the leaf chunk directly instead (below).
```

## (d) Snapshot for save and recovery, 50k-line file

```text
Operation:          Capture the current text for a background writer (recovery snapshot) or
                    a save, without blocking input; write it.
Data volume:        0.99 MB of text; header < 1 KiB.
Minimal work:       On the input (UI) thread: clone the rope (persistent tree: one refcount
                    increment), send a job into a bounded queue (no allocation: fixed-capacity
                    channel). The next keystroke into a leaf still shared with the snapshot
                    copies that root-to-leaf path once (4 nodes ≈ 1.3 KiB, 4 allocations);
                    when the writer has finished first (typical: it takes ~1 ms) nothing is
                    shared and nothing is copied.
                    On the writer thread: hash 0.99 MB (xxh3), copy it into a reused 256 KiB
                    buffer and write (5 write syscalls), fsync, rename.
Hardware bounds:    xxh3 ~30 GB/s → 33 µs; kernel copy into the page cache ~10 GB/s → 100 µs;
                    open/rename/close syscalls ~5–20 µs each; NVMe fsync of ~1 MB 1–5 ms.
Floor:              Input thread: ~20 instructions (clone + enqueue).
                    Writer: ~0.2 ms CPU + fsync latency (off the input path; bounded to one
                    job in flight per document).
Target:             Input thread ≤ 10× floor (≤ 200 instructions; zero allocations);
                    writer ≤ 3× its CPU floor excluding fsync.
Data layout:        Persistent rope (Arc nodes) shared between the document and the job;
                    recovery files are plain files (spec §8.6): a short text header + raw text.
Known overheads:    The one-time path copy on the first keystroke after a snapshot while the
                    writer still holds it (~1 µs, at most once per snapshot interval).
```

## (e) `edit.open` core share, 50k-line file

The `edit.open` budget is 16 ms (p95) from opening a cached 10k-line file to its first
highlighted paint. The core share is what ide-doc adds: read, decode, classify, stamp and
(headless) build the rope.

```text
Operation:          Open the 50k-line fixture from the page cache.
Data volume:        0.99 MB.
Minimal work:       One read syscall into a buffer of the file's size; check the BOM; validate
                    UTF-8 (one pass); count LF and find CR bytes for line-ending detection (one
                    pass, CR usually absent); content hash for the disk stamp (one pass); one
                    stat. Headless: build the rope (copy + metric passes, ~1,000 leaves).
                    View path: compare the editor's rope with the decoded text (one memcmp
                    pass) instead of building a rope.
Hardware bounds:    Page-cache read ~10 GB/s → 100 µs; validation ~20 GB/s → 50 µs; LF count
                    ~30 GB/s → 33 µs; xxh3 ~30 GB/s → 33 µs; memcmp ~30 GB/s → 33 µs; rope
                    build ~1 copy + 5 metric passes → ~250 µs.
Floor:              View path ≈ 0.25 ms; headless ≈ 0.5 ms (conservative bandwidths; the
                    measured floor benchmark below reads the file in ~52 µs).
Target:             ≤ 3× floor, and ≤ 2 ms either way on the 50k-line file (one eighth of the
                    16 ms budget, which is defined on a file five times smaller).
Data layout:        The decoded `String` is handed back to the caller after the store is done
                    with it (B-02 moves it into ide-index's `ParsedFile`), so opening copies
                    the text no more often than the consumers require.
Known overheads:    Four separate passes over the bytes (validate, line endings, hash,
                    compare/build) instead of one fused pass: each is a few tens of µs and
                    uses the standard library or a tuned crate; fusing is possible later.
```

## Measurements

### Instruction counts (Callgrind, `benches/instr_doc.rs`)

Steady state: each benchmark warms up first (the leaf at the cursor already split, arenas
grown), then measures one operation.

| Benchmark | What | Ir | Floor | Achieved ÷ floor |
|---|---|---:|---:|---:|
| `keystroke::insert_char` | headless: one ASCII byte, history + log + version | 1,761 | ~180 | 9.8× |
| `keystroke::delete_char` | headless backspace (removed text copied to history) | 2,420 | ~200 | 12.1× |
| `keystroke::sync_view_char` | GUI path: adopt the editor's rope after one keystroke | 1,417 | ~140 | 10.1× |
| `keystroke::undo_typing_group` | undo one coalesced group of typing | 1,808 | — | — |
| `position::pos_round_trip` | byte → (line, byte col) → byte, mid-file, non-ASCII line | 1,769 | ~280 | 6.3× |
| `position::pos_utf16_round_trip` | byte → (line, UTF-16 col) → byte | 1,923 | ~300 | 6.4× |
| `bulk::snapshot` | clone the rope + metadata for a save / recovery job | 134 | ~20 | 6.7× |
| `bulk::paste_1mib` | headless 1 MiB insert, one version | 8,907,108 | ~0.78 M | 11.4× |
| `bulk::open_headless` | decode + classify + stamp + build rope (in memory) | 5,496,923 | — | — |
| `bulk::open_viewed` | decode + classify + stamp + compare with the editor's rope | 2,492,798 | — | — |

The position path started at 4,528 / 9,640 instructions through ropey's `byte_to_line_idx`
and `slice()` (which computes all metrics of the slice); going to the leaf with
`Rope::chunk` and scanning only the leaf prefix brought it to the numbers above. Line-ending
detection went from 5 instructions per byte (`filter().count()` does not vectorize) to a
`chunks(255)` byte fold that does (open_viewed 7.6 M → 2.5 M).

**Design review (≥ 10×).** Three rows are at or just over the threshold; all three are
ropey's own work, accepted in ADR 0120 because the editor already uses this rope:

- `delete_char` 12.1×: ropey's remove rescans the modified leaf's five metrics (≤ 1 KiB
  each) and rebalances; ide-doc's own part (bounds, removed-text copy, history, log) is
  ~450 instructions.
- `paste_1mib` 11.4×: ropey 2.0.0-beta.1 has no `append`/`split_off`, so a large insert is
  ~1,000 chunk inserts at one point. crop does the same paste in 2.06 M (below). The GUI path
  never pays this in ide-doc (the editor pastes into its rope; ide-doc adopts it and copies
  1 MiB into the change log).
- `sync_view_char` 10.1×: ~700 of the 1,417 are dropping ide-doc's previous rope, whose
  root-to-leaf path the editor had to copy because ide-doc shared it (refcount decrements
  and four frees). Excluding that the adopt path is ~5× its floor. Avoiding it would mean
  not holding the previous rope, which consumers (snapshots, save jobs) need.

### Rope comparison (`benches/instr_rope_compare.rs`, same fixture)

| Operation | ropey 2.0.0-beta.1 | crop 0.4.3 |
|---|---:|---:|
| insert one byte mid-file | 1,139 | 881 |
| delete one byte mid-file | 1,531 | 987 |
| byte → line → byte | 1,064 | 805 |
| clone + insert (shared path copied) | 3,411 | 3,004 |
| paste 1 MiB | 8,636,043 | 2,059,945 |
| build from 994 KB | 3,318,004 | 1,869,555 |

crop is 1.2–1.6× faster per keystroke and 4× faster on paste, but the editor's rope is
ropey; a second rope type would mean a second rope edit (or a conversion) per keystroke on
the GUI path, which costs more than the difference (ADR 0120).

### Allocations (`tests/allocs.rs`, `ide_perf::assert_allocs!`)

Zero allocations, asserted, per steady-state operation: headless keystroke insert, delete,
change-log poll, position conversions (all three column kinds), snapshot, undo and redo of a
typing group; GUI-path `sync_from_view` for a keystroke; `DocStore::tick` with nothing to
snapshot and with a snapshot sent (fixed-capacity channel).

### Wall clock (criterion, `benches/wall_doc.rs`, 50k-line fixture from the page cache)

Two runs: a quiet one (load average < 1) and one while other agents were building (load
average 4–6). Tier 0 numbers, informational (tickets §3.5).

| Benchmark | Quiet | Loaded |
|---|---:|---:|
| `doc_50k/open_viewed` (GUI path: read, decode, stamp, compare) | 223 µs | 442 µs |
| `doc_50k/open_headless` (read, decode, stamp, build rope) | 432 µs | 869 µs |
| `doc_50k/rope_build_editor_side` (the editor's `Rope::from_str`, for scale) | 260 µs | 484 µs |
| `doc_50k/save_fsync` (conflict check, write temp, fsync, rename) | 6.1 ms | 6.0 ms |
| `doc_50k/recovery_snapshot_fsync` (writer thread, one snapshot) | 4.3 ms | 6.5 ms |
| `floor_50k/read` (raw `fs::read`) | 52 µs | 52 µs |
| `floor_50k/write_fsync` (raw write + fsync) | 4.07 ms | 4.05 ms |

- **`edit.open` core share:** 0.22 ms (GUI path) / 0.43 ms (headless) on the 50k-line file,
  under the analytic floors (0.25 / 0.5 ms, which assumed conservative bandwidths) and well
  inside the 2 ms target. Against a measured floor of read + one pass (~92 µs) the GUI path
  is ~2.4× and headless ~1.9× (of its read + rope-build floor), inside the 3× target. The
  budget's own fixture is a 10k-line file (one fifth): ~50–90 µs, under 1% of 16 ms.
- **Save:** 6.1 ms against a 4.07 ms raw write + fsync floor (1.5×; the rest is the
  conflict check's stat, the temp file's create, permission copy and rename). Off the
  input thread (`SaveJob::run` on a background executor).
- **Recovery:** the writer thread spends ~4–6 ms per snapshot, almost all fsync; the input
  thread's share is the 134-instruction snapshot plus a non-blocking `try_send`.
- **`edit.input` core share:** ~0.5 µs per keystroke (1,417–1,761 instructions), ~10⁵×
  inside one frame.
