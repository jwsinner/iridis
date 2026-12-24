# 1076 — Settings never overwrite a file this build can't read; one writer at a time

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch H, under spec §13.0 · **Tickets:** hardening H (JB-05) · **Related:** ADRs 0451, 1023, 1070

## Context
`settings.txt` begins with the header `iridis-settings 1`. On main, `Settings::load` read
an unknown header, or anything that wasn't the format, as the defaults. The next change
(toggling Vim mode, accepting the welcome page's choice) wrote the defaults plus that one
change over the user's file:

- a settings file from a newer build was reset by an older one;
- so was a hand-edited file with a typo in its header;
- the settings writer used a fixed `settings.txt.tmp`, so two Iridis processes changing a
  setting at once shared it, and one change was lost;
- no `fsync`, so a crash just after a change could leave an empty file.

## Research
- **IntelliJ:** IJPL-39459 (settings reset after an update), IJPL-8341 (lost after a crash),
  IJPL-225409 (two writers). JetBrains keeps a backup of options files and refuses to
  overwrite ones it fails to parse.
- **VS Code** shows "Unable to write into user settings… Please open the user settings to
  correct errors/warnings" and doesn't write while the JSON doesn't parse.
- **Vim** never writes `vimrc` itself.

## Decision
- **`Settings::parse_checked`:** an empty file reads as the defaults (nothing to lose).
  Otherwise the first line must be this build's header, or the file is unreadable.
- **`Settings::update`** (every change goes through it) does the following, in order:
  1. Take an exclusive lock on `settings.lock` in the data folder (`File::lock`: `flock` or
     `LockFileEx`). Changes from two windows, two processes or two threads apply one after
     another.
  2. Read the file again, apply the change, and write through `ide-write` (ADR 1070): a
     unique temporary file, `fsync`, rename, and a symlinked `settings.txt` (dotfiles) stays a
     link.
  3. If the file can't be read (unknown header, not UTF-8), it isn't written. Its bytes are
     copied to `settings.txt.bak`, the change isn't saved, and the log says why.
- **At start**, if the file is unreadable, a notice says so once: "… is not a settings file
  this build can read: settings changes are not saved until it is fixed or removed". The app
  runs on the defaults in memory.
- **The keymap import** and the settings file's key list (Open Settings File) write through
  `ide-write` too. The key list is only appended to a file `parse_checked` accepts.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Refuse to overwrite, keep a `.bak`, lock, safe writer** | one lock and one small read per change (off the UI thread) | one function every change goes through | a notice at start explains why changes don't stick | changes aren't saved until the file is fixed |
| B. Keep unknown lines and write them back | the same | a newer format may not be line-based; merging blind is guesswork | changes stick | a newer build's file is changed by an older one |
| C. Reset to defaults with a `.bak` (main, plus a backup) | — | — | the user's settings vanish until they find the backup | the class JB-05 describes |
| D. Per-process settings files | — | — | settings differ between windows | — |

## Tests
`crates/ide-ui/src/settings.rs`:
- `an_unreadable_file_is_kept_and_backed_up`: a newer header and bytes that aren't text
  are both kept unchanged and copied to the backup; an empty file is written;
- `two_writers_lose_neither_change`: 40 rounds of three threads, each changing a different
  setting through the file lock only; no change lost;
- `a_symlinked_settings_file_stays_a_link`.
