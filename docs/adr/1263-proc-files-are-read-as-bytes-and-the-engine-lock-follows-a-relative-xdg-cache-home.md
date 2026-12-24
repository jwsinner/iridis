# 1263 — `/proc` files are read as bytes; the engine lock follows a relative `XDG_CACHE_HOME` as Erlang does

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch Y, under spec §13.0 · **Tickets:** hardening Y (finding 5; review of batches W and V) · **Amends:** ADRs 1243, 1232

## Context
1. **`hidepid`** (ADR 1243) is read from `/proc/mounts` by `Host::text`, which used
   `read_to_string` on the first 64 KiB. `/proc/mounts` escapes only space, tab, newline
   and backslash in mount paths; any other byte is passed as it is, so a mount path that is
   not UTF-8 (a USB stick's Latin-1 label), or the 64 KiB cut landing inside a multi-byte
   character, made the read fail. `None` then meant "nothing hidden".
2. **The engine lock's folder** (ADR 1232) ignored a relative `XDG_CACHE_HOME`, following
   the XDG spec. Erlang's `filename:basedir(user_cache, "expert")`, which Expert uses
   (`XPForge.Path.expert_cache_dir/0`, read from its release), takes the variable as it is
   (OTP 27's `filename.erl`, `getenv/3`; checked: `XDG_CACHE_HOME=rel erl … basedir` gives
   `rel/expert`), and Expert and its engine builder (`cd:` the project root) both run in
   the project root. Iridis locked `~/.cache/expert`, a folder that Expert never used, so
   its starts did not take turns. On Windows Erlang falls back to `%APPDATA%`, then
   `%HOME%\Local`, when `%LOCALAPPDATA%` is not set.

## Decision
1. `Probe::bytes` reads at most 64 KiB; `text()` cuts a full read at its last newline and
   converts with `String::from_utf8_lossy`. The `/proc/self/status` read goes the same way.
2. `engine::cache_dir(lookup, cwd)` follows `basedir`: an empty variable is unset, a
   relative one is joined to Expert's working folder (the project root); Windows falls
   back as Erlang does.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Bytes, lossy, whole lines; `basedir`'s own rules (chosen)** | Same reads | `hidepid` seen with any mount table; the lock is where Expert's cache is | — | — |
| B. Read the whole of `/proc/mounts` | A larger read for a rare check | Also sees a `/proc` remount past 64 KiB | — | Unbounded |
| C. Keep ignoring a relative `XDG_CACHE_HOME` | — | Two Experts with it set race unguarded | — | — |

The 64 KiB bound was kept (B not taken): the `/proc` mount comes first in every mount
table seen, and the check is a hint for a rare action.

## Tests
- `crates/ide-fs/src/unseen.rs`: `mounts_that_are_not_utf8_are_still_read` and
  `a_read_cut_inside_a_character_keeps_the_lines_before` (a real file read by `Host`, and
  the same bytes through the `Probe` inputs). **Main:** both failed (`Host.text` returned
  `None`: "read" / "read a long file").
- `crates/ide-lsp/src/engine.rs::the_cache_folder_is_erlangs_user_cache`: a relative
  `XDG_CACHE_HOME` is now `<project>/rel/expert` (main asserted `~/.cache/expert`); an empty
  one is unset; Windows's `APPDATA` and `HOME` fallbacks.
