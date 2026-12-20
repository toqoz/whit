#!/bin/bash
# Use a disposable iPhone. Never select, reset, or shut down a user's device.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
out=${1:-"$PWD/ios-observations"}
mkdir -p "$out"
out=$(cd "$out" && pwd)
cd "$here"
export DEVELOPER_DIR=${DEVELOPER_DIR:-$(xcode-select -p)}
xcodebuild -version
sw_vers
tmp=$(mktemp -d)
udid=
cleanup() {
    if [[ -n "$udid" ]]; then
        xcrun simctl shutdown "$udid" >/dev/null 2>&1 || true
        xcrun simctl delete "$udid"
    fi
    rm -rf "$tmp"
}
trap cleanup EXIT
app="$tmp/Pad.app"
mkdir "$app"
xcrun --sdk iphonesimulator clang -target "$(uname -m)-apple-ios18.0-simulator" \
    -fobjc-arc -O2 -framework UIKit -framework CoreGraphics -framework Foundation Fixture.m -o "$app/Pad"
cat > "$app/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>dev.whit.probe.pad</string>
<key>CFBundleName</key><string>Pad</string>
<key>CFBundleExecutable</key><string>Pad</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleVersion</key><string>1</string>
<key>CFBundleShortVersionString</key><string>1.0</string>
<key>MinimumOSVersion</key><string>18.0</string>
<key>UIDeviceFamily</key><array><integer>1</integer></array>
<key>UILaunchScreen</key><dict/>
<key>UIApplicationSceneManifest</key><dict>
  <key>UISceneConfigurations</key><dict>
    <key>UIWindowSceneSessionRoleApplication</key><array><dict>
      <key>UISceneConfigurationName</key><string>Main</string>
      <key>UISceneDelegateClassName</key><string>Scene</string>
    </dict></array>
  </dict>
</dict>
</dict></plist>
PLIST
codesign --force --sign - "$app"
xcrun --sdk macosx clang -fobjc-arc -O2 -Wall -framework AppKit -framework Foundation \
    -framework IOSurface -framework CoreGraphics -framework CoreImage Host.m -o "$tmp/host"
runtime=$(xcrun simctl list runtimes --json | python3 -c '
import json, re, sys
versions = [(tuple(map(int, x["version"].split("."))), x["identifier"])
            for x in json.load(sys.stdin)["runtimes"]
            if x["isAvailable"] and re.search(r"\.iOS-\d+(-\d+)*$", x["identifier"])]
print(max(versions)[1])')
echo "Runtime: $runtime"
udid=$(xcrun simctl create "Whit Probe $$" com.apple.CoreSimulator.SimDeviceType.iPhone-17 "$runtime")
python3 - "$udid" <<'BOOT'
import subprocess, sys
subprocess.run(["xcrun", "simctl", "bootstatus", sys.argv[1], "-b"], check=True, timeout=200)
BOOT
echo "Booted iPhone $udid"
xcrun simctl install "$udid" "$app"
data=$(xcrun simctl get_app_container "$udid" dev.whit.probe.pad data)
xcrun simctl launch "$udid" dev.whit.probe.pad
check_ui() {
    if pgrep -x Simulator >/dev/null || pgrep -x 'Device Hub' >/dev/null; then
        echo "Simulator or Device Hub is running" >&2
        return 1
    fi
    echo "Simulator and Device Hub absent"
}
check_ui
status=0
(cd "$out" && "$tmp/host" "$udid") || status=$?
check_ui
if [[ -f "$data/Documents/touches.csv" ]]; then
    cp "$data/Documents/touches.csv" "$out"
    head -3 "$out/touches.csv"
    tail -3 "$out/touches.csv"
else
    echo "No trace from UIKit" >&2
    exit 1
fi
if ((status)); then exit "$status"; fi
python3 verify.py "$out"
