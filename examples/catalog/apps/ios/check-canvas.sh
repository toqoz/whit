#!/usr/bin/env bash
# Run the UI tests of the Canvas and the list on an iPhone simulator.
#
# Usage: bash check-canvas.sh [SIMULATOR]
# tools/simulator.py explains the name. The simulator stays booted.
set -euo pipefail
cd "$(dirname "$0")"

device=$(python3 ../../../../tools/simulator.py iPhone 18 "$@")
rustup target add aarch64-apple-ios-sim
bash ../../../../tools/xcodegen.sh generate
xcrun simctl bootstatus "$device" -b

xcodebuild -project Catalog.xcodeproj -scheme Catalog -configuration Debug \
    -destination "platform=iOS Simulator,id=$device" -parallel-testing-enabled NO \
    -only-testing:CanvasUITests/CanvasUITests -only-testing:CanvasUITests/DirectoryUITests test
