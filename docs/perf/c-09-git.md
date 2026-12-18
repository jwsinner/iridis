# C-09 — Git basics (core): speed-of-light analysis and measurements

Ticket C-09 (core, non-GUI part) · Spec VC-01 · Crate: `ide-git` (hot crate proposed,
ADR 0225) · Decisions: ADRs 0220–0225

**Machine (Tier 0, informational per tickets §3.5):** the Linux reference, Intel
i7-11850H, 8 cores / 16 threads, 32 GiB RAM, NVMe, ext4 on LVM, Linux 6.8; rustc
1.100.1, release profile; git 2.43.0. Other agents were building at the time (load
average 4–8), so wall-clock numbers carry roughly ±15% noise. Instruction counts are
exact.

Reproduce:

```text
cargo run --release -p ide-git --example status_vs_git -- <repo> [runs] [uno|uall|threads=N]
cargo run --release -p ide-git --example markers_timing -- [iterations]
cargo xtask bench instr --package ide-git            # keystroke-path instruction counts
cargo test -p ide-git --test allocs                  # zero allocations per keystroke
cargo test -p ide-git --test no_writes               # the no-write proof
```

## Repositories

- **`phoenix-with-deps`** (ADR 0180: hexpm, from `cargo xtask fixtures`). A detached,
  shallow checkout with 1,488 tracked files, plus `deps/` and `_build/` (ignored).
  - "Stat-dirty" means the directory was copied with `cp -a`, so every index entry's
    stat data (inode, ctime) is stale and git must re-hash each file.
  - "Clean" means the same copy after `git update-index --refresh`.
- **`big100k`** (synthetic). 1,000 directories × 100 Elixir files, plus `.gitignore`;
  100,001 tracked files, packed with `git gc`; 81 changes (50 modified, 10 deleted,
  20 untracked files, one untracked directory) and 200 ignored `_build` files. Script:

  ```sh
  R=$1; git init -q -b main "$R" && cd "$R"
  printf '/_build\n/deps\n*.beam\nnode_modules/\n' > .gitignore
  for d in $(seq -w 1 1000); do mkdir -p lib/app_$d; for f in $(seq -w 1 100); do
    printf 'defmodule App%s.M%s do\n  def f(x), do: x + %s\nend\n' $d $f $f > lib/app_$d/m_$f.ex
  done; done
  git add -A && git commit -qm init && git gc -q
  for d in $(seq -w 1 50);  do echo '# changed' >> lib/app_$(printf %04d $d)/m_001.ex; done
  for d in $(seq -w 51 60); do rm lib/app_$(printf %04d $d)/m_002.ex; done
  for d in $(seq -w 1 20);  do echo new > lib/app_$(printf %04d $d)/untracked_$d.ex; done
  mkdir -p newdir/sub && echo x > newdir/sub/a.ex
  mkdir -p _build/dev && for i in $(seq 1 200); do echo b > _build/dev/f$i.beam; done
  ```

  Note (P-02): in bash, `printf %04d 08` and `09` fail ("invalid octal number"), so the
  "changed" and "untracked" loops skip directories 08 and 09, and the repository gets 77
  changes, not 81.
  Write `$(printf %04d $((10#$d)))` to get all 81. The P-02 measurements below use the
  corrected repository (81 entries). If the C-09 numbers came from bash, they were taken
  on the 77-change repository; the difference is negligible at this size.

## Speed-of-light analysis

**Full status** reads the index, compares `HEAD^{tree}` with it, `lstat`s every tracked
file (hashing only racy or stat-dirty ones), and lists every non-ignored directory for
untracked files.

| Work at 100k files | Floor | Basis |
|---|---:|---|
| read and parse a 100k-entry index (≈ 9 MB) | ≈ 5 ms | memory bandwidth plus per-entry parse; gix measured 10.7 ms |
| `HEAD` tree against index | ≈ 0 ms with the cache-tree extension (only invalidated subtrees); ≈ 20 ms without | gix doesn't use the cache-tree: 25 ms measured (parallel) |
| `lstat` 100k files plus `readdir` 1,000 directories | ≈ 30 ms | ide-fs's own walk of `big100k` (readdir plus metadata, warm cache, parallel): 29–31 ms |
| **total floor** | **≈ 35 ms** | git: 51.5 ms; ide-git: 63–67 ms |

At `phoenix-with-deps` scale the same floor is about 1–2 ms. ide-git measures 2.2 ms
clean, against git's 3.0 ms.

**Refresh after an external command.** The floor is "only what changed": `HEAD` and
refs ≈ µs, one path ≈ one `lstat` plus a pathspec-limited walk. A foreign `git status`
rewrites the index without changing entries, so the floor is one index read. ide-git
hits these floors (table below).

**Keystroke.** Re-hash the edited line (about 50 bytes, under 100 instructions),
binary-search the hunk table, and diff a window of a few lines. The floor is about 1k
instructions. ide-git measures about 4k, mostly the rope lookups for the edited rows
and the hunk shift.

## Status against `git status`

Comparator: `git --no-optional-locks status --porcelain=v2 -z`, which does the same
work and writes nothing. Each figure is the median of 20 runs.

| Case | ide-git | git | ide-git ÷ git |
|---|---:|---:|---:|
| phoenix, stat-dirty, full | **11.5 ms** | 69.2 ms | 0.17 |
| phoenix, clean, full | **2.2 ms** (min 2.04) | 3.0 ms (min 2.88) | 0.73 |
| big100k, full | 63–67 ms | **51.5 ms** | 1.27 |
| big100k, `-uno` (no untracked walk) | 36.7 ms | — | |

ide-git's phases on big100k: index read 10.7 ms; tree vs index 25 ms and worktree 53 ms,
run in parallel. With `-uno`, the worktree phase is 16.6 ms, so gix-dir's untracked walk
costs about 36 ms. Extra threads (`threads=N`) change nothing.

Scoped refreshes (ADR 0222), which are what the service does after external commands:

| Refresh | phoenix | big100k |
|---|---:|---:|
| index rewritten, same entries (foreign `git status`, `stash` restore) | 0.19 ms (clean 0.37 ms) | 8.1 ms |
| one worktree path | 0.73 ms (clean 0.79 ms) | 1.34 ms |
| `HEAD` / refs only (fetch, branch switch with the same tree) | 0.015 ms | — |
| discovery | 0.085 ms | — |
| (spawning `git --version`, for scale) | 0.6 ms | |

Peak RSS of the whole benchmark process (`VmHWM`): about 25 MB on phoenix and about
85 MB on big100k (index copies, the snapshot and gix's object caches).

**Known gap and follow-up.** At 100k files ide-git is 1.27× git. Two items close it, by
an estimated 50% of the full status (ADR 0220):
- an own untracked walk on ide-fs's walker (29 ms vs gix-dir's ~50 ms), with a
  directory-mtime cache;
- the cache-tree shortcut for the tree-vs-index diff.

## Change markers

`large-file-10k` fixture (10,051 lines, 277 KB), buffer with 20 hunks already present.

Instruction counts (`cargo xtask bench instr --package ide-git`, Callgrind; only
`LineMarkers::update` is measured, the rope edit happens in setup):

| Bench | Instructions |
|---|---:|
| `keystroke.char_in_unchanged_line` | 3,971 |
| `keystroke.char_in_changed_line` | 4,067 |
| `keystroke.enter_mid_line` | 8,200 |
| `keystroke.join_lines` | 45,450 |
| `keystroke.paste_50_lines` | 76,913 |
| `paint_rows.rows_60` | 1,023 |
| `recompute_whole_file.large_file_10k` | 8,536,489 |
| `base_lines_10k` | 1,246,293 |

Wall clock (`examples/markers_timing.rs`, 20,000 iterations):

| Case | Median | p99 | Max |
|---|---:|---:|---:|
| typing at one place (char; newline every 40) | 0.47 µs | 3.8 µs | 16 µs |
| backspacing it | 0.43 µs | 3.8 µs | 23 µs |
| paste / delete 50 lines | 2.2 µs | 3.7 µs | 17 µs |
| whole-file recompute (n = 200) | 677 µs | 710 µs | 726 µs |

The target was "well under 1 ms per typical edit". The worst p99 is 3.8 µs, about
260× under it, and the zero-allocation test passes.

Typing a long insertion inside one base line used to cost 53 µs per keystroke and
ended in a coarse block. The in-order path for short-vs-long windows (ADR 0221) fixed
that.

Memory per open file: the base blob (shared), 12 B per base line, 8 B per buffer row,
16 B per hunk, and up to 264 KB of Myers trace, reached only after a large window.
That is about 200 KB plus the text for 10k lines.

Diff libraries for whole-file and diff-view diffs (same fixture, median of 50 runs,
including each library's interning):

| Edits | imara-diff Histogram | imara-diff Myers | similar Myers | similar Patience |
|---:|---:|---:|---:|---:|
| 20 | 640 µs | 534 µs | 1,200 µs | 1,555 µs |
| 500 | 2,036 µs | 734 µs | 2,377 µs | 1,796 µs |

## No writes

`tests/no_writes.rs` uses a repository in which `git status` itself rewrites
`.git/index`; a sensitivity test shows this, and shows that the snapshot catches it. It
runs every ide-git operation, including the service with its watcher, and then checks:
- every file's length, mtime and contents are unchanged;
- a recursive watcher saw no event other than access.

See ADR 0223.

## P-02: untracked files from the project tree

Ticket P-02, ADR 0263. A whole-worktree pass can take untracked files from ide-fs's
`ProjectTree`, which the file tree already holds, instead of walking the worktree again.
gix then checks only tracked files (stat comparison) plus the directories the tree did not
load.

Command: `status_vs_git -- <repo> 21`. Values are the median (min–max). The ide-fs walk is
reported separately because the file tree pays for it anyway.

| big100k (81 changes) | gix full walk (before) | **tree (after)** | git |
|---|---:|---:|---:|
| first status, load 3–6 | 63.9 ms (62.4–74.7) | **37.3 ms (35.6–41.9)** | 50.0 ms (48.0–56.9) |
| first status, load 9.5 | 67.8 ms (66.6–81.4) | **38.7 ms (37.3–44.2)** | 64.0 ms (55.6–139.6) |
| ide-fs walk (paid by the file tree) | — | 28.3–30.3 ms | — |

The tree path's split:
- index read: 11.0 ms;
- `HEAD` tree vs index: 29.2 ms, in parallel with the rest;
- tracked stat pass plus the untracked merge: 17.4 ms;
- 0 scoped directories.

The remaining floor gap is the `HEAD`-tree diff, which still does not use the cache-tree
extension.

| phoenix copy (1.5k files) | gix full walk | tree | git |
|---|---:|---:|---:|
| stat-dirty | 11.7 ms | 11.6 ms | 68.9 ms |
| clean | 3.14 ms (min 2.06) | **1.34 ms (1.24–2.19)** | 3.03 ms |

Equivalence:
- Every status test asserts that the tree path equals gix's full walk.
- `tests/untracked_tree.rs` (randomized, git as the oracle) matched git in 600 of 600
  cases.
- In 13 of those cases, gix's own walk differs from git. It does not collapse an
  untracked directory whose subdirectory holds an ignored file (ADR 0263); the tree path
  matches git there.
