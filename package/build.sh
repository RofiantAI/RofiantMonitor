#!/bin/sh
# Makes the download for a release: target/rofiant-monitor-x86_64-linux.tar.gz
set -eu
cd "$(dirname "$0")/.."
# Tells the app to update by downloading, not from source code.
ROFIANT_RELEASE=1 cargo build --release --locked --target-dir target/package
out=target/rofiant-monitor
rm -rf "$out"
mkdir -p "$out/licenses"
cp target/package/release/rofiant "$out/rofiant-monitor"
cp package/install.sh package/ca.rofiant.performance.desktop LICENSE "$out"
cp assets/logo-large.png "$out/ca.rofiant.performance.png"
cp assets/fonts/OFL.txt assets/LUCIDE-LICENSE "$out/licenses"
tar -C target --owner=0 --group=0 -czf target/rofiant-monitor-x86_64-linux.tar.gz rofiant-monitor
