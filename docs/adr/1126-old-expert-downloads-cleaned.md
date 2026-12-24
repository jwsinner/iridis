# 1126 — Old Expert downloads are removed from the cache, within bounds

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch L, under spec §13.0 · **Tickets:** hardening L (EXP-08) · **Related:** ADRs 0081, 1080

## Context
Each pinned Expert version is downloaded to `<cache>/expert/<version>/` (about 60 MB).
Nothing removed older versions, so every bump left one behind, plus any `.part` file of an
interrupted download. Burrito, which Expert is packaged with, cleans its own older
extractions of the same app (`maintenance.zig`, `do_clean_old_versions`, read for this
decision), so Iridis leaves Burrito's folder alone.

## Decision
Once per IDE process, after the pinned binary is found or downloaded,
`provision::clean_old_versions` removes at most 8 version folders. A folder is removed only
if it is not the pin, its name looks like a version, and it holds nothing but `expert*` and
`.expert*.part` regular files. Anything else (a user's file, a symlink, a folder) keeps the
folder, which is then listed as kept. `.part` files older than 24 h in the pin's folder go
too. One log line says what was removed and kept. Errors are ignored: the next start
retries.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Remove only folders that hold nothing but Expert's files, 8 at most** | A directory listing per start, off the UI thread | Disk use bounded | — | None found: unknown content is kept |
| B. Remove every folder but the pin | Same | Same | — | Deletes what a user put there |
| C. A setting to keep N versions | — | No one needs to roll back a pinned server | A setting nobody reads | — |
| D. Nothing | — | 60 MB per bump, forever | — | — |

## Tests
`crates/ide-lsp/src/provision.rs::tests::old_versions_are_cleaned_and_the_pin_kept`: old
versions and a stale `.part` removed; the pin, a folder with a user's file and a
non-version folder kept. Nothing on main removed old folders.
