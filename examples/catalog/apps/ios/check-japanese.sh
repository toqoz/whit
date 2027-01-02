#!/usr/bin/env bash
# Convert Japanese text on a simulator of its own while another screen changes
# the note. It changes the keyboards, so it deletes the simulator afterwards.
set -euo pipefail
cd "$(dirname "$0")"

case "$(uname -m)" in arm64) target=aarch64-apple-ios-sim ;; *) target=x86_64-apple-ios ;; esac
rustup target add "$target"
bash ../../../../tools/xcodegen.sh generate

runtime=$(xcrun simctl list runtimes available --json | python3 -c '
import json, sys
found = [r for r in json.load(sys.stdin)["runtimes"] if r["platform"] == "iOS"]
found = [r for r in found if tuple(map(int, r["version"].split("."))) >= (18,)]
if not found:
    sys.exit("Install an iOS 18 or newer simulator runtime")
newest = max(found, key=lambda r: tuple(map(int, r["version"].split("."))))
phones = [d for d in newest["supportedDeviceTypes"] if d["name"].startswith("iPhone")]
print(newest["identifier"], phones[-1]["identifier"])
')
read -r runtime kind <<<"$runtime"
device=$(xcrun simctl create "Whit Japanese input" "$kind" "$runtime")
trap 'xcrun simctl delete "$device"' EXIT
xcrun simctl bootstatus "$device" -b
settings() { xcrun simctl spawn "$device" defaults write "$@"; }
settings -g AppleKeyboards -array 'ja_JP-Romaji@sw=QWERTY-Japanese;hw=Automatic'
settings -g AppleKeyboardsExpanded -int 1
settings com.apple.keyboard.preferences DidShowContinuousPathIntroduction -bool true
settings com.apple.Preferences DidShowContinuousPathIntroduction -bool true
# The keyboard list is read when the device starts.
xcrun simctl shutdown "$device"
xcrun simctl bootstatus "$device" -b

xcodebuild -project Catalog.xcodeproj -scheme Catalog -configuration Debug \
    -destination "platform=iOS Simulator,id=$device" -parallel-testing-enabled NO \
    ${WHIT_RESULTS:+-resultBundlePath "$WHIT_RESULTS"} \
    -only-testing:CanvasUITests/NoteFieldUITests test
