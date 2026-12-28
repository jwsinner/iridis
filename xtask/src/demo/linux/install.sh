#!/bin/sh
# Installs Iridis for the current user (ADR 1212). No sudo, and nothing outside $HOME:
#
#   ~/.local/opt/iridis/<version>/   the app: bin/iridis, uninstall.sh, README.md, notices
#   ~/.local/opt/iridis/current      a link to <version>
#   ~/.local/bin/iridis              a link to ~/.local/opt/iridis/current/bin/iridis
#   ~/.local/share/applications/dev.iridis.Iridis.desktop   (or under $XDG_DATA_HOME)
#
# Iridis's settings, logs and recovery data (~/.local/state/iridis, ~/.cache/iridis) are
# never touched. Running it again with a newer package upgrades in place; with the same one
# it changes nothing. Undo it with ~/.local/opt/iridis/current/uninstall.sh.
set -eu

# soname, then the package that has it on apt, dnf, pacman and zypper systems. The build
# (`cargo xtask demo linux`) fails if the binary links a library missing here.
LIBS='
libxcb.so.1 libxcb1 libxcb libxcb libxcb1
libxkbcommon.so.0 libxkbcommon0 libxkbcommon libxkbcommon libxkbcommon0
libxkbcommon-x11.so.0 libxkbcommon-x11-0 libxkbcommon-x11 libxkbcommon-x11 libxkbcommon-x11-0
libvulkan.so.1 libvulkan1 vulkan-loader vulkan-icd-loader libvulkan1
libwayland-client.so.0 libwayland-client0 libwayland-client wayland libwayland-client0
'
# The oldest glibc the binary runs on (it is built on Ubuntu 22.04).
GLIBC_MIN=2.35
APP_ID=dev.iridis.Iridis
MARK='X-Iridis-Installed-By=install.sh'

say() { printf '%s\n' "$*"; }
fail() { printf 'install.sh: %s\n' "$*" >&2; exit 1; }

HERE=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd -P)

case ${HOME:-} in
  /?*) ;;
  *) fail "HOME is not set to a folder" ;;
esac
[ -d "$HOME" ] || fail "HOME ($HOME) is not a folder"
case $HOME in
  *'
'*) fail "HOME contains a line break" ;;
esac

for f in iridis VERSION uninstall.sh README.md THIRD-PARTY-NOTICES.txt LICENSE NOTICE "share/$APP_ID.desktop"; do
  [ -f "$HERE/$f" ] || fail "$HERE/$f is missing: extract the whole package and run install.sh from it"
done
VERSION=$(cat "$HERE/VERSION")
case $VERSION in
  '' | *[!A-Za-z0-9._+-]* | .*) fail "bad VERSION file: $VERSION" ;;
esac

OPT=$HOME/.local/opt/iridis
BIN_DIR=$HOME/.local/bin
case ${XDG_DATA_HOME:-} in
  /?*) DATA_HOME=$XDG_DATA_HOME ;;
  *) DATA_HOME=$HOME/.local/share ;;
esac
DESK_DIR=$DATA_HOME/applications
DESKTOP=$DESK_DIR/$APP_ID.desktop
LINK=$BIN_DIR/iridis
TARGET=$OPT/current/bin/iridis

# ---- Checks: nothing is written until all of them pass ---------------------------------

arch=$(uname -m)
[ "$arch" = x86_64 ] || fail "this package is for x86-64 Linux; this machine is $arch"

# "glibc 2.35" (musl and other C libraries have no GNU_LIBC_VERSION).
libc=$(getconf GNU_LIBC_VERSION 2>/dev/null || true)
libc_ver=${libc#glibc }
version_ge() {
  # version_ge A B: is A >= B, for dotted numbers
  [ "$(printf '%s\n%s\n' "$2" "$1" | sort -t. -k1,1n -k2,2n -k3,3n | head -n 1)" = "$2" ]
}
case $libc in
  glibc\ [0-9]*) version_ge "$libc_ver" "$GLIBC_MIN" ||
    fail "Iridis needs glibc $GLIBC_MIN or later (Ubuntu 22.04, Debian 12, Fedora 36 or newer); this system has glibc $libc_ver" ;;
  *) fail "Iridis needs glibc $GLIBC_MIN or later (Ubuntu 22.04, Debian 12, Fedora 36 or newer); this system's C library is not glibc" ;;
esac

# The package manager, from /etc/os-release: apt, dnf, pacman, zypper or unknown.
distro_family() {
  f=/etc/os-release
  [ -r "$f" ] || f=/usr/lib/os-release
  [ -r "$f" ] || { echo unknown; return; }
  # shellcheck source=/dev/null
  ids=$(ID='' ID_LIKE='' && . "$f" && printf '%s %s' "${ID:-}" "${ID_LIKE:-}")
  for id in $ids; do
    case $id in
      debian | ubuntu | linuxmint | pop | elementary | zorin | neon | kali | raspbian) echo apt; return ;;
      fedora | rhel | centos | rocky | almalinux | ol | amzn | nobara) echo dnf; return ;;
      arch | manjaro | endeavouros | garuda | cachyos | artix) echo pacman; return ;;
      opensuse* | suse | sles | sled) echo zypper; return ;;
    esac
  done
  echo unknown
}
FAMILY=$(distro_family)

LDCONFIG=
for c in ldconfig /sbin/ldconfig /usr/sbin/ldconfig; do
  if out=$("$c" -p 2>/dev/null) && [ -n "$out" ]; then
    LDCONFIG=$out
    break
  fi
done
LDD=
if [ -z "$LDCONFIG" ]; then
  LDD=$(ldd "$HERE/iridis" 2>/dev/null || true)
fi
have_lib() {
  if [ -n "$LDCONFIG" ]; then
    # "	libxcb.so.1 (libc6,x86-64) => /lib/x86_64-linux-gnu/libxcb.so.1"
    printf '%s\n' "$LDCONFIG" | grep -q "^[[:space:]]*$1 (.*x86-64" && return 0
    return 1
  fi
  case $LDD in
    *"$1 => not found"*) return 1 ;;
    *"$1 => /"*) return 0 ;;
  esac
  for d in /usr/lib/x86_64-linux-gnu /lib/x86_64-linux-gnu /usr/lib64 /lib64 /usr/lib; do
    [ -e "$d/$1" ] && return 0
  done
  return 1
}

missing_libs=
missing_pkgs=
column=2
case $FAMILY in
  apt) column=2 ;;
  dnf) column=3 ;;
  pacman) column=4 ;;
  zypper) column=5 ;;
esac
while read -r soname p_apt p_dnf p_pacman p_zypper; do
  [ -n "$soname" ] || continue
  have_lib "$soname" && continue
  missing_libs="$missing_libs $soname"
  case $column in
    2) pkg=$p_apt ;;
    3) pkg=$p_dnf ;;
    4) pkg=$p_pacman ;;
    *) pkg=$p_zypper ;;
  esac
  case " $missing_pkgs " in
    *" $pkg "*) ;;
    *) missing_pkgs="$missing_pkgs $pkg" ;;
  esac
done <<EOF
$LIBS
EOF

if [ -n "$missing_libs" ]; then
  say "Iridis needs these libraries, which are not installed:"
  say " $missing_libs"
  say ""
  case $FAMILY in
    apt) say "Install them with:" && say "" && say "  sudo apt install$missing_pkgs" ;;
    dnf) say "Install them with:" && say "" && say "  sudo dnf install$missing_pkgs" ;;
    pacman) say "Install them with:" && say "" && say "  sudo pacman -S --needed$missing_pkgs" ;;
    zypper) say "Install them with:" && say "" && say "  sudo zypper install$missing_pkgs" ;;
    *) say "Install them with your system's package manager (on Debian and Ubuntu the" &&
      say "packages are:$missing_pkgs)." ;;
  esac
  say ""
  say "Then run this script again. Nothing was installed."
  exit 1
fi

# A Vulkan driver (ICD). Without one Iridis falls back to OpenGL, which is untested.
icd_found=
if [ -n "${VK_ICD_FILENAMES:-}${VK_DRIVER_FILES:-}" ]; then
  icd_found=yes
else
  for d in /usr/share/vulkan/icd.d /etc/vulkan/icd.d /usr/local/share/vulkan/icd.d \
    "$DATA_HOME/vulkan/icd.d"; do
    for j in "$d"/*.json; do
      if [ -e "$j" ]; then
        icd_found=yes
        break 2
      fi
    done
  done
fi
if [ -z "$icd_found" ]; then
  case $FAMILY in
    apt | dnf) mesa="sudo $FAMILY install mesa-vulkan-drivers" ;;
    pacman) mesa="sudo pacman -S --needed vulkan-radeon (AMD), vulkan-intel (Intel) or vulkan-swrast (any GPU, slower)" ;;
    zypper) mesa="sudo zypper install libvulkan_radeon (AMD), libvulkan_intel (Intel) or libvulkan_lvp (any GPU, slower)" ;;
    *) mesa="your distribution's Mesa Vulkan drivers package" ;;
  esac
  say "Warning: no Vulkan driver found (nothing in /usr/share/vulkan/icd.d or /etc/vulkan/icd.d)."
  say "Iridis draws with Vulkan. Install your GPU's driver: NVIDIA's own driver includes one;"
  say "for Intel and AMD, Mesa's:"
  say "  $mesa"
  say "Installing anyway."
  say ""
fi

# Files that are in the way and are not ours: never overwritten.
if [ -e "$LINK" ] || [ -L "$LINK" ]; then
  if [ ! -L "$LINK" ] || [ "$(readlink "$LINK")" != "$TARGET" ]; then
    fail "$LINK already exists and is not Iridis's link. Move it away, then run this script again. Nothing was installed."
  fi
fi
if [ -e "$DESKTOP" ] && ! grep -qx "$MARK" "$DESKTOP"; then
  fail "$DESKTOP already exists and was not written by this script. Move it away, then run this script again. Nothing was installed."
fi
if [ -e "$OPT" ] && [ ! -d "$OPT" ]; then
  fail "$OPT exists and is not a folder. Nothing was installed."
fi

# ---- Install ----------------------------------------------------------------------------

umask 022
RECORD=$OPT/.install-record
# Folders this script makes, so uninstall.sh can remove them again when they are empty.
made_dirs=
make_dir() {
  [ -d "$1" ] && return 0
  make_dir "$(dirname -- "$1")"
  mkdir -- "$1"
  made_dirs="$made_dirs
dir $1"
}
make_dir "$OPT"

STAGE=$OPT/.staging-$$
rm -rf -- "$STAGE"
mkdir -- "$STAGE" "$STAGE/bin"
cp -- "$HERE/iridis" "$STAGE/bin/iridis"
chmod 755 "$STAGE/bin/iridis"
for f in uninstall.sh README.md THIRD-PARTY-NOTICES.txt LICENSE NOTICE VERSION; do
  cp -- "$HERE/$f" "$STAGE/$f"
done
chmod 755 "$STAGE/uninstall.sh"
printf '%s\n' "$VERSION" >"$STAGE/.iridis-install"

previous=
[ -L "$OPT/current" ] && previous=$(readlink "$OPT/current")
if [ -L "$OPT/$VERSION" ]; then
  # Not ours (install.sh makes real folders); mv would move the copy into its target.
  rm -f -- "$OPT/$VERSION"
elif [ -d "$OPT/$VERSION" ]; then
  # The same version again: put the fresh copy in its place.
  mv -- "$OPT/$VERSION" "$OPT/.old-$$"
fi
mv -- "$STAGE" "$OPT/$VERSION"
ln -sfn -- "$VERSION" "$OPT/current"
rm -rf -- "$OPT/.old-$$"

make_dir "$BIN_DIR"
ln -sfn -- "$TARGET" "$LINK"

# The launcher entry. Exec quoting (Desktop Entry spec 1.5): the path in double quotes with
# \ " ` $ escaped and % doubled, then every \ doubled again for the string value.
exec_path=$(printf '%s' "$TARGET" | sed -e 's/[\\"`$]/\\&/g' -e 's/%/%%/g' -e 's/\\/\\\\/g')
try_path=$(printf '%s' "$TARGET" | sed -e 's/\\/\\\\/g')
make_dir "$DESK_DIR"
had_cache=
[ -e "$DESK_DIR/mimeinfo.cache" ] && had_cache=yes
tmp_desktop=$DESK_DIR/.$APP_ID.desktop.$$
while IFS= read -r line || [ -n "$line" ]; do
  case $line in
    *@EXEC@*) line="${line%%@EXEC@*}\"$exec_path\"${line#*@EXEC@}" ;;
    *@TRYEXEC@*) line="${line%%@TRYEXEC@*}$try_path${line#*@TRYEXEC@}" ;;
    *@VERSION@*) line="${line%%@VERSION@*}$VERSION${line#*@VERSION@}" ;;
  esac
  printf '%s\n' "$line"
done <"$HERE/share/$APP_ID.desktop" >"$tmp_desktop"
chmod 644 "$tmp_desktop"
mv -- "$tmp_desktop" "$DESKTOP"
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database -q "$DESK_DIR" >/dev/null 2>&1 || true
fi

# What lies outside $OPT, for uninstall.sh. Earlier installs' lines are kept.
{
  [ -f "$RECORD" ] && cat "$RECORD"
  printf 'link %s\n' "$LINK"
  printf 'desktop %s\n' "$DESKTOP"
  if [ -z "$had_cache" ] && [ -e "$DESK_DIR/mimeinfo.cache" ]; then
    printf 'cache %s\n' "$DESK_DIR/mimeinfo.cache"
  fi
  [ -n "$made_dirs" ] && printf '%s\n' "$made_dirs" | sed '/^$/d'
} | awk '!seen[$0]++' >"$RECORD.$$"
mv -- "$RECORD.$$" "$RECORD"

# Older versions, now that current points at this one. Only folders this script made.
for d in "$OPT"/* "$OPT"/.staging-* "$OPT"/.old-*; do
  if [ ! -d "$d" ] || [ -L "$d" ]; then
    continue
  fi
  name=$(basename -- "$d")
  [ "$name" = "$VERSION" ] && continue
  case $name in
    .staging-* | .old-*) ;;
    *) [ -f "$d/.iridis-install" ] || continue ;;
  esac
  rm -rf -- "${OPT:?}/$name"
done

if [ -n "$previous" ] && [ "$previous" != "$VERSION" ]; then
  say "Iridis $VERSION installed, replacing $previous."
elif [ "$previous" = "$VERSION" ]; then
  say "Iridis $VERSION was already installed; reinstalled it."
else
  say "Iridis $VERSION installed."
fi
# The command to show: plain `iridis` once ~/.local/bin is on PATH, its full path until then.
case ":${PATH:-}:" in
  *":$BIN_DIR:"* | *":$BIN_DIR/:"*) on_path=yes cmd=iridis ;;
  *) on_path= cmd=$LINK ;;
esac

say ""
say "Start it from your app menu (Iridis), or in a terminal:"
say ""
say "  $cmd \"$HERE/sample_project\""
say ""
say "That opens the sample project that came with the package. For your own project, give"
say "its folder instead ($cmd ~/code/my_app); with no folder, Iridis opens the last one."
say ""
say "To uninstall: ~/.local/opt/iridis/current/uninstall.sh"

if [ -z "$on_path" ]; then
  say ""
  say "Note: $BIN_DIR is not on your PATH yet, so a plain 'iridis' is not found; the full"
  say "path above works now. To use 'iridis', add this line to ~/.profile (or ~/.bashrc,"
  say "or ~/.zshrc) and open a new terminal (on many systems, log out and back in):"
  say "  export PATH=\"\$HOME/.local/bin:\$PATH\""
  say "(fish: fish_add_path ~/.local/bin)."
fi
