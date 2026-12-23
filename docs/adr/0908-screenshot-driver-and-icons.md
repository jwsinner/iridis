# 0908 — A Phoenix screenshot driver, and why C-22's screenshots lacked the default icons

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-23, under spec §13.0 · **Tickets:** C-23 · **Related:** ADRs 0902, 0841

## Context
The ticket asks for screenshots in both themes (routes, a HEEx jump or completion, schemas,
migrations with the confirmation), with the app's icons rendering. C-22's screenshots
were missing gpui-kit's default icons (Search, Folder, PanelLeft …) while the app's own
icons showed.

## Finding: the icon environment cause
`gpui-kit-assets` bundles its default icons with `rust-embed` without the `debug-embed`
feature. In a **debug** build, rust-embed reads the files at run time from
`$CARGO_MANIFEST_DIR/assets`, an absolute path fixed at compile time. In the Docker build
image, with `CARGO_HOME=/cargo`, that path is `/cargo/registry/src/…/gpui-kit-assets-*/assets`.
C-22 ran the binary in the run image without the cargo registry mounted at `/cargo`, so
every default icon failed to load. The app's `ExtraIcons` use `include_bytes!` and are in
the binary, which is why only those showed.

Fix for screenshot runs: mount `$HOME/.cargo:/cargo:ro` in the run container (the same
path as at build time), or use a release build, which embeds. Release builds (what users
get) are not affected. Enabling `debug-embed` would make debug builds slower to link for
everyone, so it was not turned on.

## Decision
- `IRIDIS_PERF_PHOENIX=routes|schemas|migrations|confirm|heex|jump|problems` drives the
  app after the facts land: it opens the tab or file, places the cursor, opens completion,
  the confirmation or Problems. It then logs `perf: phoenix: shot <mode>` for the capture
  script. It is gated like the other perf drivers (`perf::any_driver`).
- Screenshots are taken under Xvfb at 1440×900 in the Linux run image, with the
  registry mounted as above, in both themes (`ui.theme dark|light`).

## Consequences
- `docs/demo/img/c23-*.png`: routes, schemas, migrations and the confirmation in both
  themes, HEEx attribute completion in both, and HEEx problems in dark. The icons render.
