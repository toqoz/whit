#!/usr/bin/env bash
# Build a universal Release app and run the UI tests on this Mac. They use its
# pointer and keyboard for about a minute, so leave both alone.
#
# Usage: bash check.sh [build]
# build: without the UI tests.
set -euo pipefail
[[ $# -eq 0 || "$*" == build ]] || { echo "Usage: bash check.sh [build]" >&2; exit 2; }
cd "$(dirname "$0")"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
rustup target add aarch64-apple-darwin x86_64-apple-darwin
bash ../../../../tools/xcodegen.sh generate
xcodebuild -project Catalog.xcodeproj -scheme Catalog -configuration Release \
    -destination 'generic/platform=macOS' -derivedDataPath "$work" \
    ARCHS="arm64 x86_64" ONLY_ACTIVE_ARCH=NO build
app="$work/Build/Products/Release/Catalog.app"
for arch in arm64 x86_64; do
    xcrun lipo "$app/Contents/MacOS/Catalog" -verify_arch "$arch"
done
codesign --verify --strict "$app"
[[ $# -eq 0 ]] || exit 0

xcodebuild -project Catalog.xcodeproj -scheme Catalog -configuration Debug \
    -destination "platform=macOS,arch=$(uname -m)" -derivedDataPath "$work" test
