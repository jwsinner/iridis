# 1184 — A file whose name is near the limit gets a shortened temporary name, and the sweep still knows it

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch Q, under spec §13.0 · **Tickets:** hardening Q (finding 5) · **Related:** ADRs 1070, 1151

## Context
Every write of a user file goes through `ide_write`, which writes a temporary sibling named
`.<name>.<tag>-<pid>-<seq>` first (ADR 1070). That adds 1 + the tag + the pid + the sequence:
about 23 bytes for `iridis-save`, up to 49 for the longest tag and a 20-digit sequence. A file
whose own name is longer than about 230 bytes could not be saved at all: creating the
temporary file failed with "File name too long (os error 36)", and the save, the settings
writer and every other writer refused. Names that long are rare but real (generated test
fixtures, snapshot files named after a test's full description, non-Latin names where each
character is 3 bytes).

## Research
- **Limits.** ext4, btrfs, XFS, tmpfs and APFS: 255 bytes per name. NTFS: 255 UTF-16 units,
  and a name never has more UTF-16 units than UTF-8 bytes, so 255 bytes is safe everywhere.
- **Vim** writes its backup as `<name>~` and fails the same way on a 255-byte name; it has no
  fallback. **Emacs** uses `.#<name>` lock files with the same problem. **VS Code** writes in
  place for user files, so it has no temporary name. **IntelliJ**'s safe write uses
  `<name>___jb_tmp___`, also 13 bytes longer, and reports the same error.
- **The sweep** (ADR 1151) must still recognise such a copy as Iridis's own, and must find the
  file it was for to tell an identical copy (removed) from a different one (trashed).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. When `.<name><suffix>` would pass 255 bytes, cut the name part to a prefix (on a character boundary) plus `~` and 16 hex digits of a hash of the whole name** | One length check per write; the hash only for long names | The sweep's parser accepts it unchanged; matching the hash finds the file | Long names save like any other | None found: the sweep's other conditions (tag, dead pid, age) are unchanged |
| B. A fixed short name for every write (`.iridis-<pid>-<seq>`) | Same | The sweep could no longer say which file a copy was for, so every leftover would go to the trash | — | Changes every temp name; older copies need both forms |
| C. Write long names in place | No temp file | One more path | Saves work | A crash mid-write leaves a torn file: the one thing ADR 1070 rules out |
| D. Refuse with a clearer message | — | Small | The user cannot save | — |

## Decision
**A.**
- `ide_write::temp_path` keeps `.<name>.<tag>-<pid>-<seq>` whenever it fits in
  `NAME_MAX` (255 bytes), so names and older leftovers are as before.
- Otherwise the name part is the name's longest prefix that fits (cut on a character
  boundary), then `ide_write::name_hash` (`~` and FNV-1a 64 in hex) of the whole name.
- `ide_write::temp_part_is_for(part, name)` says whether a name part stands for a file. The
  sweep uses it when the plain name is not in the folder, to find the file a shortened copy
  was for. An identical copy is then removed; anything else still goes to the trash.
- A user's file is never matched: the sweep still needs the leading dot, a known tag, a
  decimal pid of a process that has exited and the 10-minute age (ADR 1151), and the hash
  must match a file in the same folder.

## Tests
- `crates/ide-write/tests/faults.rs::a_file_with_a_long_name_can_be_saved`: names of 200,
  230, 240 and 251 bytes, and 125 two-byte characters. It failed on main: "230-byte name:
  cannot create a temporary file in … (File name too long (os error 36)); the file was not
  touched".
- `ide-write` unit test `long_names_are_shortened_with_a_hash`.
- `crates/ide-fs/src/delete/sweep.rs::shortened_copies_of_long_names_are_matched_to_their_file`:
  an identical shortened copy is removed, a different one trashed, and a user's
  `notes~0123456789abcdef.txt` stays. Without the lookup it failed: `removed` was `[]`, and the
  identical copy went to the trash.
