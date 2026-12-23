# Screenshots on Linux

How the screenshots in `docs/demo/img/` are taken: the app in the Linux run image
(`iridis-linux-run:spike`) under Xvfb at 1440×900, driven through gpui-kit's in-process
driver, captured with ImageMagick. Decisions: ADRs 0908 and 0939.

## The one thing that goes wrong: blank default icons

A **debug** build reads gpui-kit's default icons (Search, Folder, Play, PanelLeft …) at run
time from the gpui-kit-assets sources in the cargo registry, at the absolute path fixed
when it was compiled (rust-embed without `debug-embed`). The build image compiles with
`CARGO_HOME=/cargo`, so that path is `/cargo/registry/src/…/gpui-kit-assets-*/assets`. A
run container without the registry at `/cargo` draws every default icon blank, while the
app's own icons (compiled in) still show. C-22's and O-02's first screenshots had exactly
that.

- Mount the registry where the build had it: `-v $HOME/.cargo:/cargo:ro`.
- Or use a release build, which embeds the icons (but the driver needs a debug build).
- Since hardening A, a debug build that cannot load them says so at start, on stderr and
  in its log: `gpui-kit's default icons are missing: …`. `docs/testing/shot.sh` fails the
  run when it sees that line.

## Build

```sh
# In the build image (see the README's Docker line), into a target directory you mount:
cargo build -p ide-ui --features driver --bin iridis
```

The driver (`GPUI_KIT_DRIVER=stdin`) needs a debug build with `--features driver`.

## Run: `docs/testing/shot.sh`

```sh
cat > /tmp/steps.sh <<'STEPS'
cmd 'frame 10' 1
cmd 'key ctrl-shift-p'
cmd 'type Toggle Blame' 1
cmd 'key enter' 2
snap blame-dark
STEPS
CARGO_TARGET_DIR=<target> SHOTS=<out> MOUNTS=<project's parent> \
  PRE='cp -r <project> /tmp/demo' APP_ENV='IRIDIS_TRUST_FOR_PERF=1' \
  docs/testing/shot.sh /tmp/steps.sh /tmp/demo /tmp/demo/lib/x.ex
```

- The steps file's standard output is the driver's input: `key`, `type`, `click id:…`,
  `click x y`, `move x y`, `scroll x y dx dy [lines]`, `find id:…|label:…|role:…`,
  `frame n`, `wait ms`. Replies (JSON) go to the script's output.
- `snap <name>` writes `<SHOTS>/<name>.png` with ImageMagick (`import -window root`): the
  driver's own `screenshot` command is not implemented on Linux.
- `wait_log '<text>'` waits for a line in the app's log, e.g. a driver's
  `perf: phoenix: shot routes`.
- **Theme:** put `iridis-settings 1` then `ui.theme light` (or `dark`, the default) in
  `<DATA>/settings.txt` before the run. Without the header line the file is ignored.
- **No host paths in the window:** copy the project into the container's `/tmp` with
  `PRE`, and open it there. The project's name is the window title. The container's
  hostname is `demo`, so a TERMINAL prompt shows `demo` rather than a container id.
  The Elixir Toolchain page shows the toolchain's paths and `$HOME`. Mount the toolchains
  at a neutral path with `DOCKER_ARGS='-v ~/.local/iridis-toolchains:/opt/tc:ro'`. Then,
  in `PRE`, put `/opt/tc/<elixir>/bin:/opt/tc/<otp>/bin` first on `PATH` and set
  `HOME=/tmp/demo`. Keep `MIX_HOME` and `HEX_HOME` on the real paths, so the
  cached archives are still found.
- **Trust:** `IRIDIS_TRUST_FOR_PERF=1` (perf and screenshot runs only) trusts the opened
  folder without the dialog.
- Elixir comes from `~/.local/iridis-toolchains/env.sh` when it exists; `HEX_OFFLINE=1`
  for anything that fetches dependencies (never hex.pm).

Review every image before committing it: icons present, no host path, no personal name,
both themes when the ticket asks for them.
