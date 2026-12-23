# 1060 — Soak: anonymous memory by kind of mapping, and the anonymous RSS slope judged on Linux

**Status:** accepted. Lead, 2026-12-23: the proposed `soak.anon_slope` budget is applied to `perf/budgets.toml` (46 budgets, Linux only) and listed under `phoenix-with-deps` in `fixtures/manifest.toml`.
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch G, under spec §13.0 (the judged series: the lead) · **Tickets:** hardening G · **Related:** ADRs 0625, 0711, 1061

## Context
The lead's 2-hour soak (progress, "Lead: quiet-host reruns and the 2-hour soak") passed its
budgets, but the IDE's anonymous RSS rose from 100 to 416 MiB while glibc's live heap
(`mallinfo2`) stayed at 104–113 MiB. From the warm-up's end to the first hour the
anonymous slope was 96.5 MiB/h, in the second hour 37.2 MiB/h. The soak could say that the
memory was not held by live allocations, but not where it was: glibc's free pages, GPU
buffers, glyph atlases or a library's pool would all look the same in RssAnon.

The lead also decided ADR 0625's open question: judge `soak.anon_slope` on Linux at
64 MiB/h, with the memory fix.

## Research
- **`/proc/<pid>/smaps`** (proc(5)) lists every mapping with its `Rss:` and `Anonymous:`
  pages. Unnamed anonymous mappings are indistinguishable from each other, and glibc's
  arenas, its large blocks and thread stacks, Mesa's buffers and the JIT's code are all
  unnamed.
- **glibc 2.39** added the tunable `glibc.mem.decorate_maps`. With it, glibc names its own
  mappings with `prctl(PR_SET_VMA_ANON_NAME)`: `[anon: glibc: malloc arena]`,
  `[anon: glibc: malloc]` (blocks above the mmap threshold), `[anon: glibc: pthread stack:
  <tid>]`. It needs a kernel with `CONFIG_ANON_VMA_NAME` (Ubuntu 24.04's 6.8 has it).
  Iridis's Linux build already needs glibc 2.39 (ADR 0625).
- Measured here: only an arena heap's first pages carry the name. The heap grows by
  `mprotect`, and the grown part is a separate, unnamed mapping. A non-main arena's heaps
  are `HEAP_MAX_SIZE` (64 MiB on 64-bit) blocks aligned to their size, so the block a
  mapping is in tells whether it is an arena's.
- **`malloc_info(3)`** gives per-arena system and in-use bytes, but only from inside the
  process, and it locks every arena. smaps is read from outside, with no change to the
  app.
- **Other IDEs.** VS Code (Electron) reports memory per process in its process explorer.
  Chromium's memory-infra dumps per allocator (PartitionAlloc, malloc, GPU). IntelliJ shows
  the JVM heap. None of them judges a long session's growth in CI. The closest model is
  Chromium's: attribute by allocator, then judge.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. The soak reads smaps at every sample (with `decorate_maps` set for the IDE), sums anonymous pages by kind into `smaps.csv`, tables them in the report, and lists the mappings that grew most in `smaps-growth.txt`** | none in the app (an env var; one `prctl` per mapping glibc makes); one smaps read per 30 s outside it | every soak attributes itself; a 30-minute run answers "which mappings grew" | none | Linux-only. Without the names, everything falls under "other anonymous" |
| B. A separate `cargo xtask smaps` that samples a running pid | same | one more command; has to be pointed at the soak's IDE by hand | none | the soak's report would still not say where memory went |
| C. `malloc_info` through the journey probe | locks every arena every 5 s inside the IDE | exact per-arena free bytes | none | misses memory outside malloc, which is the other suspect |
| D. Valgrind massif or heaptrack | 10–50× slower: not a soak | allocation sites | none | changes what is measured |

For the judged series:

| Option | Performance | Developer experience | Other risks |
|---|---|---|---|
| **Judge `soak.anon_slope` ≤ 64 MiB/h on Linux; informational elsewhere (the lead's decision)** | none | RSS is lenient on a loaded host (file pages are evicted), RssAnon is not | none |
| Keep it informational | none | the growth this batch found passed the RSS budget | a regression of the same kind would pass again |

## Decision
- **A.** `xtask/src/journeys/smaps.rs` classifies mappings: the brk heap; thread arenas
  (a named first mapping and everything else in its 64 MiB block); malloc's large blocks;
  thread stacks; other anonymous memory; resident shared memory; file mappings' private
  pages. The soak adds `glibc.mem.decorate_maps=1` to the IDE's `GLIBC_TUNABLES` (keeping
  any value already exported) and writes `smaps.csv` and `smaps-growth.txt` beside
  `samples.csv`.
- **The report** gains each kind's value after the warm-up and at the end with its slope,
  and the arena count. A run longer than an hour also gets the RSS, anonymous and heap
  slopes of each clock hour, the first from the warm-up's end (the lead's split).
- **`soak.anon_slope` is judged on Linux** at 64 MiB/h (`THRESHOLDS.anon_mib_per_h`).
  A Linux run whose probe gave no anonymous figure fails, rather than passing unjudged.
  The probe's series are fitted from the samples that have them (at least 6), so one
  missed probe read no longer drops the series.
- **What it found** (ADR 1061): at the end of a 40-minute soak of main, smaps counted
  258 MiB of anonymous memory in the IDE. 240 MiB of it were glibc's heaps: 205 MiB in 103
  thread arenas for about 75 threads, 35 MiB in the brk heap, 2 MiB of large blocks. The
  rest was file mappings' private pages (15 MiB), stacks (2 MiB) and 1 MiB outside malloc.
  GPU buffers, atlases and other memory outside malloc are not where it grows.
  (The probe's last RssAnon, 20 s earlier, read 299 MiB: the arenas swing 30–50 MiB
  between a test run and the `malloc_trim` 15 s after it. smaps' sum and RssAnon agree
  when read together.)

## Proposed for the protected files (the lead applies them)
`perf/budgets.toml` (schema `xtask/src/perf/budgets.rs`), after the `soak.extra_procs`
entry:

```toml
[[budget]]
metric = "soak.anon_slope"
fixture = "phoenix-with-deps"
os = "linux"
unit = "MiB"
threshold = 64.0
note = "IDE anonymous RSS growth per hour after the warm-up (least squares), Linux only; cargo xtask soak (ADRs 0625, 1060)"
```

`fixtures/manifest.toml`, `phoenix-with-deps`'s `budgets` list: add `"soak.anon_slope"`
after `"soak.extra_procs"`.

## Consequences
- The soak's children inherit the tunable too: their glibc mappings are named. Nothing
  reads them.
- On a system without `CONFIG_ANON_VMA_NAME` or with an older glibc, arenas are not told
  apart: their memory shows as "other anonymous". The judged slope is unaffected.
- macOS: the anonymous series stays informational, and smaps does not exist.

## How to overrule
- Remove `smaps.rs` and its calls in `soak.rs`.
- Set `THRESHOLDS.anon_mib_per_h` to `f64::INFINITY`, or change it, and the budget once
  applied.
