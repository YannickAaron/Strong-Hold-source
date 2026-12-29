#!/bin/bash
# Builds Strong-Hold-x86_64.AppImage (into target/linux, or the folder given as $1): the Linux version in one file that runs
# where it lies (docs/LINUX.md). Like the Mac app it carries nothing of Firefly's: the first start reads the player's own copy,
# installed with Steam. Needs Docker (scripts/build_linux.sh) and cargo-about. Runs on a Mac or on Linux.
# An AppImage is a small start program (the runtime, pinned by hash) followed by a squashfs of the AppDir it mounts and starts.
# No system library goes in: a bundled libwayland-client has crashed other Vulkan AppImages.
set -euo pipefail
cd "$(dirname "$0")"
OUT="${1:-$PWD/../target/linux}"; mkdir -p "$OUT"; OUT=$(cd "$OUT" && pwd)
VERSION="${SHC_VERSION:-$(awk -F'\"' '/^version = /{print $2; exit}' Cargo.toml)}"
NAME=Strong-Hold-x86_64.AppImage # same name every release: .../releases/latest/download/<name>, update.rs APPIMAGE
RT_URL="https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64"
RT_SHA="2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d"
RT="${XDG_CACHE_HOME:-$HOME/Library/Caches}/shc-build/appimage-runtime-20251108-x86_64"

command -v cargo-about >/dev/null || { echo "needs cargo-about: cargo install --locked cargo-about --features cli"; exit 1; }
SHC_VERSION="$VERSION" ../scripts/build_linux.sh # update.rs compares it with the latest release
mkdir -p "$(dirname "$RT")"
[ -f "$RT" ] || curl -fsSL "$RT_URL" -o "$RT"
echo "$RT_SHA  $RT" | shasum -a 256 -c - >/dev/null || { echo "the AppImage runtime doesn't match its pinned hash: delete $RT and try again"; exit 1; }

DIR="$(mktemp -d)/AppDir"
mkdir -p "$DIR/usr/bin" "$DIR/usr/share/doc/strong-hold"
cp ../target/linux/shc-viewer "$DIR/usr/bin/"
ln -s usr/bin/shc-viewer "$DIR/AppRun"
cp icon/AppIcon.png "$DIR/strong-hold.png"
ln -s strong-hold.png "$DIR/.DirIcon"
cat > "$DIR/strong-hold.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Strong Hold
Comment=Play your own copy of Stronghold Crusader: Definitive Edition natively
Exec=shc-viewer
Icon=strong-hold
Categories=Game;StrategyGame;
Terminal=false
StartupWMClass=strong-hold
X-AppImage-Version=$VERSION
DESKTOP
# licence notices: every crate linked in (about.toml), libvpx (static), what iroh took from Tailscale, the AppImage runtime
cargo about -L error generate --locked about.hbs -o "$DIR/usr/share/doc/strong-hold/THIRD-PARTY-NOTICES.txt"
cat licenses/libvpx.txt licenses/iroh-tailscale.txt licenses/appimage-runtime.txt >> "$DIR/usr/share/doc/strong-hold/THIRD-PARTY-NOTICES.txt"

docker run --rm -v "$DIR:/AppDir:ro" -v "$OUT:/out" shc-linux-build mksquashfs /AppDir /out/.app.squashfs -all-root -noappend -comp zstd -quiet -no-progress
cat "$RT" "$OUT/.app.squashfs" > "$OUT/$NAME"
rm -f "$OUT/.app.squashfs"
chmod +x "$OUT/$NAME"
echo "built $OUT/$NAME ($(du -h "$OUT/$NAME" | cut -f1))"
