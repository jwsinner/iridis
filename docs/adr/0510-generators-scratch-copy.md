# 0510 — Generators: a persistent scratch mirror of the project, dependencies linked

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for C-17, under spec §13.0 · **Tickets:** C-17

## Context
C-17 previews `mix phx.gen.*`, `mix ecto.gen.migration` and Igniter tasks before they
write. The generator must run somewhere that is not the project, see the project exactly
as it is on disk, and be fast enough to run on every Preview click. A generator compiles
the project first (Mix tasks that need the app), so the copy must also not force the
dependencies to compile again, and nothing it does may touch the project's `deps/` or
`_build/`.

Facts that shaped the choice (Elixir 1.19, Mix sources):
- Mix's compile manifest records the project's absolute path; a moved project recompiles
  its own app. `--no-check-cwd` exists only from Elixir 1.19.2 and generators do not pass
  it. Dependencies are compiled per dependency in `_build/<env>/lib/<dep>` and are not
  rechecked against the parent's path.
- Mix decides a source is stale by size, then by mtime *and* digest, so a fresh copy with
  new mtimes but the same bytes does not recompile.
- Generators write in place (`File.write!`), so any file shared with the project by a hard
  link would be changed in the project too.

## Alternatives
| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| A. Run in the project, revert with git | No copy | Writes the project; needs git and a clean tree; untracked files are lost on revert | — |
| B. Fresh full copy, `deps/` included | phoenix-with-deps `deps/` alone: 3,821 files, 75 MB, 95.7 ms; deps then recompile (seconds) | Simple | — |
| C. Copy sources, hard-link `deps/` | 33.4 ms | **Unsafe**: an installer that edits a dependency's file edits the project's | — |
| D. Overlay/union mount | ~0 ms | Linux only, needs privileges | — |
| **E. Persistent mirror: copy sources once, update by stat; symlink each `deps/<dep>` and `_build/<env>/lib/<dep>`** | phoenix 0.89 ms fresh, 0.46 ms up to date; phoenix-with-deps 37.6 ms fresh, 12.1 ms up to date, 10.7 ms after one edit | Same project, no git needed, project untouched | — |

## Decision
Option E (`ide_mix::generators::scratch`):
- Layout `<cache>/generators/<folder>-<hash of the path>/{lock, mirror, w/<folder>}`; the
  folder keeps the project's name (Phoenix derives names from it). The cache is
  `paths::cache_dir()`.
- `File::try_lock` on `lock`: a second preview of the same project gets `Busy`, not a race.
  `prepare` retries for up to 250 ms first: `flock` is shared with a child between `fork`
  and `exec`, so another thread spawning a process can make a just-released lock look held
  (seen as a flaky unit test under load).
- A mirror manifest records, per copied file, the project's size and mtime and the
  scratch's; the next preview copies only files whose project stat changed or whose
  scratch copy the last run changed, deletes files the last run created, and never follows
  links when removing.
- Copies use `std::fs::copy` (clonefile on APFS, `copy_file_range`/reflink on btrfs/XFS).
- Linked, not copied: every `deps/<dep>` and every `_build/<env>/lib/<dep>` except the
  project's own apps (Windows: `symlink_dir`, falling back to a copy when symlinks are not
  allowed). The project's own app compiles in the scratch build (phx.gen.live 0.41 s,
  phx.gen.auth 0.78 s including a 14-file compile, on a loaded machine).
- Not copied: `.git` and `node_modules` anywhere; `_build`, `deps`, `doc`, `cover`,
  `.elixir_ls`, `.expert`, `.lexical` at Mix roots.
- Entries unused for 14 days are swept when a preview starts.

## Consequences
- The gated tests assert the project's `deps/` and `_build/` stamps are unchanged after
  preview, apply and undo.
- A generator that writes into a dependency (none of the built-in ones do) would write
  through the symlink. Igniter installers edit the project, not `deps/`; if one is found
  writing `deps/`, link only `_build` and copy `deps/` (option B's cost) for that task.
