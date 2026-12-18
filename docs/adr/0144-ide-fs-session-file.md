# 0144 — Session file: one JSON file per project root, atomic writes, opaque UI state

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for B-03/B-06, under spec §13.0 (lead agent reviews) · **Tickets:** B-06 (UX-02, `ttw.s1`)

## Context
B-06: "session file read before the first frame where possible". Spec §8.6: alpha
persistence is plain files in the OS app-data directory, no SQLite. The core keeps open
documents in order, the active one, cursor/scroll as opaque data from the UI, and the
project root; window layout is the UI's.

## Research
- Size: 50 documents with paths, view state and stamps plus 2 KB of layout ≈ 14 KB.
- Measured (release, warm): `SessionStore::load` median 20 µs, p99 34 µs; `load_last`
  24 µs; JSON parse alone ≈ 143k instructions. A cold read adds one small-file read
  (≈ 0.1 ms NVMe). All far below one frame.
- `serde` and `serde_json` are already workspace dependencies (ide-lsp, ide-mix …): no
  new crate, no extra build time.
- Atomic write = temporary file in the same directory + fsync + rename (as ide-doc's
  recovery snapshots, ADR 0123).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. JSON (serde) per root, `<dir>/<xxh3(root)>.json` + `last.json`; opaque strings for view/layout; format version, unknown fields ignored** | 20 µs load | Human-readable, diffable, schema in Rust types; additive evolution | UI stores whatever it wants | — |
| B. TOML | Similar | Readable; awkward for arrays of records | — | One more format |
| C. Hand-written line format | Fastest by a few µs | Escaping and parsing code to own | — | Bugs in an edge (newlines in opaque data) |
| D. bincode / postcard | Fastest | Not human-readable; versioning is manual | — | Silent breakage across versions |
| E. SQLite | Slowest to open | Query power not needed | — | Spec §8.6 says no SQLite in alpha |

## Decision
Option A (`ide_fs::session`): `Session { format, root, documents: Vec<SessionDoc { path,
view, stamp: Option<SavedStamp { len, mtime_ns, hash }> }>, active, layout }`;
`SessionStore::{new(dir), load(root), load_last(), save(&session), remove(root)}`.
An unreadable, foreign-format or mismatched file loads as `None` (start empty) rather
than an error. The stamp tells restore whether a file changed while the IDE was closed
(compare with ide-doc's recovery snapshot, ADR 0123).

## Reasoning
1. **Performance.** Tens of microseconds; nothing to gain from a binary format.
2. **Developer experience.** Readable files make support and debugging easy; serde types
  are the schema.
3. **UI polish.** The UI owns its state's shape (opaque strings) and can evolve it without
  core changes.

## Consequences
- The GUI writes the session on change (debounced) and on exit, reads it before opening
  the window (README, "GUI integration"); the directory is `<app data>/sessions`.

## How to overrule
Replace `serde_json` calls in `session.rs`; the types stay.
