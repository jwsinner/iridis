# 0512 — Generators: capture the change by comparing the scratch with its mirror; apply writes the preview's bytes

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for C-17, under spec §13.0 · **Tickets:** C-17

## Context
Acceptance: the diff shown for `phx.gen.live` and `phx.gen.auth` on `fixtures/phoenix` is
byte-identical to what Apply writes. Generators are not deterministic: migrations are named
by the current second (`20261219010203_create_items.exs`), so running the generator again
on Apply would write a different file name than the one previewed; Igniter tasks may also
depend on the time or on what is installed.

## Alternatives
| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| A. Preview with a dry run, Apply runs the generator for real | Runs twice | Timestamps and random values differ from the diff | — |
| B. Parse the generator's `* creating` log | Cheap | Misses edits made by `inject`, Igniter, formatters | — |
| **C. After the run, compare the scratch with the mirror (stat, then bytes); Apply copies those bytes** | 0.4 ms (live), 1.1 ms (auth) to capture | Exactly what will be written | — |

## Decision
- `ChangeSet::capture` walks the scratch, compares each file's stat with what the mirror
  recorded, and reads and byte-compares the ones that differ; new and removed files are
  listed. Files rewritten with the same bytes are not changes.
- A project file whose stat changed while the generator ran is listed as `stale`
  (`ChangedDuringPreview`): the generator saw an older version, so Apply refuses it until
  it is unticked or previewed again.
- Apply (`ChangeSet::apply`) checks every included file first (edited and removed files
  must still hold the preview's `before`; new files must not exist), then writes each
  `after` through a temporary file, `fsync` and a rename, keeping a new file's executable
  bit. A failed write rolls back the files already written. Nothing runs again.
- An edit Iridis adds to the change (the routes, ADR 0515) goes through
  `ChangeSet::with_edit`, so it is in the diff before Apply.

## Consequences
The gated tests run the real generators on a copy of `fixtures/phoenix`, apply, and assert
that every written file equals the diff's bytes, that no other file changed, and that the
migration name on disk is the one previewed.
