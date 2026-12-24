#!/bin/sh
# Removes what install.sh wrote (ADR 1212): ~/.local/opt/iridis, the ~/.local/bin/iridis
# link, the launcher entry, and the folders install.sh made if they are empty now.
# Iridis's settings, logs and recovery data are kept; the end says where they are.
set -eu

say() { printf '%s\n' "$*"; }
fail() { printf 'uninstall.sh: %s\n' "$*" >&2; exit 1; }

case ${HOME:-} in
  /?*) ;;
  *) fail "HOME is not set to a folder" ;;
esac

OPT=$HOME/.local/opt/iridis
RECORD=$OPT/.install-record
TARGET=$OPT/current/bin/iridis
MARK='X-Iridis-Installed-By=install.sh'
APP_ID=dev.iridis.Iridis

main() {
  if [ ! -d "$OPT" ]; then
    say "Iridis is not installed for this user (there is no $OPT)."
    exit 0
  fi
  # Read the record before the folder holding it goes. Without one (it was deleted), the
  # places install.sh uses by default.
  if [ -f "$RECORD" ]; then
    record=$(cat "$RECORD")
  else
    record="link $HOME/.local/bin/iridis
desktop ${XDG_DATA_HOME:-$HOME/.local/share}/applications/$APP_ID.desktop"
  fi

  removed=
  while read -r kind path; do
    case $kind in
      link)
        if [ -L "$path" ] && [ "$(readlink "$path")" = "$TARGET" ]; then
          rm -f -- "$path"
          removed="$removed
  $path"
        fi
        ;;
      desktop)
        if [ -f "$path" ] && grep -qx "$MARK" "$path"; then
          rm -f -- "$path"
          removed="$removed
  $path"
        fi
        ;;
    esac
  done <<EOF
$record
EOF

  rm -rf -- "${OPT:?}"
  removed="$removed
  $OPT"

  # The desktop database install.sh created, if no other launcher entry is left beside it;
  # otherwise it is brought up to date.
  while read -r kind path; do
    [ "$kind" = cache ] || continue
    dir=$(dirname -- "$path")
    others=
    for f in "$dir"/*.desktop; do
      if [ -e "$f" ]; then
        others=yes
        break
      fi
    done
    if [ -z "$others" ]; then
      rm -f -- "$path"
    elif command -v update-desktop-database >/dev/null 2>&1; then
      update-desktop-database -q "$dir" >/dev/null 2>&1 || true
    fi
  done <<EOF
$record
EOF

  # Folders install.sh made, deepest first, if nothing else is in them now.
  printf '%s\n' "$record" | sed -n 's/^dir //p' | sort -r | while IFS= read -r d; do
    rmdir -- "$d" 2>/dev/null || true
  done

  say "Iridis is uninstalled. Removed:$removed"
  say ""
  say "Kept: your settings, logs and unsaved-text recovery in"
  say "  ${XDG_STATE_HOME:-$HOME/.local/state}/iridis"
  say "and caches (including a downloaded Expert) in"
  say "  ${XDG_CACHE_HOME:-$HOME/.cache}/iridis"
  say "Delete those two folders too to remove every trace of Iridis. An Elixir that Iridis"
  say "installed for you is in ~/.elixir-install and is used by other tools too."
}

main "$@"
