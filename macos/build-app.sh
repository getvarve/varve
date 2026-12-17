#!/usr/bin/env bash
# Builds "Varve Native Dev.app" into macos/build: Varve's services (scripts/build-rust.sh) and the
# SwiftUI app on top of it. Ad-hoc signed; a development build that needs VARVE_DATA_DIR.
#
#   PROFILE=dev   debug builds of the Rust library and the app (default: release)
#
# Run it with demo data and secrets in memory:
#   cargo run -p varve-ffi --example demo-data -- "$dir"
#   VARVE_DATA_DIR="$dir" VARVE_SECRETS=memory "macos/build/Varve Native Dev.app/Contents/MacOS/Varve"
set -euo pipefail

cd "$(dirname "$0")"

PROFILE="${PROFILE:-release}" scripts/build-rust.sh

configuration=release
[ "${PROFILE:-release}" = "release" ] || configuration=debug
swift build -c "$configuration" --product Varve
bin_path="$(swift build -c "$configuration" --product Varve --show-bin-path)"

app="build/Varve Native Dev.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$bin_path/Varve" "$app/Contents/MacOS/Varve"
for bundle in "$bin_path"/*.bundle; do
    [ -d "$bundle" ] || continue
    ditto "$bundle" "$app/Contents/Resources/$(basename "$bundle")"
done
cp Resources/Info.plist "$app/Contents/Info.plist"
cp ../app/src-tauri/icons/icon.icns "$app/Contents/Resources/AppIcon.icns"

codesign --force --sign - "$app"
codesign --verify --deep --strict "$app"
echo "Built $app ($(lipo -archs "$app/Contents/MacOS/Varve")), ad-hoc signed"
