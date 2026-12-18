# 0130 — Trust store: one JSON file in the app-data dir, canonical roots, downward inheritance

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-01/C-02, under spec §13.0 (lead agent reviews) · **Tickets:** C-01

## Context
Spec §9.2: trust is per canonical project root; §1.3 defines a trusted project as "a
canonical project root the user has explicitly trusted"; §8.6: alpha persistence is plain
files in the OS app-data directory, trusted roots among them. Questions to settle: file
format and location, how concurrent IDE processes share it, what "canonical" means with
symlinks, Windows verbatim/UNC paths and case-insensitive file systems, and whether a
trusted root covers projects nested inside it.

## Research
- `std::fs::canonicalize`: `realpath(3)` on Linux/macOS, `GetFinalPathNameByHandleW` on
  Windows. Both resolve symlinks and `..`. On Windows the result has a `\\?\` (or
  `\\?\UNC\`) prefix and the on-disk case of every component; mapped drives resolve to
  their UNC target. Darwin's `realpath` asks the volume for each component's stored name
  on case-insensitive volumes (Apple libc `realpath.c`, `getattrlist(ATTR_CMN_NAME)`), so
  differently cased spellings of one folder canonicalize identically. The Windows behavior
  is covered by a Windows-only test (`trust::tests::windows_roots_are_plain_and_case_stable`).
- Stripping `\\?\` is lossless only if the plain path means the same thing: no component
  ending in `.` or space, no reserved device name (`CON`, `NUL`, `COM1`, ...), under 260
  characters (the rules `dunce` uses; reimplemented in 40 lines and tested on every OS as
  text, no new dependency). `ide-ui`'s folder canonicalization already strips the prefix.
- Typical store: tens of roots, a few KiB. Open = one read + `serde_json` parse, far below
  a millisecond. `get` canonicalizes the queried path (a few syscalls) and scans linearly.
- VS Code workspace trust: trusting a folder trusts its subfolders; parent folders are not
  trusted. Its storage is per-user, keyed by URI.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **JSON file `trust.json` (schema 1) in the app-data dir, serde, atomic temp+fsync+rename; every mutation re-reads the file first** | < 1 ms open; one write per trust/revoke | Human-readable, diffable, `serde_json` already a dependency, no new crate | Survives crashes; second window sees changes on reload | Last writer wins if two processes write in the same millisecond (one grant could be lost; the user re-trusts) |
| TOML file | Same | Nicer to hand-edit | Same | Needs toml's serializer features (more code compiled); hand-editing trust is not a goal |
| SQLite | Overkill | New native dependency; spec §8.6 says no SQLite in alpha | — | — |
| Lock file around writes | Same | More code, stale-lock handling on crash | — | Stale locks block trusting |

| Canonicalization | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **`canonicalize`, then strip a lossless verbatim prefix and upper-case the drive letter; compare exactly (component-wise)** | A few syscalls per lookup | One rule on all OSes | Symlinked spellings and differently cased spellings match (OS returns on-disk case) | An SMB server that reports a different case makes the user re-trust (false negative, harmless) |
| Case-fold on Windows/macOS | Same | — | Same | Wrong on case-sensitive volumes and per-directory case sensitivity (Windows): trusting `Foo` would trust a distinct `foo` (false positive, a security bug) |
| Trust the path as opened (no symlink resolution) | Cheapest | — | — | Re-pointing a trusted symlink at another folder would carry trust to it |

| Nested roots | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A trusted root covers its descendants; never its ancestors; innermost record wins; revoking from a path removes the record that grants it** | Linear scan | Opening an umbrella child (or `deps/x`) of a trusted project needs no second prompt | One prompt per project | Trusting `~` trusts everything below it; the prompt says so |
| Exact roots only | Same | Opening `apps/ledger` alone re-prompts although the umbrella's `mix.exs` already ran | Extra prompts | — |

## Decision
- **File:** `trust.json` in the app-data directory (`%LOCALAPPDATA%\Iridis`,
  `~/Library/Application Support/Iridis`, `$XDG_STATE_HOME/iridis` or
  `~/.local/state/iridis`, the same directory `ide-ui` uses):
  `{"schema": 1, "roots": [{"root": "...", "trusted_at": <unix s>, "toolchain": {"method":
  "auto"|"inherited"|"mise"|"asdf"|"explicit", "elixir"?, "erl"?, "mix"?}?}]}`.
  Written atomically (temp file in the same directory, `fsync`, rename, directory `fsync`
  on Unix). Every mutation re-reads the file and merges (roots gone from disk are revoked
  here; `reload()` reports them so the caller stops their processes).
- **Damage:** an unreadable file is never overwritten: `open` fails with `Corrupt`, and
  `TrustStore::recover` moves it to `trust.json.corrupt` and starts empty (everything
  untrusted). A file with a higher schema fails with `NewerSchema` and is left alone.
  Roots that are not valid Unicode cannot be trusted (JSON strings), with a clear error.
- **Canonical root:** as in the bold row; the root must be an existing directory.
- **Inheritance:** as in the bold row.

## Reasoning
Performance: the store is read once at startup and on focus; lookups are a canonicalize
plus a scan of tens of entries. Developer experience: plain JSON with an explicit schema,
existing dependencies, a pure-text Windows path function testable on Linux. UI polish: one
prompt per project, symlinked and differently cased spellings recognized, crash-safe
writes. The one accepted weakness (concurrent writers within the same instant) costs at
worst a repeated prompt, never a false grant.

## Consequences
`ide_mix::trust` implements it; the GUI uses `TrustStore::open_default` (or `recover` on
`Corrupt`), `get`, `trust`, `revoke`, `reload` (crates/ide-mix/README.md). When settings
storage arrives (B-07), it may share the app-data directory helper.

## How to overrule
Format: change `FileV1` and bump `SCHEMA` (old files read by a migration). Exact-root
trust: make `get` compare equality instead of `starts_with`; tests in
`trust::tests::nested_roots_inherit_downward_only` change accordingly.
