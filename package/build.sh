#!/bin/sh
# Makes the downloads for a release: target/rofiant-monitor-x86_64-linux.{tar.gz,deb,rpm,AppImage}
set -eu
cd "$(dirname "$0")/.."
export VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml)"
# Tells the app to update by downloading, not from source code.
ROFIANT_RELEASE=1 cargo build --release --locked --target-dir target/package
out=target/rofiant-monitor
file=target/rofiant-monitor-x86_64-linux
rm -rf "$out" "$file".*
mkdir -p "$out/licenses"
cp target/package/release/rofiant "$out/rofiant-monitor"
cp package/install.sh package/ca.rofiant.performance.desktop LICENSE "$out"
cp assets/logo-large.png "$out/ca.rofiant.performance.png"
cp assets/fonts/OFL.txt assets/LUCIDE-LICENSE "$out/licenses"
tar -C target --owner=0 --group=0 -czf "$file.tar.gz" rofiant-monitor

# Downloads a build tool, unless it's not the exact file it was when added here.
tool() {
    echo "$2  $1" | sha256sum --check --status 2>/dev/null && return
    curl -fsSL -o "$1" "$3"
    echo "$2  $1" | sha256sum --check
}
tools=target/package/tools
mkdir -p "$tools"
tool "$tools/nfpm.tar.gz" 2afaa5ffb5e3493402e31e7c67a5a1fb42133e3f66fc315ca0051934125561c7 \
    https://github.com/goreleaser/nfpm/releases/download/v2.49.0/nfpm_2.49.0_Linux_x86_64.tar.gz
tool "$tools/appimage" 2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d \
    https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64

tar -C "$tools" -xzf "$tools/nfpm.tar.gz" nfpm
for kind in deb rpm; do
    "$tools/nfpm" package --config package/nfpm.yaml --packager "$kind" --target "$file.$kind"
done

# An AppImage is a small program followed by a disk image, which it opens and runs AppRun from.
app=target/package/AppDir
rm -rf "$app"
cp -r "$out" "$app"
rm "$app/install.sh"
ln -s rofiant-monitor "$app/AppRun"
ln -s ca.rofiant.performance.png "$app/.DirIcon"
mksquashfs "$app" "$app.squashfs" -noappend -root-owned -comp zstd -quiet -no-progress
cat "$tools/appimage" "$app.squashfs" > "$file.AppImage"
chmod +x "$file.AppImage"
