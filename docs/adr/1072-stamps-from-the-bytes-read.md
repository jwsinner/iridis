# 1072 — Disk stamps come from the bytes read, and whole-second times are not trusted

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch H, under spec §13.0 · **Tickets:** hardening H (VSC-06, JB-04) · **Related:** ADRs 0121, 1070, 1073

## Context
A document's `DiskStamp` (length, modification time, xxh3 of the content) says what the file
on disk looked like when it was read or saved. The save conflict check and the external-change
check (`disk_state`) compare against it. On main the stamp was built from a `metadata()`
call made *after* the read, on the path:

- **VSC-06.** Another program rewriting the file in place (`File.write` in a formatter or
  generator truncates, then writes) can be caught half-way. The editor gets the first part
  of the file, while the stamp has the length and time of the finished file. Later checks
  find length and time equal and say "unchanged". The half file is now the buffer, and the
  next save writes it back. In the new test, an 8 MiB file rewritten in a loop by another
  thread was read 200 times. On main the stamps didn't match the bytes read: one read got
  61,440 bytes and was stamped with a length of 0, from a `stat` taken just after the next
  truncation.
- **JB-04.** On file systems with whole-second or two-second times (FAT and exFAT USB
  drives, HFS+, many SMB and VM shares), a same-length rewrite within the same second keeps
  both the length and the time. `disk_state` returned "unchanged" without reading. The next
  save overwrote the other program's change with no conflict.

## Research
- **VS Code** compares `mtime` and `size` from a `stat` and, in its save path, the `etag`
  made of them. It has had reports of both failures (the catalogue's VSC-06 and IntelliJ's
  IJPL-258065).
- **IntelliJ** keeps a timestamp and length per file and re-reads on a mismatch; its
  reports on coarse file systems match JB-04.
- **Vim** compares `mtime` and size (`:checktime`). It has the same blind spot on coarse
  times.
- **Linux's own times:** ext4, XFS and btrfs keep nanoseconds. The kernel's clock tick
  (about 4 ms) is the real step, so two writes within one tick can share a time, though not
  in the probe (0 of 200 missed).
- **Fractions of a second:** FAT stores 2 s, HFS+ 1 s, and SMB1 and many FUSE mounts whole
  seconds, so their times have no fraction. On a nanosecond file system a time with no
  fraction is a one-in-a-billion chance.

## Decision
- **One handle, stamp from the bytes.** `read_stamped(path)` opens the file once. It takes
  `fstat` before and after reading to the end, and builds the stamp from the bytes it got:
  their length and their hash. If the handle's length or time changed during the read, it
  reads again, up to four times. If the file keeps changing, the stamp gets no time (`None`),
  so every later check hashes the content instead of trusting the time. `LoadedFile::read`
  and `disk_state`'s re-read use it.
- **A save's stamp** takes its time from the written file's own handle (`Written::modified`
  in `ide-write`), not from a later `stat` of the path. Its length and hash are those of the
  bytes written.
- **Whole-second times are not trusted** (`ide_doc::time_is_fine`). `disk_state` and
  `ide-fs`'s conflict-checked write take the "same length and time, so unchanged" shortcut
  only when the time has a fraction of a second. Otherwise they read and hash. On coarse file
  systems each check costs one read of the file. On others, nothing changes.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Stamp from the bytes and the same handle; distrust whole-second times** | one extra `fstat` per read; a read per check on coarse file systems only | two small functions, tested with a writer thread and with forced times | — | a file that never stops changing is hashed on every check (correct, and rare) |
| B. Always hash on every check | a full read for each open file on every focus change | simplest | — | wasted I/O for large files on every focus-in |
| C. Hash when the time is within 2 s of the stamp's capture | the same as A on fine file systems | the stamp must carry when it was taken (a field in a public struct used across crates) | — | still misses a coarse-time rewrite noticed later than 2 s |
| D. Keep `stat` after read (main) | — | — | — | VSC-06 and JB-04 stay |

## Tests
`crates/ide-doc/tests/save_safety.rs`:
- `a_read_caught_mid_write_is_never_stamped_unchanged` (main: a 61,440-byte read stamped
  with a length of 0);
- `a_same_length_change_with_a_coarse_time_is_seen` (fails without `time_is_fine`).

`crates/ide-fs/src/stamp.rs`: `a_same_length_change_with_a_coarse_time_conflicts` (fails
without it).
