# 1235 — `cargo xtask check-private`: no tracked file holds the build machine's home folder or user name

**Status:** accepted. Amended by ADR 1236 (a Windows user name counts only where it names the account; more home forms; `--file`).
**Date:** 2026-12-24 · **Decided by:** lead, under spec §13.0 (founder: "clean up any privacy issues" after making the repo public) · **Related:** ADR 1211

## Context
The repository became public on 2026-12-24. A cleanup found this machine's details in
committed files: a terminal capture of `htop` (its process list and user name), a test
that used the user name as sample data, and six screenshots showing the home folder.
Nothing stopped them going in: the binary scan of ADR 1211 runs only on demo builds.

## Decision
A new check, `cargo xtask check-private`, reads every file `git ls-files` lists (up to
64 MiB each) and fails on any trace `linux::private_traces` finds: the home folder as a
path, and the user name as a whole word, in UTF-8 and UTF-16, with common account names
left out. It is one of the checks every batch runs before handing back, beside
`check-hot`.

## Alternatives
- **A git pre-commit hook.** Agents commit in worktrees, and hooks aren't versioned with
  the repo by default. A check in the batch list reaches everyone.
- **Only reviewing by eye.** That's what missed these.
- **OCR of screenshots in the check.** It would need tesseract in a container and minutes
  per run. Compressed files (PNGs, zips) are not scanned; the batch briefs say to look at
  each screenshot before committing it, and to take screenshots with a neutral home.

## Reasoning
1. **Performance.** No app change. The scan reads about 2,600 files in well under a second.
2. **Developer experience.** A failure names the file, the byte offset and the text
   around the trace, so the fix is obvious.

## Consequences
- History is not rewritten (founder's choice): two December 18 commits keep the old
  capture and test.
- Run on another machine, the check looks for that machine's home folder and user, which
  is what a contributor needs.
