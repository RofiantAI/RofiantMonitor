#!/bin/sh
# Downloads the newest Rofiant and installs it for you only, without a password:
#   curl -fsSL https://raw.githubusercontent.com/RofiantAI/RofiantMonitor/main/install.sh | sh
set -eu

# In a function so that nothing runs if only half of this file arrives.
main() {
    if [ "$(uname -sm)" != "Linux x86_64" ]; then
        echo "Rofiant needs Linux on a 64-bit Intel or AMD PC." >&2
        exit 1
    fi
    if [ "$(id -u)" = 0 ]; then
        echo "Run this without sudo. Rofiant installs for you only." >&2
        exit 1
    fi
    temp=$(mktemp -d)
    trap 'rm -rf "$temp"' EXIT
    echo "Downloading Rofiant..."
    curl -fL --progress-bar -o "$temp/rofiant.tar.gz" \
        "${ROFIANT_DOWNLOAD:-https://github.com/RofiantAI/RofiantMonitor/releases/latest/download/rofiant-monitor-x86_64-linux.tar.gz}"
    tar -C "$temp" -xzf "$temp/rofiant.tar.gz"
    "$temp/rofiant-monitor/install.sh"
}
main
