#!/bin/sh
# O-02 actionable-errors corpus: captures what Elixir really prints for each case under
# cases/, on one toolchain.
#
# Usage:
#   crates/ide-suspect/tests/corpus/capture.sh <1.19.7|1.20.5> [case ...]
#
#   The label picks the toolchain under ~/.local/iridis-toolchains:
#     1.19.7 -> elixir-1.19.7-otp-28 + otp-28.5.0.10
#     1.20.5 -> elixir-1.20.5-otp-29 + otp-29.2
#   Override with ELIXIR_BIN=... OTP_BIN=... (any other label then works too).
#
# Each case is cases/<id>/case.txt (what to run and what the analysis must find) and
# cases/<id>/files/ (whole files added to the base project). Cases with `base: library`
# run in a scratch copy of fixtures/library (SampleBank; offline, no deps needed in the
# test env): the files are copied in, `run:` runs in the project with stdout and stderr
# through one pipe (2>&1 | cat, not a TTY), and the bytes are saved, redacted, as
# cases/<id>/elixir-<label>.log. The files are removed again before the next case.
#
# Cases with `base: phoenix` reuse O-01's recordings of fixtures/phoenix
# (crates/ide-output/tests/corpus/elixir-<label>/*.log, `log:` names which); they are not
# captured here.
#
# It never contacts hex.pm (HEX_OFFLINE=1). Work happens in $O02_SCRATCH (default
# $TMPDIR or /tmp)/o02-corpus-<label>, deleted at the end unless O02_KEEP=1.
#
# Redaction (sed, on the saved files only): the scratch dir -> /w, $HOME -> ~, the host
# name -> host, the user name -> user.

set -eu

LABEL=${1:?usage: capture.sh <1.19.7|1.20.5> [case ...]}
shift
TC=$HOME/.local/iridis-toolchains
case $LABEL in
1.19.7)
  : "${ELIXIR_BIN:=$TC/elixir-1.19.7-otp-28/bin}" "${OTP_BIN:=$TC/otp-28.5.0.10/bin}" ;;
1.20.5)
  : "${ELIXIR_BIN:=$TC/elixir-1.20.5-otp-29/bin}" "${OTP_BIN:=$TC/otp-29.2/bin}" ;;
*)
  : "${ELIXIR_BIN:?set ELIXIR_BIN for label $LABEL}" "${OTP_BIN:?set OTP_BIN for label $LABEL}" ;;
esac

HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/../../../.." && pwd)
SCRATCH=${O02_SCRATCH:-${TMPDIR:-/tmp}}
WORK=$SCRATCH/o02-corpus-$LABEL
PROJ=$WORK/bank

export PATH="$ELIXIR_BIN:$OTP_BIN:$PATH" HEX_OFFLINE=1

say() { printf '>> %s\n' "$*" >&2; }

cleanup() {
  [ "${O02_KEEP:-0}" = 1 ] || rm -rf "$WORK"
}
trap cleanup EXIT INT TERM

esc() { printf '%s' "$1" | sed 's/[][\.*^$|/]/\\&/g'; }

redact() {
  sed -e "s|$(esc "$WORK")|/w|g" \
    -e "s|$(esc "$HOME")|~|g" \
    -e "s|$(esc "$(hostname)")|host|g" \
    -e "s|$(esc "$(id -un)")|user|g" "$1" >"$2"
  rm -f "$1"
}

field() { sed -n "s/^$1: //p" "$2" | head -1; }

prepare() {
  say "preparing $PROJ with $(elixir --short-version 2>/dev/null || elixir --version | tail -1)"
  rm -rf "$WORK"
  mkdir -p "$PROJ"
  (cd "$REPO/fixtures/library" && tar cf - --exclude=./_build --exclude=./deps .) |
    (cd "$PROJ" && tar xf -)
  (cd "$PROJ" && MIX_ENV=test mix compile) >"$WORK/prepare.log" 2>&1 ||
    { cat "$WORK/prepare.log" >&2; exit 1; }
}

run_case() {
  dir=$HERE/cases/$1
  spec=$dir/case.txt
  [ "$(field base "$spec")" = library ] || { say "$1: not a library case (skipped)"; return 0; }
  cmd=$(field run "$spec")
  [ -n "$cmd" ] || return 0
  (cd "$dir/files" && find . -type f) >"$WORK/files.list"
  cp -R "$dir/files/." "$PROJ/"
  (cd "$PROJ" && sh -c "$cmd" </dev/null 2>&1 | cat >"$WORK/$1.raw") || true
  redact "$WORK/$1.raw" "$dir/elixir-$LABEL.log"
  say "$1: $(wc -l <"$dir/elixir-$LABEL.log") lines"
  while read -r f; do rm -f "$PROJ/$f"; done <"$WORK/files.list"
  (cd "$PROJ" && MIX_ENV=test mix compile >/dev/null 2>&1) || true
}

prepare
if [ $# -eq 0 ]; then
  set -- $(ls "$HERE/cases")
fi
for c in "$@"; do run_case "$c"; done
