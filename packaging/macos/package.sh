#!/usr/bin/env bash
# Builds the macOS release package of RustermX into dist/:
#   RustermX-<version>-macos-universal.dmg   (Apple Silicon and Intel)
#   SHA256SUMS-macos.txt
#
# Needs the Xcode command line tools and both Rust targets:
#   rustup target add aarch64-apple-darwin x86_64-apple-darwin
#
# The application is signed "ad hoc": it runs, but macOS asks the user to
# allow it once, because it is not notarized by Apple.
#
# Options (environment):
#   CODESIGN_IDENTITY   certificate to sign with (default: ad hoc)
set -Eeuo pipefail
trap 'echo "package.sh: failed at line $LINENO: $BASH_COMMAND" >&2' ERR

root=$(cd "$(dirname "$0")/../.." && pwd)
cd "$root"
version=$(sed -n 's/^version *= *"\([^"]*\)".*/\1/p' Cargo.toml | head -n1)
target_dir=${CARGO_TARGET_DIR:-target}
export MACOSX_DEPLOYMENT_TARGET=11.0
echo "RustermX $version"

for t in aarch64-apple-darwin x86_64-apple-darwin; do
    cargo build --release --locked --bin rustermx --target "$t"
done

dist="$root/dist"
work="$dist/macos-work"
app="$work/dmg/RustermX.app"
rm -rf "$work"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources/licenses"

lipo -create -output "$app/Contents/MacOS/rustermx" \
    "$target_dir/aarch64-apple-darwin/release/rustermx" \
    "$target_dir/x86_64-apple-darwin/release/rustermx"
chmod 755 "$app/Contents/MacOS/rustermx"
sed "s/@VERSION@/$version/g" packaging/macos/Info.plist > "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"

icons="$work/rustermx.iconset"
mkdir -p "$icons"
for s in 16 32 128 256; do
    cp "assets/icons/rustermx-$s.png" "$icons/icon_${s}x${s}.png"
    cp "assets/icons/rustermx-$((s * 2)).png" "$icons/icon_${s}x${s}@2x.png"
done
cp assets/icons/rustermx-512.png "$icons/icon_512x512.png"
iconutil -c icns -o "$app/Contents/Resources/rustermx.icns" "$icons"

cp THIRD-PARTY-LICENSES.txt LICENSE-MIT LICENSE-APACHE assets/fonts/Inter-OFL.txt \
    assets/fonts/JetBrainsMono-OFL.txt assets/fonts/terminal/*.txt assets/fonts/terminal/*.md \
    "$app/Contents/Resources/licenses/"

codesign --force --sign "${CODESIGN_IDENTITY:--}" "$app"
codesign --verify --strict --verbose=2 "$app"

ln -s /Applications "$work/dmg/Applications"
name="RustermX-$version-macos-universal.dmg"
rm -f "$dist/$name"
# hdiutil now and then finds the volume busy on build machines.
for try in 1 2 3 4 5; do
    hdiutil create -volname "RustermX $version" -srcfolder "$work/dmg" -fs HFS+ \
        -format UDZO -ov "$dist/$name" && break
    [ "$try" -lt 5 ] || exit 1
    sleep 5
done
(cd "$dist" && shasum -a 256 "$name" > SHA256SUMS-macos.txt && cat SHA256SUMS-macos.txt)
