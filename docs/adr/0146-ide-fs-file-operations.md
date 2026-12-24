# 0146 — File operations: no-clobber create and rename, delete only through a confirmed request, no trash yet

**Status:** accepted; its "no trash yet" superseded by ADR 1090 (delete to the system trash)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for B-03/B-06, under spec §13.0 (lead agent reviews) · **Tickets:** B-03 (ED-04)

## Context
ED-04: create, rename, delete (confirm), reveal. B-03: "delete asks for confirmation";
the core must never delete without the caller confirming.

## Research
- `std::fs::rename` replaces an existing target on every OS (Windows: std passes
  `MOVEFILE_REPLACE_EXISTING`). Linux `renameat2(RENAME_NOREPLACE)` (rustix) refuses
  atomically; some file systems return `EINVAL` → check-then-rename fallback.
- Case-only renames (`a.ex` → `A.ex`) on case-insensitive file systems: the target
  "exists" (it is the source); comparing canonical paths detects it.
- Moving to the OS trash would need the `trash` crate (MIT) with per-OS code (Windows
  `IFileOperation`, macOS `NSFileManager`, freedesktop trash spec) — new dependency and
  untestable on two of three OSes here.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `create_file`/`create_dir` (`create_new`), `rename`/`move_to` (no clobber; case-only allowed), `request_delete(path) → DeleteRequest { counts }` whose `confirm()` is the only delete; name validation incl. Windows reserved names** | Trivial | Type-enforced confirmation (`#[must_use]`, no other delete API) | Dialog can say "Delete lib/ (42 files, 3 folders)?" | Permanent delete |
| B. Same, but delete to the OS trash | Same | New per-OS dependency | Undo-able deletes | Untested on macOS/Windows here |
| C. A `delete(path, confirmed: bool)` flag | Same | Easy to pass `true` carelessly | Same as A | — |

## Decision
Option A. Trash support (B) is a follow-up for the GUI ticket once it can be tested on
all three OSes; the API would add `DeleteRequest::confirm_to_trash()`.

## Reasoning
1. **Performance.** n/a (counting stops at 100k entries).
2. **Developer experience.** A deletion cannot happen without a value that came from
  `request_delete`, and the request describes exactly what the user is confirming.
3. **UI polish.** Validation errors are plain sentences for inline display.

## Consequences
After an operation the GUI calls `FsWorkspace::refresh(parent)` for an immediate tree
update (the watcher would catch it ≈ 50 ms later anyway).

## How to overrule
Add trash support behind `DeleteRequest`.
