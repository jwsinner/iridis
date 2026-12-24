# 1262 — A settings change that panics loses only itself

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch Y, under spec §13.0 · **Tickets:** hardening Y (finding 3; review of batch W) · **Amends:** ADR 1242

## Context
ADR 1242's `settings-writer` thread coalesces the changes queued for one folder into one
read-modify-write, and catches a panicking job so the writer goes on. The catch was around
the whole job: one change that panicked unwound out of `update_in`, so nothing was written,
and every change queued with it (a zoom step, a toggle, possibly written seconds apart by
the user) was lost.

## Decision
`apply_each` runs each queued change in its own `catch_unwind`, on a copy of the settings:
a change that returns replaces them, one that panics is dropped whole (none of its edits
stay) and logged. The others are written in the same single write. The outer catch stays
for `Job::Run` and for a panic outside the changes.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. One `catch_unwind` per change, on a copy (chosen)** | A clone of a small struct per change | Only the bad change is lost | — | — |
| B. One `catch_unwind` per change, in place | No clone | Half of a panicking change's edits would be written | — | A half-set setting |
| C. Stop coalescing (one write per change) | One read and one `fsync`ed write per zoom step | — | — | Undoes ADR 1242's coalescing |
| D. Leave it (ADR 1242) | — | Every change queued with a panicking one is lost | — | — |

## Tests
- `crates/ide-ui/src/settings.rs::tests::a_panicking_change_loses_only_itself`: a font size,
  a change that sets Vim mode and then panics, and format on save, queued together and run
  by `write_loop`. **Main:** failed (no `settings.txt` written: "No such file or
  directory"); with the fix both good changes are written and Vim mode is not.
