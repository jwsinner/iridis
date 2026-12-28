# 1432 — Every package carries Iridis' own `LICENSE` and `NOTICE`

**Status:** accepted
**Date:** 2026-12-28 · **Decided by:** lead, under spec §13.0 · **Tickets:** F-02 · **Related:** ADRs 1430, 0281, 1213

## Context
ADR 1430 made Iridis Apache-2.0. Until now the downloads shipped `THIRD-PARTY-NOTICES.txt`
but not Iridis' own licence, so someone with only the download couldn't tell what terms
Iridis itself is under. As the licensor, the project isn't obliged to include the text, but
Apache-2.0 §4 asks anyone who redistributes the download to pass `LICENSE` and `NOTICE` on,
which is easiest when the download already contains them.

## Options considered
1. **Read the files from the checkout when packaging.** This puts a file read and its
   error path in each of the three packagers.
2. **Embed them in xtask with `include_str!`** (chosen). There is one list for all three
   packagers, and the text is always that of the commit xtask was built from, which is the
   commit being packaged. The packagers already refuse a dirty tree.
3. **Link to the licence in the README only:** that doesn't survive a copy of the
   download.

## Decision
`xtask::demo::LICENCE_FILES` holds `LICENSE` and `NOTICE`. Each package carries them at
its top, next to `THIRD-PARTY-NOTICES.txt`:
- **Linux:** the tarball, and `install.sh` checks for them and copies them into
  `~/.local/opt/iridis/<version>/`.
- **Windows:** the zip, with CRLF line endings like the README, for Notepad.
- **macOS:** the zip, and also inside `Iridis.app/Contents/Resources/`, as the notices are, so
  they stay with the app when it is moved on its own.

The test `the_packaged_licence_is_the_repositorys` checks that the embedded text is the
repository's. The layout tests list the new paths.

## Consequences
- Each package grows by about 12 KB.
- **The package READMEs** (Linux, Windows, macOS) say where the licence is.
- **The build guides** list the new files.
