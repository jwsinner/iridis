#!/bin/sh
# Screenshots of Iridis on Linux, in the run image under Xvfb (docs/testing/screenshots.md;
# ADR 0939). Usage:
#
#   docs/testing/shot.sh <steps.sh> [app args...]
#
# <steps.sh> is a POSIX shell fragment run inside the container. Its standard output is
# the app's gpui-kit driver input (GPUI_KIT_DRIVER=stdin), one command per line; it can
# use:
#   cmd '<driver command>' [seconds]   send a command (`key ctrl-p`, `type x`, `click id:y`),
#                                      then wait (default 0.4 s)
#   snap <name>                        the X screen as $SHOTS/<name>.png (ImageMagick; the
#                                      driver's own screenshot is not implemented on Linux)
#   wait_log '<text>' [seconds]        wait until the app's log has a line with <text>
#
# Environment (all optional):
#   IRIDIS_EXE  the app, a debug build with `--features driver` (default:
#               $CARGO_TARGET_DIR/debug/iridis, else target/debug/iridis)
#   SHOTS       where PNGs go (default: target/shots)
#   DATA        the app's data directory (default: $SHOTS/data; settings, trust, logs)
#   APP_ENV     extra `NAME=value` words for the app (e.g. IRIDIS_PERF_PHOENIX=routes)
#   SIZE        window size (default 1440x900)
#   IMAGE       the run image (default iridis-linux-run:spike)
#   NAME        the container's name (default iridis-shot)
#   PRE         shell commands run in the container before the app starts (e.g. copy the
#               project to /tmp/<name>, so no host path shows in the window)
#   MOUNTS      more directories to mount at the same path (space-separated), e.g. the
#               project when it is outside $HOME, the repository and the target directory
#   DOCKER_ARGS more `docker run` options, e.g. `-v <toolchains>:/opt/tc:ro` so the toolchain
#               page shows a neutral path (put /opt/tc/... first on PATH in PRE)
#
# Why the cargo registry is mounted at /cargo: a debug build reads gpui-kit's default icons
# at run time from the gpui-kit-assets sources, at the absolute path fixed when it was
# compiled (rust-embed without debug-embed). The build image compiles with CARGO_HOME=/cargo,
# so the run container must have the registry there too, or every default icon is blank
# (the app then logs "gpui-kit's default icons are missing"). Release builds embed them.
set -eu
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
STEPS=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
shift
T=${CARGO_TARGET_DIR:-$ROOT/target}
EXE=${IRIDIS_EXE:-$T/debug/iridis}
SHOTS=${SHOTS:-$T/shots}
DATA=${DATA:-$SHOTS/data}
SIZE=${SIZE:-1440x900}
mkdir -p "$SHOTS" "$DATA"
INNER="$SHOTS/.inner.sh"
cat > "$INNER" <<INNER
set -u
[ -f "\$HOME/.local/iridis-toolchains/env.sh" ] && . "\$HOME/.local/iridis-toolchains/env.sh"
export LANG=C.UTF-8 IRIDIS_DATA_DIR="$DATA" GPUI_KIT_DRIVER=stdin GPUI_KIT_DRIVER_SIZE="$SIZE" DISPLAY=:77
Xvfb :77 -screen 0 ${SIZE}x24 -noreset >/dev/null 2>&1 &
sleep 0.5
LOG="$SHOTS/app.log"
${PRE:-}
cmd() { echo "\$1"; sleep "\${2:-0.4}"; }
snap() { import -display :77 -window root "$SHOTS/\$1.png"; echo "# snap \$1" >&2; }
wait_log() { i=0; while ! grep -q -- "\$1" "\$LOG" 2>/dev/null; do i=\$((i+1)); [ \$i -gt \$((\${2:-60}*10)) ] && { echo "# timed out waiting for: \$1" >&2; return 1; }; sleep 0.1; done; }
( . "$STEPS" ) | env ${APP_ENV:-} "$EXE" "\$@" 2>"\$LOG"
INNER
EXTRA=""
for d in $(dirname "$STEPS") ${MOUNTS:-}; do EXTRA="$EXTRA -v $d:$d"; done
# shellcheck disable=SC2086 # EXTRA and DOCKER_ARGS are lists of options
docker run --rm --hostname demo --name "${NAME:-iridis-shot}" -u "$(id -u):$(id -g)" \
  -e HOME="$HOME" -v "$HOME:$HOME" $EXTRA \
  -v "$HOME/.cargo:/cargo:ro" ${DOCKER_ARGS:-} \
  -v "$ROOT:$ROOT" -v "$T:$T" -v "$SHOTS:$SHOTS" -w "$ROOT" \
  "${IMAGE:-iridis-linux-run:spike}" sh "$INNER" "$@"
if grep -q "default icons are missing" "$SHOTS/app.log" 2>/dev/null; then
  echo "shot.sh: the app could not load gpui-kit's default icons (see the script's header)" >&2
  exit 1
fi
