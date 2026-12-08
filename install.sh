#!/usr/bin/env bash
# Build and install WhatsApp on Linux for the current user (no root needed).
#   ./install.sh              install
#   ./install.sh --autostart  install and start in the background at login
#   ./install.sh --uninstall  remove the app (keeps your account data)
set -euo pipefail

APP=whatsapp-on-linux
BIN="$HOME/.local/bin/$APP"
DESKTOP="$HOME/.local/share/applications/$APP.desktop"
ICON="$HOME/.local/share/icons/hicolor/256x256/apps/$APP.png"
AUTOSTART="$HOME/.config/autostart/$APP.desktop"

if [[ "${1:-}" == "--uninstall" ]]; then
  rm -f "$BIN" "$DESKTOP" "$ICON" "$AUTOSTART"
  echo "Removed. Account data is still in ~/.local/share/$APP and ~/.config/$APP."
  exit 0
fi

cd "$(dirname "$0")"
cargo build --release
TARGET="${CARGO_TARGET_DIR:-target}/release/$APP"

install -Dm755 "$TARGET" "$BIN"
mkdir -p "$(dirname "$ICON")" "$(dirname "$DESKTOP")"
"$BIN" --export-icon "$ICON"

entry() {
  cat <<EOF
[Desktop Entry]
Type=Application
Name=WhatsApp on Linux
Comment=WhatsApp Web with multiple accounts and native notifications
Exec=$BIN $1
Icon=$APP
Terminal=false
Categories=Network;InstantMessaging;Chat;
Keywords=whatsapp;chat;messenger;
StartupWMClass=$APP
StartupNotify=true
EOF
}

entry "" > "$DESKTOP"
if [[ "${1:-}" == "--autostart" ]]; then
  mkdir -p "$(dirname "$AUTOSTART")"
  entry "--background" > "$AUTOSTART"
  echo "Autostart enabled: starts hidden at login, notifications on."
fi
update-desktop-database -q "$(dirname "$DESKTOP")" 2>/dev/null || true
gtk-update-icon-cache -q "$HOME/.local/share/icons/hicolor" 2>/dev/null || true
echo "Installed $BIN. Launch \"WhatsApp on Linux\" from your app menu."
