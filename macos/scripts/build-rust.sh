#!/usr/bin/env bash
# Builds Varve's services for the Mac app: crates/ffi as a static library in
# macos/build/rust/libvarve_ffi.a, where Package.swift looks for it.
#
#   UNIVERSAL=1   builds for Apple Silicon and Intel and joins them into one library
#                 (needs: rustup target add aarch64-apple-darwin x86_64-apple-darwin)
#   PROFILE=dev   a debug build (default: release)
set -euo pipefail

macos="$(cd "$(dirname "$0")/.." && pwd)"
root="$(cd "$macos/.." && pwd)"
cd "$root"

profile="${PROFILE:-release}"
dir="release"
[ "$profile" = "release" ] || dir="debug"
out="$macos/build/rust"
mkdir -p "$out"

# The app runs on macOS 26, so the library may use what that has.
export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-26.0}"

if [ "${UNIVERSAL:-0}" = "1" ]; then
    libs=()
    for target in aarch64-apple-darwin x86_64-apple-darwin; do
        cargo build --locked --profile "$profile" -p varve-ffi --target "$target"
        libs+=("target/$target/$dir/libvarve_ffi.a")
    done
    lipo -create "${libs[@]}" -output "$out/libvarve_ffi.a"
else
    cargo build --locked --profile "$profile" -p varve-ffi
    cp "target/$dir/libvarve_ffi.a" "$out/libvarve_ffi.a"
fi

echo "Built $out/libvarve_ffi.a ($(lipo -archs "$out/libvarve_ffi.a"))"
