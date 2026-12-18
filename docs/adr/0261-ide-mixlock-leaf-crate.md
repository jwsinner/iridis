# 0261 — `mix.lock` parser moves to a leaf crate, `ide-mixlock`, shared by ide-hex and ide-index

**Status:** accepted (lead agent reviews)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for P-01, under spec §13.0 · **Tickets:** P-01

## Context
P-01 keys the dependency index cache by `mix.lock` entries (ADR 0260). The ticket says to
reuse ide-hex's `MixLock` parser and, if a dependency on ide-hex is the wrong layering, to
explain the alternative.

A dependency on ide-hex would be a cycle. ide-hex already depends on ide-index: its edit
planner uses ide-index's tree-sitter grammar (ADR 0232). It would also be the wrong
direction regardless. ide-index is a hot crate (perf/hot-crates.toml) and is UI- and
network-independent. ide-hex brings ureq, TLS and serde_json, which the index has no use
for.

## Decision
Create `crates/ide-mixlock`, a crate with no dependencies. It holds the existing parser
verbatim: `Term`, the literal-term reader, `Source`, `LockDep`, `LockEntry`, `MixLock` and
the tests. Two fields are added to `Source::Hex`:
- `inner_checksum` (tuple element 4);
- `outer_checksum` (element 8, absent in old locks).

ADR 0260 needs these to match the installed `.hex` marker.

ide-hex depends on it and re-exports the types from `ide_hex::lock`. Existing callers are
unchanged: `ide_hex::lock::MixLock` still resolves. ide-index depends on it directly.

The parser reads text and never evaluates it, so it is safe in untrusted projects (ST-01).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| **A. Leaf crate `ide-mixlock`** | ide-index's build gains one small crate, not ureq/rustls/serde | One parser, one test suite; no cycle; ide-hex's API unchanged through the re-export | — |
| B. ide-index depends on ide-hex | Cycle: ide-hex → ide-index already. Even without the cycle, the network stack would end up in the hot crate's dependency tree | Not buildable | — |
| C. Copy the parser into ide-index | Same runtime | Two parsers drift; a fix in one misses the other | Inconsistent dependency status between the Hex panel and the index |
| D. Move the parser into ide-index and have ide-hex use it from there | Same | The index crate would own a lock-file format unrelated to indexing, and the checksum fields ide-hex needs would land in a hot crate | — |

## Consequences
- `crates/ide-mixlock` is not a hot crate: the lock is parsed once per open, not per keystroke
  or frame.
- New lock fields go in ide-mixlock. ide-hex's `installed_status` and `ProjectDeps` stay in
  ide-hex.

## How to overrule
Fold the crate into ide-hex and give ide-index a copy (option C). Nothing outside these two
crates refers to `ide_mixlock`.
