# 0274 — A settings file for "stale tests on save"; the few extra Lucide icons the tests views use

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for the Phase D GUI, under spec §13.0 · **Tickets:** D-04 GUI ("setting (off by default)", "enabled setting survives restart"); D-01/D-02 GUI (icons)

## Context
D-04's stale runs are opt-in (T6, ADR 0004/0255) and the setting must survive a restart. The
app has no settings store yet: the session file (`session.txt`) holds per-project state, not
preferences. Separately, the tests views need status icons (circle, dashed circle, play,
stop, hourglass, flask, …) that gpui-kit's default component set (101 icons) lacks.

## Research
- The session file is a small line-based text file written atomically (temp + rename) in the
  app-data directory; the same style needs no new dependency and reads in microseconds.
- A full settings system (JSON/TOML schema, UI, per-project overrides) is P1 scope; this
  needs one boolean.
- gpui-kit-assets 1.0.0 (Apache-2.0) ships the complete Lucide 1.43.0 catalog (ISC licence,
  `LICENSE-LUCIDE` in the crate) and an `icon_assets!` macro that embeds only the named
  extras; its README measures ~19 KiB for 10 extras vs ~1 MiB for `AllAssets`. Lucide's ISC
  licence permits use with the copyright and permission notice. The default icons already
  come from the same catalog, so no new licence enters the build; `cargo xtask notices`
  (ADR 0281) already ships the crate's `LICENSE-LUCIDE` (checked on this branch after merging
  main: "gpui-kit-assets 1.0.0 (LICENSE-LUCIDE)" with the Lucide and Feather notices).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `settings.txt` in the app-data dir: header `iridis-settings 1`, `key value` lines (`tests.stale_on_save on`), unknown lines kept, atomic writes off the UI thread; extras via `icon_assets!` (9 icons) behind an app `AssetSource` that tries them first** | Read once at start (µs); write on toggle only, off-thread; +a few KiB of SVG | One file a user can read; newer keys survive older builds | Proper icons for every state | A second file next to the session |
| B. Store it in the session file | No new file | Mixes app preferences with per-project state | — | Session resets would drop a preference |
| C. TOML settings with serde now | +parse cost and schema work | Premature before the settings UI exists | — | Migration when P1's design lands |
| D. `AllAssets` for icons | — | — | — | +~1 MiB binary for 9 icons |

## Decision
Option A: `crate::settings` (`Settings { stale_on_save, other }`, `load`/`save`), read at start
by `TestsService`; toggling (TESTS header checkbox or "Toggle Stale Tests on Save") persists
off-thread. Missing or unreadable file, or a wrong header → defaults (off). `crate::assets`:
`icon_assets!(ExtraIcons, [Circle, CircleDashed, CircleMinus, CirclePlay, CircleStop,
FlaskConical, Hourglass, RotateCcw, SquareCheck])` and `AppAssets`, which loads an extra first
and falls back to gpui-kit's `Assets` (whose `load` errors on unknown paths), and merges both
lists.

## Reasoning
1. **Performance.** Nothing on the startup path beyond one small file read; no new
   dependency; the extra icons add a few KiB, not the 1 MiB catalog.
2. **Developer experience.** The setting is visible in the file and in the TESTS header;
   off by default as T6 requires; survives restart (checked: toggled on, restarted, still on).
3. **UI polish.** Each test state has its own icon in the tree, gutter and dock.

## Consequences
- P1's settings system should read `settings.txt` (or migrate it) and keep the key name.
- New icons must be added to the `icon_assets!` list (a unit test loads one extra and one
  default icon through `AppAssets`).

## How to overrule
Move the key into the session file (B) or a TOML store (C); switch `main.rs`'s
`.with_assets(..)` to `AllAssets` (D).
