#!/bin/sh
# Installs Rofiant Monitor for you only, so it doesn't need a password.
set -eu
cd "$(dirname "$0")"
bin="$HOME/.local/bin"
data="${XDG_DATA_HOME:-$HOME/.local/share}"

if ! ./rofiant-monitor --version; then
    echo "Rofiant Monitor can't run on this PC. The error above says why." >&2
    exit 1
fi
install -Dm755 rofiant-monitor "$bin/rofiant-monitor"
install -Dm644 ca.rofiant.performance.png "$data/icons/hicolor/256x256/apps/ca.rofiant.performance.png"
install -Dm644 ca.rofiant.performance.desktop "$data/applications/ca.rofiant.performance.desktop"
# The full path, because some desktops don't look in ~/.local/bin.
sed -i "s|^Exec=.*|Exec=\"$bin/rofiant-monitor\"|" "$data/applications/ca.rofiant.performance.desktop"
echo "Installed. Open Rofiant Monitor from your app menu."
