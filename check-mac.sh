#!/usr/bin/env bash
# The checks that need an Apple silicon Mac with Xcode and a simulator.
# GitHub's arm64 Macs are too short of capacity to run them on every push,
# so run them here before pushing a change they cover. Run from any directory.
#
# Usage: bash check-mac.sh [catalog|restore|stories]...
# No argument runs all three. DEVELOPMENT.md lists what each one covers.
set -euo pipefail
cd "$(dirname "$0")"

[[ "$(uname -sm)" == "Darwin arm64" ]] || { echo "check-mac.sh needs an Apple silicon Mac" >&2; exit 1; }
for arg in "$@"; do
    case "$arg" in
        catalog|restore|stories) ;;
        *) echo "Usage: bash check-mac.sh [catalog|restore|stories]..." >&2; exit 2 ;;
    esac
done
[[ $# -gt 0 ]] || set -- catalog restore stories

need() {
    command -v "$1" >/dev/null || { echo "check-mac.sh $2 needs $1 on PATH" >&2; exit 1; }
}

work=$(mktemp -d)
whit=
cleanup() {
    # Only the iPhone and cache that the stories check created.
    if [[ -n "$whit" ]]; then
        WHIT_STORIES_IOS_CACHE="$work/stories-ios" "$whit" stories clean --only ios || true
    fi
    rm -rf "$work"
}
trap cleanup EXIT

catalog() {
    need xcodegen catalog
    rustup target add aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios

    echo "== Build the catalog from a clean project"
    (cd examples/catalog/mobile/ios && xcodegen generate)
    grep -q 'WhitModels.swift in Sources' examples/catalog/mobile/ios/Catalog.xcodeproj/project.pbxproj
    project=(-project examples/catalog/mobile/ios/Catalog.xcodeproj -scheme Catalog
        -sdk iphonesimulator -destination 'generic/platform=iOS Simulator' ARCHS=arm64
        DEBUG_INFORMATION_FORMAT=dwarf-with-dsym)
    CARGO_PROFILE_DEV_SPLIT_DEBUGINFO=off xcodebuild "${project[@]}" -configuration Debug \
        -derivedDataPath "$work/debug" ENABLE_DEBUG_DYLIB=NO build

    echo "== Symbolize both architectures in a universal dSYM"
    cargo build --locked -p whit-build
    python3 tools/test_symbolize_macos.py

    echo "== Recover a Rust panic from the Catalog simulator log"
    python3 examples/catalog/mobile/ios/check-logbox.py "$work/debug/Build/Products/Debug-iphonesimulator"

    echo "== Package release device and universal simulator libraries"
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

    echo "== Build the Release panic fixture and check its linked dSYM"
    xcodebuild "${project[@]}" -configuration Release -derivedDataPath "$work/release" \
        WHIT_CATALOG_CI_PANIC=1 SWIFT_ACTIVE_COMPILATION_CONDITIONS=WHIT_CATALOG_CI_PANIC build
    products="$work/release/Build/Products/Release-iphonesimulator"
    uuid=$(xcrun dwarfdump --uuid "$products/Catalog.app/Catalog" | awk '/^UUID:/ { print $2 }')
    test -n "$uuid"
    xcrun dwarfdump --uuid "$products/Catalog.app.dSYM" | grep -F "$uuid"
    xcrun dwarfdump --debug-line "$products/Catalog.app.dSYM" | grep -F '.rs"' | sed -n '1,5p'

    echo "== Recover the Release panic and measure OSLog after Swift try! exits"
    python3 -B examples/catalog/mobile/ios/test_panic_metrics.py
    python3 examples/catalog/mobile/ios/check-logbox.py "$products" --release --fatal-trials 20
}

restore() {
    need xcodegen restore
    # The Swift package tests run in the Check workflow.
    bash examples/restore/ios/test-ios.sh iphone
    bash examples/restore/ios/test-ios.sh ipad
}

stories() {
    need adb stories
    need android stories
    echo "== Check iOS and Android together with the installed CLI"
    cargo install --locked --path cli --root "$work/whit"
    whit="$work/whit/bin/whit"
    # The cleanup tests below run even when this part fails, as they tell
    # whether the failure left something behind.
    set +e
    (
        set -e
        cd "$work"
        # Populate an isolated cache, then restart UIKit from a second
        # launcher and require proof of a real cache hit.
        export PATH="$work/whit/bin:$PATH" WHIT_STORIES_IOS_CACHE="$work/stories-ios"
        # Lose one UIKit redraw and one move. The Mac host must recover both.
        export WHIT_REQUIRE_STORIES=1 WHIT_TEST_REDRAW=1 WHIT_STORIES_SCREENS="${WHIT_STORIES_SCREENS:-$work/screens}"
        # The Simulator display can stop updating on an idle Mac.
        caffeinate -du whit stories doctor --smoke
        WHIT_STORIES_SCREENS="$WHIT_STORIES_SCREENS/reuse" \
            caffeinate -du whit stories doctor --smoke --only ios 2>&1 | tee reuse.log
        grep -Fx '[ios] Reused the installed app' reuse.log
    )
    smoke=$?
    set -e

    echo "== Check process and iPhone cleanup on macOS"
    cargo test --locked -p whit-stories
    return "$smoke"
}

for check in "$@"; do
    echo "==== $check"
    "$check"
done
echo "check-mac.sh passed: $*"
