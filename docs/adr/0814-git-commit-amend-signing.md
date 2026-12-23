# 0814 — Commit and amend: `git commit -F -` (`--amend`), the user's signing and hooks untouched; signing failures named; 600 s timeout and Cancel; skipped hooks listed in an untrusted folder

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-09b, under spec §13.0 · **Tickets:** C-09b · **Related:** ADRs 0810, 0811, 0821

## Context
"Signing: don't force or disable; pass the user's config through; a signing prompt or
failure shows a clear error, never hangs. Commit never hangs the UI: timeout and cancel."

## Research
- `git commit -F -` reads the message from stdin: no temporary file, no editor, any
  characters. `commit.cleanup` and `commit.template` still apply as configured (a
  template is only used when git opens an editor, so with `-F` it is not).
- Signing: `commit.gpgsign`, `gpg.format` (`openpgp`, `x509`, `ssh`), `user.signingKey`.
  With no terminal, gpg's curses pinentry fails at once with "Inappropriate ioctl for
  device"; a graphical pinentry or a running agent works. `ssh-keygen -Y sign` with a
  locked key and no agent fails with its own message. A program that waits anyway is
  stopped by the timeout or Cancel.
- Failure texts: git prints "gpg failed to sign the data" (all git versions since 2.0),
  ssh-keygen and gpg add their own. These are program names and stay English in
  translations. "nothing to commit" / "no changes added to commit" mean nothing staged.
- Hooks: `pre-commit` and `commit-msg` may run test suites; 60 s would cut them off.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `git commit -F -`; classify failures (Signing, NothingToCommit, other with git's text); 600 s timeout; Cancel stops the tree** | One process | Hooks and signing as configured | The outcome under the box: summary + short id, or the error with git's output | A hook longer than 10 minutes is stopped |
| B. `-m <message>` | Same | Message on the command line (visible in `ps`) | — | Length limit on Windows |
| C. Disable signing when no terminal | — | Silently unsigned commits | — | Breaks repos that require signatures |

## Decision
**A.** `ide_git::commit::commit(cli, &CommitRequest { message, amend, timeout }, cancel)`
returns `Committed { id, summary, skipped_hooks, output }`. In an untrusted folder
`skipped_hooks` lists the executable hooks in the repository's hooks folder, and the
outcome says they did not run. A timeout's message adds the pinentry hint.

## Consequences
- `tests/writes.rs::signing_failures_and_hangs_are_reported`: a `gpg.program` that fails
  gives `ErrorKind::Signing` and no commit; one that sleeps is stopped by a short timeout
  and by Cancel, and the repository is unchanged.
- `amend_replaces_the_last_commit` checks the new message and tree and the parent.
- The UI's amend checkbox fills the box with `HEAD`'s message (read in-process).

## How to overrule
`CommitRequest::timeout` sets the limit; the SIGNING phrase list is in `commit.rs`.
