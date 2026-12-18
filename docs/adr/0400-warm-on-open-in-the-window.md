# 0400 — Warm on open in the window: setting, start point, ownership

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for the C-08 GUI, under spec §13.0 · **Tickets:** C-08 (checklist items 1–3 in `crates/ide-mix/README.md`)

## Context
C-08's core (`ide_mix::warm`, ADRs 0310/0311) runs `mix deps.get` (only when dependencies
are missing) and `mix compile` as low-priority jobs. The GUI decides whether it runs, when it
starts, who owns the `WarmRun`, and where the per-project override lives. Constraints: off by
default, trusted folders only (G9), nothing heavy on the UI thread, a user build always first.

## Decision
1. **Setting in `settings.txt`.** `warm.on_open on|off` (default off), `warm.test_env`
   (default off; `envs = ["dev","test"]`), `warm.fetch_deps` (default **on**, as
   `WarmSettings::default()`), and per-folder overrides `warm.folder on|off <path>`. The
   effective setting for a folder is the override if there is one, else `warm.on_open`.
   The palette's **Warm-Up on Open…** dialog edits all of it: the three checkboxes (with the
   README's tooltip text) and three buttons for this folder ("Use the setting above",
   "Always warm up", "Never warm up"). The file is read and written on a worker.
2. **Start point.** Once per folder open, after the services report a usable toolchain
   (`mix_context()` is `Ok`, which only exists in the trusted flow) and the probe has
   answered (or given up within its own timeout; the services then emit the file-mode
   model). `ide_mix::warm::start` runs on a background thread, guarded by
   `<root>/mix.exs` existing. Trusting the folder later runs the trusted flow, which starts
   it then. Turning the setting on in the dialog starts it at once; turning it off cancels a
   running one.
3. **Ownership.** The `WarmRun` lives in `WarmUi` on the `Workspace`. Opening another
   folder, revoking trust (after `ProjectServices::revoke` has called `queue.revoke`), and
   quitting (`on_app_quit`) drop or cancel it. Dropping cancels (core behaviour).
4. **What is read, and how often.** A 250 ms ticker runs only while a warm-up does; each
   tick locks the report and clones it (a handful of steps) and lists new job handles
   (`WarmRun::jobs()`, added to the core for this). Job events (`Yielded`) arrive through
   one forwarding thread per window (`iridis-ui-jobs`) that the fetch flow (ADR 0402)
   shares.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| **A. Start after toolchain + probe, owned by the Workspace (chosen)** | One start per open; compile env/build path from the probe, so the user's first run reuses `_build/dev` | Same build root the run dock uses | Status visible from the first second |
| B. Start right after trust, without waiting for the probe | Saves ≤ the probe time (~1.2 s on phoenix) | Build path may differ from the probe's (`MIX_BUILD_PATH`), compiling into the wrong root | — |
| C. Per-project override in the trust store | — | Trust store is a security record; mixing preferences into it complicates revoke | — |
| D. On by default | Surprise CPU at open; competes with Expert's first build | Violates the ticket (opt-in) | — |
| E. Poll `queue.jobs()` instead of `WarmRun::jobs()` | O(all jobs) per tick | Has to guess which rows are warm | — |

## Consequences
- The per-folder override is keyed by the folder path (like trust); moving a project loses
  it, as it loses trust.
- `ide_mix::warm::WarmRun::jobs()` is new public API (a clone of the submitted handles).

## How to overrule
Change `warm_maybe_start` / `warm_settings` in `crates/ide-ui/src/workspace_warm.rs`, or the
keys in `crates/ide-ui/src/settings.rs` (`Warm`).
