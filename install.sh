#!/bin/sh
# Install, update or remove Parley on Linux (x86_64), for this user.
#
#   curl -fsSL https://raw.githubusercontent.com/aiyu-ayaan/Parley/master/install.sh | sh
#   ... | sh -s -- --channel beta     newest beta or stable build
#   ... | sh -s -- --version 0.0.1    a specific release
#   ... | sh -s -- --autostart        also start hidden at login, so notifications work at once
#   ... | sh -s -- --uninstall        remove it (account data is kept)
#   ./install.sh --from-source        build this checkout instead of downloading
#
# Channel fallback: stable is wanted, but when nothing stable is released yet the newest beta is
# taken, then the newest alpha. --channel beta starts at beta, --channel alpha takes the newest
# build of any kind.
#
# WebKitGTK 4.1, AppIndicator and libxdo (tray menu) are installed with the system package manager (sudo asks for
# your password) when they are missing. Everything else goes to ~/.local, no root needed.
#
# POSIX sh: it is piped into whatever `sh` is, which on Debian and Ubuntu is dash.
set -eu

REPO="aiyu-ayaan/Parley"
API="${PARLEY_RELEASES_URL:-https://api.github.com/repos/$REPO/releases?per_page=100}"
APP=parley
DATA_HOME="${XDG_DATA_HOME:-$HOME/.local/share}"
CONFIG_HOME="${XDG_CONFIG_HOME:-$HOME/.config}"
BIN="$HOME/.local/bin/$APP"
DESKTOP_FILE="$DATA_HOME/applications/$APP.desktop"
ICONS="$DATA_HOME/icons/hicolor"
SIZES="16 22 24 32 48 64 128 256 512"
AUTOSTART_FILE="$CONFIG_HOME/autostart/$APP.desktop"

CHANNEL=stable
VERSION=""
FROM_SOURCE=0
FROM_FILE=""
AUTOSTART=0
DEPS=1
UNINSTALL=0

die() { printf 'error: %s\n' "$*" >&2; exit 1; }
warn() { printf 'warning: %s\n' "$*" >&2; }
say() { printf '%s\n' "$*"; }
have() { command -v "$1" >/dev/null 2>&1; }

usage() {
  cat <<EOF
Usage: install.sh [options]
  --channel stable|beta|alpha  steadiest channel to start from (default stable, falls back to beta, then alpha)
  --version X.Y.Z[-beta.N]     install that release
  --from-source                build the checkout this script is in (needs Rust)
  --from-file PATH             install a downloaded Parley-*.tar.gz
  --autostart                  start hidden at login
  --no-deps                    do not install system packages
  --uninstall                  remove Parley (account data is kept)
EOF
}

while [ $# -gt 0 ]; do
  case "$1" in
    --channel) CHANNEL="${2:?--channel needs a value}"; shift 2 ;;
    --version) VERSION="${2:?--version needs a value}"; VERSION="${VERSION#v}"; shift 2 ;;
    --from-source) FROM_SOURCE=1; shift ;;
    --from-file) FROM_FILE="${2:?--from-file needs a path}"; shift 2 ;;
    --autostart) AUTOSTART=1; shift ;;
    --no-deps) DEPS=0; shift ;;
    --uninstall) UNINSTALL=1; shift ;;
    -h | --help) usage; exit 0 ;;
    *) usage >&2; die "unknown option: $1" ;;
  esac
done
case "$CHANNEL" in stable | beta | alpha) ;; *) die "--channel must be stable, beta or alpha" ;; esac
[ "$(id -u)" -ne 0 ] || die "run this as the user who will use Parley, not as root (it asks for sudo itself when needed)."

refresh_menus() {
  have update-desktop-database && update-desktop-database -q "$DATA_HOME/applications" 2>/dev/null || true
  have gtk-update-icon-cache && gtk-update-icon-cache -q -t "$ICONS" 2>/dev/null || true
}

# --- Uninstall ---------------------------------------------------------------

if [ "$UNINSTALL" -eq 1 ]; then
  pkill -x "$APP" 2>/dev/null || true
  rm -f "$BIN" "$BIN.part" "$DESKTOP_FILE" "$AUTOSTART_FILE" "$ICONS/scalable/apps/$APP.svg"
  # The hidden per-account entries Parley writes for its dock icons (ids start with "a").
  rm -f "$DATA_HOME/applications/$APP-a"*.desktop
  for s in $SIZES; do rm -f "$ICONS/${s}x${s}/apps/$APP.png"; done
  refresh_menus
  say "Parley is removed. Account data is still in $DATA_HOME/$APP and $CONFIG_HOME/$APP."
  exit 0
fi

case "$(uname -m)" in x86_64 | amd64) ;; *) [ "$FROM_SOURCE" -eq 1 ] || die "release builds are x86_64 only; this machine is $(uname -m). Use --from-source." ;; esac

# The checkout this script lives in, if any: empty when piped into sh.
SRC_DIR=""
case "$0" in
  */install.sh | install.sh)
    d="$(cd "$(dirname "$0")" && pwd)"
    grep -q '^name = "parley"' "$d/Cargo.toml" 2>/dev/null && SRC_DIR="$d" ;;
esac
[ "$FROM_SOURCE" -eq 0 ] || [ -n "$SRC_DIR" ] || die "--from-source needs a Parley checkout: run ./install.sh from inside it."

# --- System packages ---------------------------------------------------------

sudo_run() {
  if have sudo; then sudo "$@"; else die "sudo is needed to install: $*"; fi
}

has_lib() {
  { ldconfig -p 2>/dev/null || /sbin/ldconfig -p 2>/dev/null; } | grep -q "$1"
}

# Prints "<manager> <runtime packages> | <build packages>" for this distribution.
packages() {
  if have apt-get; then
    echo "apt libwebkit2gtk-4.1-0 libayatana-appindicator3-1 libxdo3 | libwebkit2gtk-4.1-dev libayatana-appindicator3-dev libxdo-dev build-essential pkg-config"
  elif have dnf; then
    echo "dnf webkit2gtk4.1 libayatana-appindicator-gtk3 libxdo | webkit2gtk4.1-devel libayatana-appindicator-gtk3-devel libxdo-devel gcc pkgconf-pkg-config"
  elif have pacman; then
    echo "pacman webkit2gtk-4.1 libayatana-appindicator xdotool | base-devel"
  elif have zypper; then
    echo "zypper libwebkit2gtk-4_1-0 libayatana-appindicator3-1 libxdo3 | pkgconfig(webkit2gtk-4.1) pkgconfig(ayatana-appindicator3-0.1) xdotool-devel gcc"
  fi
}

install_deps() {
  need_build="$1"
  if [ "$need_build" -eq 0 ] && has_lib libwebkit2gtk-4.1.so.0 && has_lib libayatana-appindicator3.so.1 && has_lib libxdo.so.3; then
    return 0
  fi
  line="$(packages)"
  if [ -z "$line" ]; then
    warn "unknown package manager. Install WebKitGTK 4.1 and libayatana-appindicator3 yourself."
    return 0
  fi
  pm="${line%% *}"
  rest="${line#* }"
  pkgs="${rest%% |*}"
  [ "$need_build" -eq 0 ] || pkgs="$pkgs ${rest#*| }"
  say "Installing system packages ($pm): $pkgs"
  # shellcheck disable=SC2086 # word splitting is the point: one argument per package
  case "$pm" in
    apt) sudo_run apt-get update -q && sudo_run apt-get install -y $pkgs ;;
    dnf) sudo_run dnf install -y $pkgs ;;
    pacman) sudo_run pacman -S --needed --noconfirm $pkgs ;;
    zypper) sudo_run zypper --non-interactive install $pkgs ;;
  esac || die "installing $pkgs failed. Install them yourself, then run this again with --no-deps."
}

# --- Pick and fetch a build --------------------------------------------------

if have curl; then
  fetch() { curl -fsSL --retry 3 "$1"; }
  fetch_to() { curl -fL --retry 3 --progress-bar -o "$2" "$1"; }
elif have wget; then
  fetch() { wget -qO- "$1"; }
  fetch_to() { wget -q --show-progress -O "$2" "$1"; }
else
  fetch() { die "curl or wget is needed to download Parley."; }
  fetch_to() { fetch "$1"; }
fi

# Newest build of one channel (or the exact --version) from the release list, as
# "<version> <url>". The sort key orders by number, then alpha < beta < stable, then the
# pre-release number (plain `sort -V` puts 0.0.1 before 0.0.1-alpha.1).
pick() {
  printf '%s\n' "$releases" | grep -oE 'https://[^"]*/Parley-[0-9][^"/]*-x86_64-linux\.tar\.gz' | sort -u |
    awk -v channel="$1" -v want="$VERSION" '{
      v = $0; sub(/.*\/Parley-/, "", v); sub(/-x86_64-linux\.tar\.gz$/, "", v)
      if (v !~ /^[0-9]+\.[0-9]+\.[0-9]+(-(alpha|beta)\.[0-9]+)?$/) next
      split(v, p, /[.-]/)
      stage = 2; n = 99999
      if (p[4] == "alpha") { stage = 0; n = p[5] } else if (p[4] == "beta") { stage = 1; n = p[5] }
      if (want != "" ? v != want : (stage == 0 && channel != "alpha") || (stage == 1 && channel == "stable")) next
      printf "%08d.%08d.%08d.%d.%08d %s %s\n", p[1], p[2], p[3], stage, n, v, $0
    }' | sort | tail -n 1 | cut -d' ' -f2-
}

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK" "$BIN.part"' EXIT INT TERM

NEW=""     # the binary to install
SVG=""     # its icon
LABEL=""

if [ -n "$FROM_FILE" ]; then
  [ "$DEPS" -eq 0 ] || install_deps 0
  tar -xzf "$FROM_FILE" -C "$WORK" || die "cannot unpack $FROM_FILE"
  LABEL="$(basename "$FROM_FILE" .tar.gz)"
  LABEL="${LABEL#Parley-}"
  LABEL="${LABEL%-x86_64-linux}"
elif [ "$FROM_SOURCE" -eq 0 ]; then
  say "Looking up Parley releases..."
  releases="$(fetch "$API")" || die "could not reach GitHub. Try again in a while, or use --from-source."
  found=""
  if [ -n "$VERSION" ]; then
    found="$(pick "$CHANNEL")"
    [ -n "$found" ] || die "no Linux build of version $VERSION. See https://github.com/$REPO/releases"
  else
    # stable -> beta -> alpha: the first channel with a build wins.
    case "$CHANNEL" in stable) order="stable beta alpha" ;; beta) order="beta alpha" ;; *) order="alpha" ;; esac
    for ch in $order; do
      found="$(pick "$ch")"
      if [ -n "$found" ]; then
        [ "$ch" = "$CHANNEL" ] || say "No $CHANNEL release yet; taking the newest $ch build."
        break
      fi
    done
  fi
  if [ -n "$found" ]; then
    LABEL="${found%% *}"
    url="${found#* }"
    [ "$DEPS" -eq 0 ] || install_deps 0
    say "Downloading Parley $LABEL..."
    fetch_to "$url" "$WORK/parley.tar.gz" || die "the download failed. Nothing was changed."
    # The checksum the release publishes next to the tarball, when sha256sum is here to check it.
    if have sha256sum && sum="$(fetch "$url.sha256" 2>/dev/null)"; then
      [ "$(sha256sum "$WORK/parley.tar.gz" | cut -d' ' -f1)" = "${sum%% *}" ] ||
        die "the download is damaged (checksum mismatch). Nothing was changed."
    fi
    tar -xzf "$WORK/parley.tar.gz" -C "$WORK" || die "the download is not a Parley archive. Nothing was changed."
  elif [ -n "$SRC_DIR" ]; then
    say "Nothing released yet; building this checkout instead."
    FROM_SOURCE=1
  else
    die "nothing is released yet. Clone https://github.com/$REPO and run ./install.sh --from-source"
  fi
fi

if [ "$FROM_SOURCE" -eq 1 ]; then
  [ "$DEPS" -eq 0 ] || install_deps 1
  have cargo || die "Rust is needed to build from source: https://rustup.rs"
  say "Building Parley (release)..."
  (cd "$SRC_DIR" && cargo build --release --locked) || die "the build failed. Nothing was changed."
  NEW="${CARGO_TARGET_DIR:-$SRC_DIR/target}/release/$APP"
  SVG="$SRC_DIR/assets/parley.svg"
  LABEL="$(sed -n 's/^version = "\(.*\)"/\1/p' "$SRC_DIR/Cargo.toml" | head -n 1) (source)"
else
  NEW="$(find "$WORK" -type f -name "$APP" | head -n 1)"
  SVG="$(find "$WORK" -type f -name "$APP.svg" | head -n 1)"
  [ -n "$NEW" ] || die "the archive has no $APP binary. Nothing was changed."
fi

# An error page saved under the right name must not become the app.
[ "$(head -c 4 "$NEW" | od -An -c | tr -d ' \n')" = '177ELF' ] || die "that is not a Linux program. Nothing was changed."

# --- Install -----------------------------------------------------------------

mkdir -p "$(dirname "$BIN")"
cp "$NEW" "$BIN.part"
chmod 755 "$BIN.part"
# A rename within one directory: a running Parley keeps the old file until it restarts, and a
# failure before this line leaves the installed version untouched.
mv -f "$BIN.part" "$BIN"

if [ -n "$SVG" ]; then
  mkdir -p "$ICONS/scalable/apps"
  cp "$SVG" "$ICONS/scalable/apps/$APP.svg"
fi
# Pixel sizes too: some docks, trays and menus ignore the scalable icon.
for s in $SIZES; do
  mkdir -p "$ICONS/${s}x${s}/apps"
  "$BIN" --export-icon "$ICONS/${s}x${s}/apps/$APP.png" "$s" 2>/dev/null ||
    { warn "could not draw the $s px icon (is WebKitGTK 4.1 installed?)"; break; }
done

entry() {
  cat <<EOF
[Desktop Entry]
Type=Application
Name=Parley
Comment=WhatsApp Web with multiple accounts and native notifications
Exec=$BIN${1:+ $1}
TryExec=$BIN
Icon=$ICON_VALUE
Terminal=false
Categories=Network;InstantMessaging;Chat;
Keywords=whatsapp;chat;messenger;
StartupWMClass=$APP
StartupNotify=true
EOF
}

# An absolute icon path shows at once and survives a stale icon-theme cache; the theme name
# is the fallback when the archive had no SVG.
ICON_VALUE="$APP"
[ ! -f "$ICONS/scalable/apps/$APP.svg" ] || ICON_VALUE="$ICONS/scalable/apps/$APP.svg"

have google-chrome-stable || have google-chrome || have chromium || have chromium-browser || have brave-browser ||
  have microsoft-edge-stable || warn "no Chrome, Chromium, Brave or Edge found. Parley needs one to open accounts."

mkdir -p "$(dirname "$DESKTOP_FILE")"
entry "" > "$DESKTOP_FILE"
# An update keeps autostart on when an earlier install turned it on.
if [ "$AUTOSTART" -eq 1 ] || [ -f "$AUTOSTART_FILE" ]; then
  mkdir -p "$(dirname "$AUTOSTART_FILE")"
  entry "--background" > "$AUTOSTART_FILE"
  AUTOSTART=1
fi
refresh_menus

say "Parley $LABEL is installed. Launch it from your app menu, or run '$APP'."
[ "$AUTOSTART" -eq 0 ] || say "Autostart is on: Parley starts hidden at login, notifications on."
case ":$PATH:" in *":$HOME/.local/bin:"*) ;; *) warn "$HOME/.local/bin is not on your PATH; the menu entry still works." ;; esac
if pgrep -x "$APP" >/dev/null 2>&1; then say "Restart Parley to use the new version."; fi
if ! has_lib libayatana-appindicator3.so.1; then warn "libayatana-appindicator3 is missing: no tray icon until it is installed."; fi
