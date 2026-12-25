#!/usr/bin/env bash
# Run after xcodegen generate, with the same Xcode as the build.
set -euo pipefail
cd "$(dirname "$0")"

device=$(xcrun simctl list devices available --json | python3 -c '
import json, re, sys

choices = []
for runtime, devices in json.load(sys.stdin)["devices"].items():
    match = re.search(r"\.iOS-([0-9-]+)$", runtime)
    if match:
        version = tuple(map(int, match[1].split("-")))
        for device in devices:
            if version >= (18,) and device["name"].startswith("iPhone"):
                choices.append((version, device["state"] == "Booted", device["udid"]))
if not choices:
    sys.exit("Install an iPhone simulator running iOS 18 or newer")
print(max(choices)[2])
')

xcodebuild -project Catalog.xcodeproj -scheme Catalog -configuration Debug \
    -destination "platform=iOS Simulator,id=$device" -parallel-testing-enabled NO \
    -only-testing:CanvasUITests/CanvasUITests -only-testing:CanvasUITests/DirectoryUITests test
