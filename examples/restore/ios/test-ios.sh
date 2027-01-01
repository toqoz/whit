#!/usr/bin/env bash
# Run the RestoreLab UI tests. tools/simulator.py explains the name of the
# simulator, which stays booted.
set -euo pipefail
cd "$(dirname "$0")"

usage="Usage: bash test-ios.sh [iphone|ipad] [all|1|2] [SIMULATOR]"
case "${1:-iphone}" in
    iphone) family=iPhone ;;
    ipad) family=iPad ;;
    *) echo "$usage" >&2; exit 2 ;;
esac

# Shard 1 runs these tests and shard 2 runs every other test, so a new test
# lands in shard 2 without editing this list.
suite=RestoreLabUITests/RestoreLabUITests
shard1=(
    testDuplicateProductHasSeparateEditsAndPopForgetsOnlyTheTopEntry
    testPostEditedBeforeRegistrationKeepsItsDraftThroughRelaunch
    testSceneSessionWindowRestoresAfterTerminationInBackground
)
selection=()
case "${2:-all}" in
    all) ;;
    1) for test in "${shard1[@]}"; do selection+=("-only-testing:$suite/$test"); done ;;
    2) for test in "${shard1[@]}"; do selection+=("-skip-testing:$suite/$test"); done ;;
    *) echo "$usage" >&2; exit 2 ;;
esac

device=$(python3 ../../../tools/simulator.py "$family" 17 ${3:+"$3"})

# Boot while building so neither waits for the other, and so the first test
# does not absorb the boot time.
boot_log="$(mktemp)"
xcrun simctl bootstatus "$device" -b >"$boot_log" 2>&1 &
boot_pid=$!

bash ../../../tools/xcodegen.sh generate
project=(-project RestoreLab.xcodeproj -scheme RestoreLab)
# A generic destination keeps the build from waiting on the booting
# simulator, and building only the host architecture halves the work.
xcodebuild "${project[@]}" -destination 'generic/platform=iOS Simulator' \
    ARCHS="$(uname -m)" ONLY_ACTIVE_ARCH=NO build-for-testing

if ! wait "$boot_pid"; then
    cat "$boot_log" >&2
    exit 1
fi
set -- "${project[@]}" -destination "platform=iOS Simulator,id=$device" \
    -parallel-testing-enabled NO ${selection[@]+"${selection[@]}"}
if [[ -n "${RESULT_BUNDLE_PATH:-}" ]]; then
    set -- "$@" -resultBundlePath "$RESULT_BUNDLE_PATH"
fi
xcodebuild "$@" test-without-building
