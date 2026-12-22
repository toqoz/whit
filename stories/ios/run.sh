#!/bin/bash
# Build, boot and connect one iPhone for the viewer. Only use iPhones created
# by this launcher, the saved Stories device or a benchmark.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$1"
out=$(cd "$1" && pwd)
cd "$here"
: "${WHIT_VIEWER_ORIGIN:?Start the viewer with stories.py}" "${WHIT_BRIDGE:?}"
[[ "$WHIT_BRIDGE" == /* && -x "$WHIT_BRIDGE" && -f "$WHIT_BRIDGE" ]] || { echo "Invalid WHIT_BRIDGE executable" >&2; exit 1; }
export DEVELOPER_DIR=${DEVELOPER_DIR:-$(xcode-select -p)}
bundle_id=dev.whit.stories
smoke=${WHIT_STORIES_SMOKE:-0}
tmp=$(mktemp -d)
udid=
docs=
runtimes_pid=
bridge_pid=
fresh_session=0
# Keep the device: "cached" across sessions, a trial until its benchmark ends.
trial=
cached=0
if [[ "$smoke" == 1 ]]; then
    case "${WHIT_STORIES_TRIAL:-}" in
        seed|warm|prepared|direct|hot|clone) trial=$WHIT_STORIES_TRIAL ;;
    esac
fi
if [[ -z "$trial" && -n "${WHIT_STORIES_IOS_POOL:-}" ]]; then cached=1; fi
store=
if ((cached)); then store=$WHIT_STORIES_IOS_POOL; elif [[ -n "$trial" ]]; then store=$WHIT_STORIES_POOL; fi

sim=(xcrun simctl)
# During an Xcode upgrade the service can disconnect even after bootstatus
# has finished. Only repeat setup on our existing device, never create or launch.
prepare_app() {
    local result code delay=0
    while :; do
        if result=$("${sim[@]}" "$@"); then
            printf '%s\n' "$result"
            return 0
        else
            code=$?
        fi
        if ((code != 53 || delay >= 2)); then
            echo "simctl $1 failed (exit $code)" >&2
            return "$code"
        fi
        delay=$((delay + 1))
        echo "simctl $1 lost its connection (exit 53), retrying in ${delay}s" >&2
        sleep "$delay"
    done
}
cleanup() {
    local code=$?
    local deleted=1 removed=1
    trap - EXIT
    trap '' INT TERM HUP
    set +e
    if [[ -n "$runtimes_pid" ]]; then
        kill "$runtimes_pid" 2>/dev/null
        wait "$runtimes_pid" 2>/dev/null
    fi
    if [[ -n "$bridge_pid" ]]; then
        # Closing the helper's stdin releases any active HID contact.
        kill "$bridge_pid" 2>/dev/null
        wait "$bridge_pid" 2>/dev/null
        sleep .2
    fi
    if [[ -n "$docs" ]]; then
        for name in geometry.txt touches.csv guest.csv; do
            if [[ -f "$docs/$name" ]]; then cp "$docs/$name" "$out/"; fi
        done
    fi
    if [[ -n "$udid" && "$cached" == 1 ]]; then
        "${sim[@]}" shutdown "$udid" || code=1
        python3 ios_cache.py stopped "$out" "$udid" "$docs" "$fresh_session" || code=1
    elif [[ -n "$udid" && -n "$trial" && "$trial" != clone ]]; then
        # The next reuse trial owns this exact installation. The outer
        # benchmark deletes the device even on interruption.
        if [[ "${WHIT_STORIES_KEEP_APP:-0}" == 1 && "$fresh_session" == 1 ]]; then
            removed=keep
        else
            "${sim[@]}" uninstall "$udid" "$bundle_id" || removed=0
        fi
        if [[ "$removed" == keep && "${WHIT_STORIES_KEEP_BOOTED:-0}" == 1 ]]; then
            if ! "${sim[@]}" terminate "$udid" "$bundle_id" ||
                ! python3 ios_pool.py running "$store" "$out" "$udid" keep "$docs"; then
                "${sim[@]}" shutdown "$udid"
                code=1
            fi
        else
            "${sim[@]}" shutdown "$udid" || code=1
            python3 ios_pool.py stopped "$store" "$out" "$udid" "$removed" "$docs" || code=1
        fi
    elif [[ -n "$udid" ]]; then
        "${sim[@]}" shutdown "$udid" >/dev/null 2>&1
        if ! "${sim[@]}" delete "$udid"; then
            deleted=0
            echo "Could not delete the temporary iPhone $udid" >&2
            if ((code == 0)); then code=1; fi
        fi
        if [[ "$smoke" == 1 ]]; then
            python3 ios_tools.py cleanup "$out" "$udid" "$deleted" || code=1
        fi
    fi
    rm -rf "$tmp"
    exit "$code"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
trap 'exit 129' HUP

# Overlap two slow reads. Neither needs the other's result.
"${sim[@]}" list runtimes --json > "$tmp/runtimes.json" &
runtimes_pid=$!
xcode=$(xcodebuild -version)
echo "$xcode"
macos=$(sw_vers)
echo "$macos"

flags=()
if [[ "$smoke" == 1 ]]; then
    flags+=(-DWHIT_STORIES_SMOKE)
    if [[ "${WHIT_TEST_REDRAW:-0}" == 1 ]]; then flags+=(-DWHIT_TEST_REDRAW); fi
fi
app="$tmp/Pad.app"
build_fixture() {
    local target
    target="$(uname -m)-apple-ios18.0-simulator"
    mkdir "$app"
    # Fixture.m keeps main. Swift adds the SwiftUI stories and links both.
    xcrun --sdk iphonesimulator clang ${flags[@]+"${flags[@]}"} -target "$target" \
        -fobjc-arc -O2 -c Fixture.m -o "$tmp/Fixture.o"
    xcrun --sdk iphonesimulator swiftc -target "$target" -O -parse-as-library -module-name WhitStoriesFixture \
        -framework UIKit -framework CoreGraphics -framework Foundation -framework QuartzCore \
        Stories.swift "$tmp/Fixture.o" -o "$app/Pad"
    cat > "$app/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>$bundle_id</string>
<key>CFBundleName</key><string>Stories</string>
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
}
if ((!cached)) && [[ "$trial" != prepared && "$trial" != direct && "$trial" != hot ]]; then
    build_fixture
fi
host_flags=(-fobjc-arc -O2 -Wall -framework AppKit -framework Foundation -framework IOSurface
            -framework CoreGraphics -framework CoreFoundation -lz)
if [[ "$smoke" == 1 && "${WHIT_TEST_REDRAW:-0}" == 1 ]]; then host_flags+=(-DWHIT_TEST_REDRAW); fi
if [[ -n "$store" ]]; then
    host=$(python3 ios_cache.py host "$store" "$xcode" "$macos" "${host_flags[@]}")
else
    host="$tmp/host"
    xcrun --sdk macosx clang "${host_flags[@]}" Host.m -o "$host"
fi
if [[ -n "$trial" ]]; then echo "Host ready"; fi

wait "$runtimes_pid"
runtimes_pid=
selection=$(python3 ios_tools.py select < "$tmp/runtimes.json")
read -r device runtime <<< "$selection"
echo "Runtime: $runtime"
# Let simctl finish returning the owned UDID even on a group-wide stop.
if ((cached)); then
    sdk=$(xcrun --sdk iphonesimulator --show-sdk-version)
    udid=$(trap '' INT TERM HUP; python3 ios_cache.py acquire "$out" "$runtime" "$xcode" "$sdk" ${flags[@]+"${flags[@]}"})
elif [[ -n "$trial" ]]; then
    if [[ "$trial" != hot ]]; then echo "Boot starting"; fi
    udid=$(trap '' INT TERM HUP; python3 ios_pool.py "$trial" "$store" "$runtime")
else
    udid=$(trap '' INT TERM HUP; "${sim[@]}" create "Whit Stories $$" "$device" "$runtime")
fi
if [[ "$trial" == hot ]]; then
    echo "Fixture already booted"
else
    python3 - "${sim[@]}" bootstatus "$udid" -b <<'BOOT'
import subprocess, sys
subprocess.run(sys.argv[1:], check=True, timeout=420)
BOOT
    if [[ -n "$trial" ]]; then echo "Boot complete"; fi
fi
echo "Booted iPhone $udid"
check_cached_fixture() {
    local data bundle
    data=$(prepare_app get_app_container "$udid" "$bundle_id" data) || return 1
    bundle=$(prepare_app get_app_container "$udid" "$bundle_id" app) || return 1
    [[ "$data" == /* && "$bundle" == /* ]] || return 1
    docs="$data/Documents"
    python3 ios_cache.py verify "$out" "$udid" "$docs" "$bundle" "$1"
}
if ((cached)); then
    if [[ -f "$out/expected.json" ]] && check_cached_fixture reuse; then
        echo "Fixture reused"
    else
        build_fixture
        prepare_app install "$udid" "$app" >/dev/null
        check_cached_fixture install
        echo "Fixture installed"
    fi
elif [[ "$trial" == direct ]]; then
    # Leave launch as the first simctl call after bootstatus. This tests
    # whether the prior wait was specific to get_app_container.
    docs=$(python3 ios_pool.py resume "$store" "$udid")
    echo "Fixture reused"
else
    if [[ "$trial" != prepared && "$trial" != hot ]]; then
        prepare_app install "$udid" "$app" >/dev/null
        if [[ -n "$trial" ]]; then echo "Fixture installed"; fi
    fi
    data=$(prepare_app get_app_container "$udid" "$bundle_id" data)
    if [[ "$data" != /* || ! -d "$data/Documents" ]]; then
        echo "No usable Documents directory for the installed app" >&2
        exit 1
    fi
    docs="$data/Documents"
    if [[ -n "$trial" ]]; then echo "Fixture container located"; fi
    if [[ "$trial" == prepared || "$trial" == hot ]]; then
        docs=$(python3 ios_pool.py resume "$store" "$udid" "$docs")
        echo "Fixture reused"
    fi
fi

mkfifo -m 600 "$docs/switch"
export WHIT_RESET_FIFO="$docs/switch"
launch=$("${sim[@]}" launch "$udid" "$bundle_id")
echo "Fixture launched"
# Only accept the view of the process that this launch started.
for i in {1..3000}; do
    if [[ -s "$docs/geometry.txt" ]]; then break; fi
    sleep .02
done
[[ -s "$docs/geometry.txt" ]] || { echo "Missing UIKit geometry" >&2; exit 1; }
if [[ "$(cat "$docs/session.txt")" != "${launch##*: } 1 0" ]]; then
    echo "Expected a fresh UIKit view in the launched process" >&2
    exit 1
fi
fresh_session=1

"$WHIT_BRIDGE" "$host" "$udid" "$docs/geometry.txt" > "$tmp/url" 2> "$out/host.log" &
bridge_pid=$!
for i in {1..500}; do
    kill -0 "$bridge_pid" 2>/dev/null || break
    if [[ -s "$tmp/url" ]]; then break; fi
    sleep .02
done
[[ -s "$tmp/url" ]] || { echo "Bridge failed to start" >&2; exit 1; }
if [[ -s "$docs/stories.json" ]]; then echo "Stories $(<"$docs/stories.json")"; fi
cat "$tmp/url"
wait "$bridge_pid"
