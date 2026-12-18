# 0161 — Project search: own worker loop on regex-automata over a caller's file list; line-oriented matching; ide-doc overlays; glob filter with deps/_build/.git opt-in

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** lead agent (Claude) under spec §13.0 · **Tickets:** B-05

## Context
B-05: full-text and regex project search at ripgrep-class speed (`search.project` ≤ 2×
ripgrep CLI), dirty buffers searched from ide-doc not disk (ADRs 0121/0122), `deps/`,
`_build/`, `.git` excluded from ordinary search with opt-in per query (spec ED-04, C0),
streaming results with a cap and cancellation. The ripgrep crates are allowed by the ticket.
ide-fs (B-03, in progress on another branch) owns the walk and ignore rules, so the search
must take a file list rather than walk.

## Research
- **Licences.** `grep-searcher` 0.1.18, `grep-regex` 0.1.15, `grep-matcher` 0.1.10,
  `ignore` 0.4.35, `globset` 0.4.22 and `memchr` are all `Unlicense OR MIT`. deny.toml does
  not list Unlicense, but an `OR` expression is satisfied by any allowed alternative, and
  MIT is allowed — **no deny.toml change is needed** (memchr is already in the tree under
  that expression and `cargo deny check` passes). `regex`/`regex-automata` are
  `MIT OR Apache-2.0`.
- **What ripgrep's speed is made of.** The regex engine (regex-automata's meta regex:
  literal prefilters with memchr/memmem/Teddy, lazy DFA), searching whole buffers instead
  of lines, counting lines only where needed, and a parallel walk. grep-searcher adds
  line-oriented sinks, context lines, binary detection, encoding transcoding
  (encoding_rs) and mmap heuristics; it pulls in bstr, encoding_rs, encoding_rs_io, log,
  memmap2.
- **Measured** (docs/perf/b-05-search.md): our loop on the 27 MB corpus is 1.5–2.2 ms vs
  ripgrep CLI 7.5–10.9 ms (0.18–0.22×); on 1.6 GB it is 0.94–1.00× ripgrep, both at
  memory bandwidth. The first version used `regex::bytes::Regex::find_at` and measured
  9–12 ms: the regex crate's internal cache pool has a fast path for one owner thread and a
  shared, contended stack for the rest. regex-automata's `meta::Regex` with one `Cache` per
  worker removes it (same engine and dialect as the regex crate and ripgrep).
- **Line-oriented semantics** like ripgrep's: ripgrep rewrites the regex so it can never
  match `\n` (grep-regex). We get the same observable result without rewriting: search the
  whole buffer; a candidate match that contains `\n` is re-run on its first line only (a
  leftmost match cannot start earlier on that line, so this finds exactly the line's
  match). Multi-line is an explicit option. `^`/`$` are line anchors and `$` matches before
  `\r\n` (CRLF files).
- **Globs** for include/exclude are compiled to one regex per list (VS Code semantics:
  without `/` they match at any depth, with `/` they are root-anchored, a directory match
  covers its contents, `{a,b}`, `[!x]`, case-insensitive on Windows/macOS). Written from
  that description; not derived from git's `wildmatch.c` or any GPL source (tickets T8).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Own loop on regex-automata + memchr** | 0.2× rg (small), 1.0× rg (large); no per-match allocation; one cache per worker | ~2,000 lines incl. unit tests; no new crates (all in the lock file); same code for buffers and files | Previews windowed at char boundaries; batches stream at once | We own binary detection, BOM, CRLF handling (tested) |
| B. grep-searcher + grep-regex | Same engine; Sink callbacks; mmap heuristics | Proven line handling; 6 more crates (bstr, encoding_rs, encoding_rs_io, log, memmap2, grep-*) | Context lines for free | Its sink API is per-match callbacks; buffers vs ropes need a copy anyway |
| C. ignore's parallel walker inside the search | Parallel walk | Duplicates ide-fs's walk and ignore rules | — | Two sources of truth for what is excluded |

## Decision
Option A.

- `ProjectSearch::new(&query, &files)` over any `&[impl AsRef<Path> + Sync]` (ide-fs paths
  or the caller's own list); results name files by index. Optional root (for the filter),
  `PathFilter`, `Overlay`s, `SearchOptions`.
- Workers: min(cores, 12) scoped threads (1 = inline, deterministic), files handed out 8
  at a time by an atomic counter, one read buffer + regex cache + batch each; whole-file
  read into the reused buffer; NUL in the first 8 KiB = binary, skipped and counted;
  files over 32 MiB skipped and counted; UTF-8 BOM stripped so offsets equal ide-doc's text
  coordinates.
- Dirty buffers: `Overlay::from_snapshot(file, &ide_doc::Snapshot)` (O(1) rope clone);
  the worker copies the rope's chunks into its buffer and searches that instead of the
  disk. The hit's `Source` is `Buffer { version }` or `Disk { len, hash }` (xxh3 of the raw
  bytes, `ide_doc::content_hash`, computed only for files with matches).
- Results: `SearchBatch` arenas (files, lines, submatches, preview bytes) handed to the
  caller's closure on the calling thread through a bounded channel; each worker's first
  hit is sent at once, then every 256 lines or 15 ms. Cap (default 20,000 matches) is exact
  and sets `truncated`; `CancelToken` stops at the next file.
- `PathFilter::default()` excludes a first path component `deps` or `_build` and any `.git`
  component; `with_deps/with_build/with_git(true)` opt in per query.
- `search_text` exposes the same matcher for one buffer (find in file).

## Reasoning
1. Performance: at or below ripgrep at every scale measured, ~1.2–1.7× the warm-cache
   floor; no allocation per match; I/O batched per worker, not per file.
2. Developer experience: no new dependencies; the file list in and the batches out are
   plain data; tests cover options, overlays, cap, cancellation, parallel = serial.
3. UI polish: immediate first results, previews safe to display, a truncated flag the UI
   can show ("20,000+ results"), deterministic per-file grouping (sort by file index).

## Consequences
- ide-fs's walker feeds the file list; when it exposes path IDs instead of paths, the
  caller passes a slice of its own `AsRef<Path>` type (no change here).
- Not done here: context lines, search history, "search in open editors only" (UI-level
  file lists), non-UTF-8 encodings beyond searching the raw bytes.
- Reversal: B can replace `collect_hits` without changing the public types.

## How to overrule
Adopt B: implement a grep-searcher `Sink` that fills `SearchBatch`; keep the worker pool,
overlays, filter and summary. Add the six crates to the lock file (all MIT-compatible).
