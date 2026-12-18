# 0260 — Dependency index cache: one checked file per dependency in the user cache directory, keyed by the `mix.lock` entry plus the facts version

**Status:** accepted (lead agent reviews)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for P-01, under spec §13.0 · **Tickets:** P-01

## Context
`index_workspace` scans every `.ex`/`.exs` file under the project, including `deps/`. On
`phoenix-with-deps`, 1,758 of the 2,868 files (61 %) are dependencies. A Hex dependency's
source cannot change while its `mix.lock` entry (package, version, checksum) stays the same,
so scanning it again on every open repeats work whose answer is already known. This is the
same pattern as re-diffing a whole tree when nothing in it changed.

Requirements from the ticket:
- the cache lives in the user cache directory, as ide-hex's does (ADR 0231);
- the key is the lock entry plus the scanner and grammar version, including whether the
  grammar patch applied (ADRs 0200/0201);
- path, git and override deps use a stat-validated entry or a scan;
- corrupt or partial files are discarded, never trusted;
- writes are atomic, and the cache has an eviction policy;
- results are identical to a fresh scan.

## Decision

**Where.** `DepCache::default_dir()` is `<user cache>/index`. The bases are the ones ide-hex
uses:
- `%LOCALAPPDATA%\Iridis\cache`;
- `~/Library/Caches/Iridis`;
- `$XDG_CACHE_HOME/iridis` or `~/.cache/iridis`.

Entries are shared between projects: two projects locking `jason 1.4.4` with the same
checksum use one file.

**Two kinds of entry, both keyed by xxh3-128 (the key is also the file name):**

| Kind | When | Key material | Valid while |
|---|---|---|---|
| Locked | Hex dep whose lock checksum (outer, else inner) also appears in `deps/<app>/.hex`, the marker Hex writes on fetch | repository, package, version, checksum, facts version (stored paths are relative to the dependency directory, so the app name is not needed) | the lock entry and the marker match. On a hit the dependency is neither walked nor read |
| Stat-validated | anything else under `deps/`: git, path inside `deps/`, override, no lock entry, a marker that disagrees with the lock | absolute dependency directory, facts version | the fingerprint of every file's (relative path, size, mtime, ctime, inode on Unix) is unchanged. The dependency is walked and `lstat`ed but not read |

The `.hex` marker check matters. A lock entry alone says what *should* be installed, not
what *is* installed: after `git pull` changes `mix.lock` and before `mix deps.get` runs,
`deps/` still holds the old version. The marker is Erlang `term_to_binary` and holds the
checksums as ASCII hex, so a `memmem` finds them without decoding it. When the marker
disagrees with the lock, the dependency falls back to the stat-validated kind; it does not
reuse the entry for the locked version.

**Facts version.** Every key includes:
- `FORMAT`;
- `FACTS_REVISION`, a constant to bump with any change to the scanner, extractor, spans or
  row building;
- the crate version;
- the grammar version (`tree-sitter-elixir 0.3.5`);
- whether the reserved-`end` patch applied at runtime (`Grammar::get().patched`, ADR 0201);
- the engine.

A guard test (`facts_revision_guard`) hashes the sources that define the facts. It fails
until `FACTS_REVISION` is bumped, so a scanner change cannot silently reuse old entries.

**Racy files.** A stat-validated entry is not written if any file in it was modified within
the last 2 s. This is the "racy git" problem: a second write inside the timestamp
granularity leaves stat data unchanged. Such a dependency is scanned every time until it
settles.

**Format** (`src/depcache/format.rs`): a 64-byte header followed by a flat payload of
fixed-size records and two string blobs.
- Header fields: magic, format, kind, key, stat fingerprint, payload length, xxh3-64 of the
  payload.
- Each file is read with one `read`.
- A file is accepted only if all of these check out: length, magic, format, kind, key,
  checksum, and every offset, ID and enum value in range. Otherwise it is deleted and the
  dependency scanned.
- The test flips every byte and tries every truncation, and every one is rejected. The
  exception is the stat field, which only changes validity.

**Atomic writes.** Each entry is written to `<key>.idx.tmp<pid>.<seq>` and then renamed into
place. The writes run on a background thread (`CachedIndex::wait_for_writes` joins it), so a
cold open is not delayed by file creation.

**Eviction.** The size cap defaults to 256 MiB. A full phoenix-with-deps cache is 948 KB, so
the cap holds about 270 such projects.
- After writing, the directory is pruned to 90 % of the cap, least recently used first, by
  mtime.
- A hit on an entry older than 24 h refreshes its mtime. That is at most one `utimes` per
  entry per day.
- Temporary files older than 1 h, left by a crash, are removed.

**Scope.** Caching applies only to the scanner engine with `include_deps`. Other engines,
and a disabled cache (`DepCache::new(None)`), give exactly `index_workspace`.

## Measurements
The table was measured with `cargo run --release -p ide-index --example depcache_report -- 15`.
Values are the median (min–max) on the i7-11850H, 16 threads, at load average 3–12, so
spreads are wide.

| Fixture | fresh | cold, returned | cold, written | warm | warm lookup |
|---|---|---|---|---|---|
| phoenix-with-deps: 2,868 files, 156 deps (153 locked + 3 stat hits warm) | 12.80 ms (12.52–16.07) | 14.64 (14.25–15.20) | 17.84 (17.41–18.51) | **5.96 (5.70–6.39)** | 1.34 |
| umbrella-with-deps: 1,657 files, 16 deps (8 + 8) | 6.30 (6.08–6.53) | 7.44 | 7.84 | **4.64 (4.55–5.20)** | — |

A second run of 21 at load average 6.8 gave phoenix:
- fresh 14.92 ms (13.58–17.97);
- warm 7.62 ms (6.47–9.07).

The warm/fresh ratio is the same, 0.46–0.51.

With a warm cache, phoenix-with-deps scans only its 1,110 project files; the 1,758 dependency
files come from the cache. In every run the results were identical to a fresh scan: same
file IDs, names and rows.

Instruction counts (`cargo xtask bench instr --package ide-index`, 1 thread, the library plus
8 Hex-dep copies):
- `open_fresh`: 8,731,348 Ir;
- `open_cached`: 2,286,905 Ir, 3.8× fewer.

### Format alternatives, measured
156 entries, 948 KB, serial, warm page cache (a throwaway benchmark over the real phoenix-with-deps entries, not committed):

| Layout | Load + validate |
|---|---|
| **One file per dependency, `read` + xxh3** | **0.455 ms** |
| One file per dependency, `mmap` + xxh3 | 0.685 ms |
| One pack file per project, `read` | 0.089 ms |
| One pack file per project, `mmap` | 0.061 ms |

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| **A. One file per dep, flat records, `read`** | Load 0.46 ms for 156 deps, validated in parallel on the walk's worker threads. Shared across projects, so a new project with common deps starts warm | Each dep is invalidated independently; a corrupt file costs one dep's scan; easy to inspect | Opening a second Phoenix project is already fast |
| B. One pack per project | Load 0.06–0.09 ms, about 0.4 ms less | One changed lock entry rewrites the pack; no sharing between projects; a corrupt pack costs every dep | Same once warm; colder for new projects |
| C. `mmap` per file | 0.69 ms: page-fault and mapping costs exceed one `read` of 6 KB on average. On Windows, a mapped file cannot be replaced while it is mapped | Lifetime of maps across threads | — |
| D. serde (bincode/postcard) of `Candidate`s | Not measured. It would allocate per row and re-intern every name, the cost A avoids by storing entry-local name IDs and interning each name once | Less format code, but validation would still be needed on top | — |
| E. Key by lock entry only (no marker check) | Saves one small read per dep | Wrong after `git pull` but before `mix deps.get` | Stale symbols in navigation |

A is chosen. B's 0.4 ms advantage is small next to the 5 ms still spent scanning project
files, and it would give up sharing between projects.

## Consequences
- `index_workspace_cached(root, &opts, &DepCache::default())` is additive; `index_workspace`
  is unchanged. The GUI does not call either yet (checklist in `crates/ide-index/README.md`).
- Any change to the scanner's output must bump `FACTS_REVISION`; the guard test enforces it.
- Path deps outside `deps/` are project files and are scanned as before.

## How to overrule
- Disable the cache with `DepCache::new(None)`.
- Change the cap with `with_max_bytes`.
- Raising `FORMAT` or `FACTS_REVISION` invalidates every entry; old files are evicted by
  the LRU.
