# 0134 — Re-probe triggers and a 250 ms debouncer

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-01/C-02, under spec §13.0 (lead agent reviews) · **Tickets:** C-02 (consumed by B-06 watchers and C-03)

## Context
MX-01, §8.4: changes to `mix.exs`, `mix.lock` or config trigger a re-probe. Watchers
(B-06, `ide-fs`) report bursts: editors write via temp file and rename (2–3 events in a
few ms), `mix deps.get` rewrites `mix.lock` once at the end, a branch switch touches
many files at once. A probe costs ≈ 0.3 s of one CPU core.

## Research
- Paths Mix reads to evaluate a project: the root `mix.exs`, each child `mix.exs`, the
  lock file (`lockfile:`, default `mix.lock`), config (`config_path:`; children point at
  the root's). The probe reports the lock and config paths, so a probed model knows
  non-default locations; a provisional model assumes defaults.
- Toolchain declaration changes (`.tool-versions`, `mise.toml`, `.mise.toml`) change which
  `elixir` runs the probe: re-resolve first, then probe.
- Editor-save bursts settle within tens of milliseconds; 250 ms is below the threshold a
  user notices for a background refresh and above typical burst spread.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **Pure `trigger(model, path) -> Option<Trigger>` plus a clock-injected `Debouncer` (quiet 250 ms, one run at a time, a change during a run schedules one more)** | No I/O to classify; one probe per burst | Deterministic tests, no thread or timer owned by ide-mix | Fresh model ≈ 0.55 s after a save | — |
| Probe on every event | Several probes per save | Simple | Flicker | Wasted CPU during branch switches |
| Fixed-interval polling | Wakes up constantly | — | Up to an interval stale | — |
| Debouncer with its own thread | Same | Hides timing from the caller's event loop; harder to test | Same | — |

## Decision
`ide_mix::project::reprobe`:

- `trigger` fires for: root `mix.exs` (`MixExs`), the lock file (`MixLock`; the probed
  path or `mix.lock`), anything under the config directory (`Config`; probed
  `config_path`'s directory or `config/`), each app's `mix.exs` and a new
  `<apps_path>/<child>/mix.exs` (`MixExs`), an app directory itself (`AppDir`, removed
  or renamed), and root `.tool-versions`/`mise.toml`/`.mise.toml` (`Toolchain`: resolve
  again, then probe). Never for `_build/**` or `deps/**`.
- `Debouncer::new(DEFAULT_QUIET = 250 ms)`: `note(now)`, `deadline()`, `poll(now)`,
  `finished()`, `is_running()`.

## Reasoning
Performance: classification is path arithmetic, and the debouncer guarantees one probe
per burst and never two concurrently. Developer experience: both pieces are pure and the
caller (the GUI's watcher loop) keeps control of threads and timers. UI polish: the view
updates about half a second after the last relevant save, without flicker.

## Consequences
The GUI (or a future `ide-mix` project service) feeds watcher events to `trigger`, keeps
one `Debouncer` per project, and runs `probe::run` on a background thread when `poll`
says so (crates/ide-mix/README.md). Untrusted projects use `trigger` to refresh the
provisional model (`files::detect`, ≈ 0.3 ms) instead.

## How to overrule
Change `DEFAULT_QUIET` or the trigger list in `crates/ide-mix/src/project/reprobe.rs`
and its tests.
