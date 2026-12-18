# 0140 — Workspace walker: getdents on Linux, std elsewhere; ignore matching by gix-ignore

**Status:** accepted  
**Date:** 2026-12-18 (revised the same day: matcher replaced, see "Revision") · **Decided by:** implementing agent for B-03/B-06, under spec §13.0 (lead agent reviews) · **Tickets:** B-03, B-04, B-05, B-06

## Context
B-03: enumerate the workspace honoring ignore rules "at close to the filesystem's metadata
throughput" (`fs.walk` ≤ 3× floor on the large fixtures), and "ignore rules match
`git check-ignore` on the fixtures". ED-04: `deps/`, `_build/`, `.git` excluded from
ordinary search. The demo walk (ADR 0034) was a `read_dir` walk with a fixed skip list
and no ignore files. The ticket asks specifically about ripgrep's `ignore` crate.

## Research
- **Floor** (docs/perf/b-03-walk.md): on a warm cache the walk is kernel CPU in openat /
  getdents. On `~/.cargo/registry/src` (87k entries, real `.gitignore` files): raw
  getdents64 walk 48 ms; `std::fs::read_dir` walk 64 ms (one `CString` + `Arc` per
  entry, full-path resolution per directory); `ignore` without filters 74 ms; `ignore`
  with gitignore 146 ms. rustix's `RawDir` (safe getdents64 over a caller buffer) matched
  the raw libc walk (48 ms).
- **std on Windows** (rust 1.100 `sys/fs/windows.rs`): `FindFirstFileExW` with
  `FindExInfoBasic` but no `FIND_FIRST_EX_LARGE_FETCH` ("lets be conservative"). On macOS
  std uses `readdir` (getdirentries64), not `getattrlistbulk`. Neither can be measured
  here (no machine); `examples/walk_ratio.rs` measures it on the reference machines.
- **License:** `ignore` 0.4.35 and `globset` are `Unlicense OR MIT`; cargo-deny accepts an
  `OR` expression when one side (MIT) is allowed, so deny.toml needs no change. `ignore` is
  already in the graph (gpui-component → rust-i18n). It is used here only as a
  dev-dependency comparator.
- **Semantics to meet** (gitignore(5), git-config(1) `core.excludesFile`/`core.ignorecase`,
  gitrepository-layout(5) for `info/exclude`, `commondir` and `gitdir:` files; and
  black-box answers from `git check-ignore`): per file the last matching pattern wins;
  precedence is the file in the deepest directory, then `.git/info/exclude`, then
  `core.excludesFile` (default `$XDG_CONFIG_HOME/git/ignore`); "it is not possible to
  re-include a file if a parent directory of that file is excluded"; patterns without a
  slash match the basename at any depth; a leading or middle slash anchors; a trailing slash
  matches directories only; `**` only between slashes crosses directories; trailing spaces
  are dropped unless escaped.
- **Matcher crates.** `gix-ignore` 0.25 + `gix-glob` 0.30 (gitoxide, MIT OR Apache-2.0)
  parse ignore files and match with git's documented semantics; the precedence across
  files, file discovery and the excluded-parent rule stay in our code (written from the
  documentation above). `ignore::gitignore::Gitignore` (Unlicense OR MIT) builds a
  `globset` (regex) per file.
- **Parity, measured.** `tests/ignore_parity.rs` runs git 2.43 `check-ignore --stdin` as a
  black box on a curated repository (negation, directory-only, nested `.gitignore`,
  anchored, escaped `#`/`!`/space, CRLF line, `**` forms, classes, `info/exclude`, global
  excludes, a root that is a subdirectory of the repository) and on 300 random pattern
  sets over a fixed tree (longer runs with `IDE_FS_PARITY_ROUNDS`/`IDE_FS_PARITY_SEED`).
  With gix: the curated repository agrees fully; 30,000 random rounds (ten seeds) give
  19 rounds that differ, every one only on the known difference below, none otherwise. A
  sweep of all 41,370 single patterns of up to four fuzz tokens over the same tree differs
  from git on 20, all of that form. The same sweep (up to three tokens, 5,908 patterns)
  with `ignore::gitignore` differs on 38, mostly directory-only patterns (`*/`, `**/`,
  `/*/`).
- **Known difference (gix vs git 2.43).** A run of asterisks right after a character other
  than `/` that ends the pattern or precedes `/` — `a**/b`, `x**/`, `/a**`. gitignore(5)
  calls these "regular asterisks" (so `a**/b` means `a*/b`); gix follows the documentation,
  git's matcher also lets them cross `/` (`/a**` ignores `a/b`, `x**/b` ignores `x/a/b`) and
  lets `**/` match nothing (`a**/b` ignores `ab`). The Phoenix generator's `.gitignore`
  (our fixture) has no `**` at all; the form contradicts the documentation, so it is
  unlikely in hand-written files. The
  test marks these as known differences (`known_difference` in the test) and pins four
  cases in `known_differences_from_git`, which fails if gix or git changes.
- **Matcher cost** (Callgrind, Phoenix `.gitignore` against 1,000 typical paths): gix
  714 instructions per path; `ignore::gitignore` 1,136; the discarded port (option F) 888.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Own walker (rustix getdents64 + openat on Linux, std `read_dir` elsewhere) + `gix-ignore` matcher** | 1.48–1.62× floor (medians of six loaded runs); 2.4–3× faster than `ignore` single-threaded; zero allocation per entry on Linux; matching allocates nothing, 714 instructions per path | ~250 lines listing + ~300 lines discovery/precedence glue to own; matcher maintained upstream; parity checked against git by tests that run git | Output directly in display order (no re-sort) | One known difference from git on a pattern form that contradicts gitignore(5) (`a**/b`); 12 small crates added to the graph (gitoxide family, MIT OR Apache-2.0) |
| B. `ignore::WalkBuilder` (+ parallel) | 3× floor single-threaded; parallel helps on wide trees but output order is nondeterministic and needs a sort | Least code; ripgrep-proven | Needs re-sorting into the tree's order | More differences from git (38 of 5,908 single patterns in our sweep, mostly `*/`-style); per-entry `DirEntry` + `PathBuf` allocations; hard to hit "≤ 3× floor" with margin |
| C. Own walker + `ignore::gitignore::Gitignore` matcher | 1.6× A's matching instructions (1,136 per path); builds a `Candidate` per path | No new crates (already in the graph) | Same as A | Same semantic differences as B |
| D. std `read_dir` everywhere + `gix-ignore` | ~1.35× worse floor on Linux | No unsafe-adjacent code at all | Same | — |
| E. Raw `FindFirstFileExW` + LARGE_FETCH on Windows now | Likely better on Windows | Untestable here (no Windows machine); `unsafe` FFI | — | Risk of a broken file tree in the Windows demo |
| F. Own matcher translated from git's C sources (the first version of this ADR) | 888 instructions per path, walk 1.48–1.60× floor | ~450 lines to own | Same as A | **Rejected: licence.** A translation of GPL-2.0 code is a derivative work, and project policy bans GPL/LGPL/AGPL code outright. Removed before merge; not to be rewritten from memory of that source either |

## Decision
Option A. On Linux/Android the listing uses rustix `RawDir` with one reused 64 KiB buffer
and `openat` relative to the parent's descriptor (`d_type` for kinds; `statx` only for
`DT_UNKNOWN` and symlinks); elsewhere `std::fs::read_dir`. Both feed one `Listing`;
a test checks they agree on Linux. Patterns are parsed and matched by `gix-ignore` /
`gix-glob` (`$` has no special meaning: precious files are off). Ignore rules:

- `.gitignore` in every walked directory, `.ignore` (ripgrep's convention) above it in the
  same directory, ignore files of directories between the git top level and the root,
  `.git/info/exclude` (worktrees: the `commondir`), `core.excludesFile` read from git
  config files (no `git` process: spawning git costs milliseconds on the `ttw.s1` path).
- `.gitignore` applies even without a `.git` (a fresh `mix new` project has one before
  `git init`); paths are matched relative to the git top level when there is one.
- A file inside an ignored directory is ignored, whatever later rules say (gitignore(5)).
- Case folding from `core.ignorecase` in `.git/config`, else the OS default (on for
  Windows and macOS, as `git init` sets it there).

## Reasoning
1. **Performance.** The walk adds ≈ 50–60% to the kernel's own work, the ticket allows
   200%; gix matches faster than the other two matchers measured, and the `ignore` crate's
   walker would use the whole allowance and more on rule-heavy trees.
2. **Developer experience.** The pattern semantics live upstream in a maintained crate
   whose goal is git compatibility; our part is the documented precedence and discovery.
   Two tests run git itself, so a new disagreement is a failing test, not a user report,
   and the one known difference is pinned.
3. **UI polish.** The walk produces display order and git-matching "dimmed" entries.

Windows `LARGE_FETCH` (option E) is deferred, not rejected: it needs a measurement on the
reference machine first.

## Revision
The first version of this ADR chose option F, a line-by-line translation of git's
`wildmatch.c` and `dir.c`. The lead agent blocked the merge: git is GPL-2.0, a translation
is a derivative work, and the project bans GPL-family code regardless of performance. The
translated code was deleted (not rewritten), the matcher is now `gix-ignore`, and the
remaining glue was reviewed against the documentation it implements. Measured effect: walk
instructions 27.06 M → 25.75 M (−4.8%), matching 888 → 714 instructions per path; parity
unchanged except the known difference above.

## Consequences
- `crates/ide-fs/src/{ignore,sys,walk}.rs`; `tests/ignore_parity.rs` (skips when git is
  absent); `examples/walk_ratio.rs` for Tier 3 runs on macOS and Windows.
- Follow-up when Windows numbers exist: a `FindFirstFileExW(FindExInfoBasic,
  FIND_FIRST_EX_LARGE_FETCH)` listing in `sys.rs` if the walk is far above that floor
  there; likewise `getattrlistbulk` on macOS.
- B-05 (project search) should take its file list from the tree (ordinary files) rather
  than walk again; ADR 0147 covers ide-index.

## How to overrule
Switching to `ignore` (B or C) replaces `ignore.rs` (and for B `walk.rs`'s listing) behind
the same `ProjectTree` API; `tests/ignore_parity.rs` then lists the differences it has from
git through `known_difference`.
