# 1187 — A reload never replaces text typed while it reads: the banner asks again

**Status:** accepted; amended by ADR 1204 (a read older than the user's save is read again)
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch Q, under spec §13.0 · **Tickets:** hardening Q (finding 8) · **Related:** ADRs 0124, 1110, 1115

## Context
A reload reads the file off the UI thread and plans one edit against the buffer as it was
when the read started (ADR 1110). When the plan lands, `apply_reload` applies the edit if
the buffer is still at that version. Otherwise it replaced the whole text with the file's
(`set_value`), on the assumption that whatever changed was not worth keeping. Keys typed
while the file was read (a slow disk, a network drive, a large file) were thrown away
without asking. Two paths lead there:

- the changed-on-disk banner's **Reload** (and Vim's `:e!`), after which the user goes on
  typing;
- the disk check that found the tab dirty, then saw it clean (undone) when it landed, and
  re-read the file itself (`None => self.reload(ix)`).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. If the buffer moved on and is dirty (content compared to its saved text), apply nothing: the tab gets the changed-on-disk banner with the file's stamp** | One content check, only when the version moved | Reuses the banner (Reload, Keep mine, Compare) | The user sees the question again, with their text intact | None found |
| B. Re-plan against the new buffer and apply | Another diff | The reload would still remove what was typed | — | The keystrokes go, as before |
| C. Re-read until the buffer is still | A loop | — | — | Never finishes while the user types |

## Decision
**A.** In `apply_reload`, when the document's version is not the one the read was planned
for and `refresh_dirty()` says it differs from its saved text, nothing is applied. The tab
keeps its text, is marked dirty, and gets `conflict` set to the stamp of the bytes just read,
so the banner offers Reload, Keep mine and Compare. A buffer that moved on but is back to its
saved text (typed, then undone) is replaced whole as before: nothing typed is lost.

## Tests
The GUI journey `reload-keeps-undo` gains step 7: unsaved text, another program changes the
file, **Reload** on the banner, then typing while the read is held (a driver-build-only gate,
`IRIDIS_JOURNEY_RELOAD_GATE`: a reread waits while that file exists). The typed text and the
unsaved text stay, the banner asks again, and a second Reload with nothing typed gives the
disk's text, clean. It failed on main: "the reload threw away text typed while it read: dirty
false notice Null".
