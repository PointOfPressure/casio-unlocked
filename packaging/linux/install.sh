#!/bin/bash
# Installs the Linux build for the current user: ~/.local/bin, a menu entry and the icon.
set -euo pipefail
cd "$(dirname "$0")/../.."
BIN=${1:-target/release/casio-unlocked}
install -Dm755 "$BIN" ~/.local/bin/casio-unlocked
install -Dm644 assets/icon-256.png ~/.local/share/icons/hicolor/256x256/apps/casio-unlocked.png
install -Dm644 packaging/linux/casio-unlocked.desktop ~/.local/share/applications/casio-unlocked.desktop
echo "Installed. Start it from the app menu, or run casio-unlocked."
