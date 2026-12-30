#!/usr/bin/env bash
# The checks that need an Apple silicon Mac with Xcode, most with a simulator.
# GitHub's Macs are too short of capacity to run them on every push, so run
# them here before pushing a change they cover. Run from any directory.
#
# Usage: bash check-mac.sh [-v] [swift|catalog|macos|canvas|input-ios|input-android|restore|stories]...
# No name runs all eight. DEVELOPMENT.md lists what each one covers.
#
# Only the steps and the result are printed. The rest goes to a log, which is
# kept and shown from its end when a check fails. -v, or CI, prints everything.
set -euo pipefail
cd "$(dirname "$0")"
root=$PWD

[[ "$(uname -sm)" == "Darwin arm64" ]] || { echo "check-mac.sh needs an Apple silicon Mac" >&2; exit 1; }
verbose=${CI:+1}
checks=()
for arg in "$@"; do
    case "$arg" in
        -v) verbose=1 ;;
        swift|catalog|macos|canvas|input-ios|input-android|restore|stories) checks+=("$arg") ;;
        *) echo "Usage: bash check-mac.sh [-v] [swift|catalog|macos|canvas|input-ios|input-android|restore|stories]..." >&2; exit 2 ;;
    esac
done
[[ ${#checks[@]} -gt 0 ]] || checks=(swift catalog macos canvas input-ios input-android restore stories)

# One run at a time on a Mac. Every run uses the same simulators, and a
# second one replaces the app the first is testing, so a second run waits for
# the first. A CI runner has one job.
if [[ -z "${CI:-}${CHECK_MAC_LOCKED:-}" ]]; then
    lock="${TMPDIR:-/tmp}/whit-check-mac.lock"
    # The run that holds the lock writes its PID into the file.
    holder() {
        local pid
        pid=$(cat "$lock" 2>/dev/null) || true
        echo "check-mac.sh${pid:+ (PID $pid)}"
    }
    # Only the messages depend on this probe. The lock below decides the order.
    # Keep the file, as removing it would let a third run lock a new one.
    ticker=
    if ! lockf -k -s -t 0 "$lock" true; then
        echo "Waiting for $(holder) on this Mac to finish" >&2
        # Say so every minute until this run starts, or lockf ends without it.
        parent=$$
        (
            while sleep 60 && kill -0 "$parent" 2>/dev/null; do
                echo "Still waiting for $(holder) on this Mac" >&2
            done
        ) &
        ticker=$!
    fi
    CHECK_MAC_LOCKED=1 CHECK_MAC_LOCK="$lock" CHECK_MAC_TICKER="$ticker" \
        exec lockf -k "$lock" bash "$(basename "$0")" "$@"
fi
if [[ -n "${CHECK_MAC_LOCK:-}" ]]; then
    echo "$$" >"$CHECK_MAC_LOCK"
    [[ -z "${CHECK_MAC_TICKER:-}" ]] || kill "$CHECK_MAC_TICKER" 2>/dev/null || true
    unset CHECK_MAC_LOCK CHECK_MAC_TICKER
fi

need() {
    type -P "$1" >/dev/null || { echo "check-mac.sh $2 needs $1 on PATH" >&2; exit 1; }
}

# Start XcodeGen from its real path. Through a link, as in a Nix profile, it
# cannot find its setting presets and writes a project without a product name.
xcodegen() {
    "$(realpath "$(type -P xcodegen)")" "$@"
}

# The simulators that are running, by identifier.
booted() {
    xcrun simctl list devices booted | grep -oE '[0-9A-F]{8}(-[0-9A-F]{4}){3}-[0-9A-F]{12}' | sort
}

work=$(mktemp -d)
logs=$(mktemp -d)
keep_logs=
running=$(booted || true)
cleanup() {
    # Only the iPhone and cache that the stories check created.
    if [[ -x "$work/whit/bin/whit" ]]; then
        WHIT_STORIES_IOS_CACHE="$work/stories-ios" "$work/whit/bin/whit" stories clean --only ios \
            >>"$logs/cleanup.log" 2>&1 || true
    fi
    # Shut down the simulators the checks started and leave the others.
    for device in $(comm -13 <(echo "$running") <(booted || true)); do
        xcrun simctl shutdown "$device" >>"$logs/cleanup.log" 2>&1 || true
    done
    rm -rf "$work"
    [[ -n "$keep_logs" ]] || rm -rf "$logs"
}
trap cleanup EXIT

# Name the step on the terminal and in the log.
exec 3>&1
step() {
    [[ -n "$verbose" ]] || echo "  $1" >&3
    echo "== $1"
}

swift() {
    # This function is named after the check, so call the tool with command.
    step "Run the Swift package tests"
    command swift test
    step "Type-check and run the Swift generated for a standalone component"
    python3 tools/test_build.py
    step "Run the Catalog's Swift client three times"
    CHECK_RUNS=3 bash examples/catalog/check.sh swift
    step "Build the Stories example and its Swift package with Xcode"
    cargo test --locked -p whit-stories -- --ignored --nocapture xcode_
}

catalog() {
    need xcodegen catalog
    rustup target add aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios

    step "Build the catalog from a clean project"
    (cd examples/catalog/apps/ios && xcodegen generate)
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
    python3 examples/catalog/apps/ios/check-logbox.py "$work/debug/Build/Products/Debug-iphonesimulator"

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
    python3 examples/catalog/apps/ios/check-logbox.py "$products" --release --fatal-trials 20
}

macos() {
    need xcodegen macos
    (cd examples/catalog/apps/macos && xcodegen generate)
    step "Build a universal Release app for the Mac"
    bash examples/catalog/apps/macos/check.sh build "$work/macos"
    step "Use the Catalog in a Mac window. Leave the pointer and keyboard alone"
    bash examples/catalog/apps/macos/check.sh test "$work/macos"
}

canvas() {
    need xcodegen canvas
    rustup target add aarch64-apple-ios-sim
    step "Check Canvas composition and the list on an iPhone simulator"
    (cd examples/catalog/apps/ios && xcodegen generate)
    bash examples/catalog/apps/ios/check-canvas.sh
}

input-ios() {
    need xcodegen input-ios
    rustup target add aarch64-apple-ios-sim
    step "Convert Japanese text on an iPhone simulator of its own"
    (cd examples/catalog/apps/ios && xcodegen generate)
    bash examples/catalog/apps/ios/check-japanese.sh
}

input-android() {
    export ANDROID_HOME="${ANDROID_HOME:-$HOME/Library/Android/sdk}"
    rustup target add aarch64-linux-android
    step "Build the Catalog for an arm64 emulator"
    ./gradlew -p examples/catalog/apps/android -PwhitAbis=arm64-v8a :assembleDebug
    step "Convert Japanese text on an Android emulator of its own"
    bash examples/catalog/apps/android/check-emulator.sh check-japanese.py
}

restore() {
    need xcodegen restore
    # The Swift package tests run in the swift check and in the Check workflow.
    step "Run the RestoreLab UI tests on an iPhone"
    bash examples/restore/ios/test-ios.sh iphone
    step "Run the RestoreLab UI tests on an iPad"
    bash examples/restore/ios/test-ios.sh ipad
}

stories() {
    need adb stories
    need android stories
    step "Check iOS and Android together with the installed CLI"
    cargo install --locked --path cli --root "$work/whit"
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
        # A tall stage: drawing, crops and touches at other positions.
        WHIT_TEST_STAGE=240x400 WHIT_STORIES_SCREENS="$WHIT_STORIES_SCREENS/tall" \
            caffeinate -du whit stories doctor --smoke
        # An app with its own package and Gradle build, on the same iPhone.
        cd "$root/examples/stories"
        WHIT_STORIES_SCREENS="$WHIT_STORIES_SCREENS/example" \
            caffeinate -du whit stories doctor --smoke
        caffeinate -du whit stories doctor --smoke --only ios 2>&1 | tee "$work/example.log"
        grep -Fx '[ios] Reused the installed app' "$work/example.log"
    )
    smoke=$?
    set -e

    step "Check process and iPhone cleanup on macOS"
    cargo test --locked -p whit-stories
    return "$smoke"
}

for check in "${checks[@]}"; do
    if [[ -n "$verbose" ]]; then
        echo "==== $check"
        "$check"
        continue
    fi
    echo "$check"
    log="$logs/$check.log"
    started=$SECONDS
    set +e
    (
        set -e
        "$check"
    ) >"$log" 2>&1
    status=$?
    set -e
    if [[ $status -ne 0 ]]; then
        keep_logs=1
        echo "  FAILED after $((SECONDS - started)) s. The log ends with:"
        tail -n 30 "$log" | sed 's/^/    /'
        echo "  Full log: $log"
        exit "$status"
    fi
    echo "  passed in $((SECONDS - started)) s"
done
echo "check-mac.sh passed: ${checks[*]}"
