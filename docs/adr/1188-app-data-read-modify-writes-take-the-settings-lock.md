# 1188 — Every read-modify-write of `settings.txt` and `keymap.txt` takes `settings.lock`

**Status:** accepted; amended by ADR 1201 (Open Settings File takes the lock off the UI thread)
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch Q, under spec §13.0 · **Tickets:** hardening Q (finding 9) · **Related:** ADRs 1023, 1070, 1076, 0749

## Context
`Settings::update` reads `settings.txt`, changes one key and writes it back under the
cross-process lock `settings.lock` (ADR 1076), so two windows, or two Iridis processes, never
undo each other's change. Two other read-modify-writes skipped the lock:

- **Open Settings** adds the commented key list (ADR 1023) to a file a palette toggle wrote.
  It read the file, appended, and wrote it. A toggle in another Iridis between the read and
  the write was undone. It also made a starting file when there was none, after an
  unlocked `exists()` check.
- **Import from Neovim** (ADR 0749) reads `keymap.txt` again, puts its block in, and writes
  it. A second import, or Open Keymap making its starting file, could be overwritten the
  same way.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. One helper, `settings::with_lock(dir, f)`, used by `update_in`, the key list, the starting files and the import** | One `flock` per change, uncontended in practice | One rule for the folder | — | Open Settings waits while another Iridis writes (milliseconds) |
| B. A lock per file (`keymap.lock`) | The same | Two rules | — | A third file in the folder |
| C. Compare-and-swap on the file's stamp, retrying | No lock | More code at each writer | — | A retry loop on every writer |

## Decision
**A.**
- `crate::settings::with_lock` opens and locks `settings.lock` in the folder, runs the
  closure and lets go. `update_in` is now `with_lock` around the read, change and write.
- `open_user_file` adds the key list and makes a missing starting file inside one
  `with_lock`; the existence check is inside it too.
- The Neovim import's write (`nvim_import::view::write_import`) reads `keymap.txt` again and
  writes it inside `with_lock`, on the background executor as before.

## Tests
- `workspace_chrome.rs::the_key_list_waits_for_the_settings_lock`: another writer holds the
  lock, read the file, and writes a change after the append started. It failed on main: "the
  key list was lost".
- `nvim_import/view.rs::the_keymap_import_waits_for_the_settings_lock`: the same with
  another import's line. It failed on main: "the import was lost".
