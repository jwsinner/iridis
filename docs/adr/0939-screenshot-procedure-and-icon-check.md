# 0939 — One screenshot procedure, the registry mount, and a start-up icon check

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch A, under spec §13.0 · **Tickets:** hardening A item 3, C-22, O-02 · **Related:** ADRs 0841, 0866, 0908

## Context
ADR 0908 found why C-22's screenshots lacked gpui-kit's default icons (Search, Folder,
PanelLeft, chevrons, file icons). `gpui-kit-assets` uses `rust-embed` without
`debug-embed`, so a **debug** build reads those icons at run time from the absolute path
of the cargo registry at compile time. In the build container that path is
`/cargo/registry/src/…`. The run container had no `/cargo`, so every default icon was
blank, while the app's own `include_bytes!` icons showed. O-02's 14 screenshots were taken
the same way and have the same gap. The fix was known but written down nowhere a shooter
would look, and nothing warned when it happened.

## Decision
- **One documented procedure:** `docs/testing/screenshots.md`, and a script,
  `docs/testing/shot.sh`, that runs the app in `iridis-linux-run:spike` under Xvfb. The
  script:
  - mounts `$HOME/.cargo` at `/cargo` read-only, so debug builds find their icons;
  - drives the app with gpui-kit's stdin driver (`GPUI_KIT_DRIVER=stdin`, debug build with
    `--features driver`) or an in-app perf driver;
  - captures with ImageMagick (`import -window root`). The driver's own `screenshot`
    command is not implemented on Linux.

  The doc also covers the theme setting (the settings file needs its `iridis-settings 1`
  header), projects copied into the container's `/tmp` with `PRE` (no host path in the
  title bar or a TERMINAL prompt), the container hostname `demo`, trust for perf and
  screenshot runs, and `HEX_OFFLINE=1`.
- **A start-up check in debug builds** (`assets::check_default_icons`, called from `main`).
  If `icons/search.svg` does not load, it logs an error and prints to stderr: the icons
  are missing, why, and the fix. `shot.sh` fails when the app's log has that line.
  Release builds embed the icons, and the check compiles to nothing there.
- **Re-shot**, both themes, every image reviewed:
  - C-22: `c22-{problems,filter,dialyzer,squiggle,plt-progress}-{dark,light}.png`;
  - O-02: `o02-{ctrl-dot,function-clause,missing-end-card,fix-preview,fix-undone,recompile-failed,recompile-suspect}-{dark,light}.png`.

  The old O-02 TERMINAL shots showed a scratch-folder host path and a container id in the
  prompt. The new ones show `ubuntu@demo:/tmp/proj`.
- While re-shooting O-02, opening TESTS froze the app (ADR 0940). That is fixed in this
  batch, and the FunctionClauseError shots were taken with the fix.

## Alternatives considered
| Option | Performance | Developer experience | UI polish |
|---|---|---|---|
| **Mount the registry + document + warn at start (chosen)** | one small file read at start in debug builds, none in release | the cause is named the moment it happens; one script for everyone | screenshots match what users see |
| Screenshots from release builds only | none | the stdin driver needs a debug build with `driver`; release-only shooting loses the driver | same |
| Turn on rust-embed's `debug-embed` for gpui-kit-assets | larger debug binaries, slower debug links | a feature on a dependency we don't own; patching it | same |
| Copy the icons into the app (`include_bytes!` for the defaults too) | none | duplicates gpui-kit's set, which drifts on upgrade | same |

## Consequences
- Anyone shooting from a debug build in another container layout gets the warning on
  stderr at once instead of finding blank icons in review.
- `shot.sh` is for one-shot runs from a steps file. Interactive sessions use the same
  mounts and the same image, as described in the doc.
