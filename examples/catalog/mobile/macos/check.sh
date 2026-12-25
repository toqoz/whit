#!/usr/bin/env bash
# Run after xcodegen generate. Needs no simulator.
#
# Usage: bash check.sh build|test DERIVED_DATA
# build: a universal Release app. test: the UI tests on this Mac, which use its
# pointer and keyboard for about a minute.
set -euo pipefail
[[ $# -eq 2 ]] || { echo "Usage: bash check.sh build|test DERIVED_DATA" >&2; exit 2; }
derived=$2
cd "$(dirname "$0")"

case "$1" in
    build)
        rustup target add aarch64-apple-darwin x86_64-apple-darwin
        xcodebuild -project Catalog.xcodeproj -scheme Catalog -configuration Release \
            -destination 'generic/platform=macOS' -derivedDataPath "$derived" \
            ARCHS="arm64 x86_64" ONLY_ACTIVE_ARCH=NO build
        app="$derived/Build/Products/Release/Catalog.app"
        for arch in arm64 x86_64; do
            xcrun lipo "$app/Contents/MacOS/Catalog" -verify_arch "$arch"
        done
        codesign --verify --strict "$app"
        ;;
    test)
        xcodebuild -project Catalog.xcodeproj -scheme Catalog -configuration Debug \
            -destination "platform=macOS,arch=$(uname -m)" -derivedDataPath "$derived" test
        ;;
    *) echo "Usage: bash check.sh build|test DERIVED_DATA" >&2; exit 2 ;;
esac
