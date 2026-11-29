#!/bin/sh
# Build and install wave-scanner for this user: binary in ~/.local/bin, launcher entry + icon
# (shows in rofi / the app launcher), and the overnight scheduler's systemd user unit (not started).
#   contrib/install.sh
set -eu
cd "$(dirname "$0")/.."
cargo build --release
BIN="$HOME/.local/bin"
APPS="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
ICONS="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor/scalable/apps"
UNITS="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
install -Dm755 target/release/wave-scanner "$BIN/wave-scanner"
install -Dm644 contrib/wave-scanner.svg "$ICONS/wave-scanner.svg"
# absolute Exec so launchers that don't see ~/.local/bin in PATH still start it
sed "s#^Exec=wave-scanner#Exec=$BIN/wave-scanner#" contrib/wave-scanner.desktop > "$APPS/wave-scanner.desktop.tmp"
mv "$APPS/wave-scanner.desktop.tmp" "$APPS/wave-scanner.desktop"
install -Dm644 contrib/wave-scanner-schedule.service "$UNITS/wave-scanner-schedule.service"
command -v update-desktop-database >/dev/null && update-desktop-database -q "$APPS" || true
command -v gtk-update-icon-cache >/dev/null && gtk-update-icon-cache -q -t "${ICONS%/scalable/apps}" || true
systemctl --user daemon-reload 2>/dev/null || true
echo "installed $BIN/wave-scanner ($("$BIN/wave-scanner" --version 2>/dev/null || echo wave-scanner))"
echo "launcher: $APPS/wave-scanner.desktop"
echo "overnight scheduler unit: systemctl --user start wave-scanner-schedule"
