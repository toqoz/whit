#!/usr/bin/env bash
# Build the Catalog for iOS, symbolize it, and recover its panics from the log
# of a simulator.
#
# Usage: bash check-catalog.sh [SIMULATOR]
# tools/simulator.py explains the name. The simulator stays booted.
set -euo pipefail
cd "$(dirname "$0")/../../../.."

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
step() { echo "== $1"; }

device=$(python3 tools/simulator.py iPhone 18 "$@")
rustup target add aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios

step "Build the Catalog from a clean project"
(cd examples/catalog/apps/ios && bash ../../../../tools/xcodegen.sh generate)
grep -q 'WhitModels.swift in Sources' examples/catalog/apps/ios/Catalog.xcodeproj/project.pbxproj
project=(-project examples/catalog/apps/ios/Catalog.xcodeproj -scheme Catalog
    -sdk iphonesimulator -destination 'generic/platform=iOS Simulator' ARCHS=arm64
    DEBUG_INFORMATION_FORMAT=dwarf-with-dsym)
CARGO_PROFILE_DEV_SPLIT_DEBUGINFO=off xcodebuild "${project[@]}" -configuration Debug \
    -derivedDataPath "$work/debug" ENABLE_DEBUG_DYLIB=NO build

step "Symbolize both architectures in a universal dSYM"
cargo build --locked -p whit-build
python3 tools/test_symbolize_macos.py

step "Recover a Rust panic from the Catalog simulator log"
python3 examples/catalog/apps/ios/check-logbox.py "$work/debug/Build/Products/Debug-iphonesimulator" "$device"

step "Package release device and universal simulator libraries"
cargo run --locked -p whit-build -- build ios --locked --release --xcframework \
    --manifest-path examples/catalog/Cargo.toml --out-dir "$work/component" \
    --target aarch64-apple-ios,aarch64-apple-ios-sim,x86_64-apple-ios
framework="$work/component/whit_catalog.xcframework"
test -f "$framework/Info.plist"
test -f "$framework/ios-arm64/Headers/module.modulemap"
# One architecture per call: the lipo in Xcode 27 rejects a list.
for arch in arm64 x86_64; do
    xcrun lipo "$framework"/ios-*-simulator/libwhit_catalog.a -verify_arch "$arch"
done

step "Build the Release panic fixture and check its linked dSYM"
xcodebuild "${project[@]}" -configuration Release -derivedDataPath "$work/release" \
    WHIT_CATALOG_CI_PANIC=1 SWIFT_ACTIVE_COMPILATION_CONDITIONS=WHIT_CATALOG_CI_PANIC build
products="$work/release/Build/Products/Release-iphonesimulator"
uuid=$(xcrun dwarfdump --uuid "$products/Catalog.app/Catalog" | awk '/^UUID:/ { print $2 }')
test -n "$uuid"
xcrun dwarfdump --uuid "$products/Catalog.app.dSYM" | grep -F "$uuid"
xcrun dwarfdump --debug-line "$products/Catalog.app.dSYM" | grep -F '.rs"' | sed -n '1,5p'

step "Recover the Release panic and measure OSLog after Swift try! exits"
python3 -B examples/catalog/apps/ios/test_panic_metrics.py
python3 examples/catalog/apps/ios/check-logbox.py "$products" "$device" --release --fatal-trials 20
