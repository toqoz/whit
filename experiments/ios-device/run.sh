#!/bin/bash
# Only use iPhones created by this launcher or the Stories owner.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
out=${1:-"$PWD/ios-observations"}
mkdir -p "$out"
out=$(cd "$out" && pwd)
cd "$here"
export DEVELOPER_DIR=${DEVELOPER_DIR:-$(xcode-select -p)}
tmp=$(mktemp -d)
udid=
runtimes_pid=
backend=${BACKEND:-native}
session=0
viewer=0
trial=
cached=0
fresh_session=0
driver_pid=
if [[ "$backend" == browser && "${TEST_BROWSER:-0}" == 0 && -n "${WHIT_VIEWER_ORIGIN:-}" ]]; then
    viewer=1
    WHIT_MODE=fast
    unset WHIT_TEST_STALE
    if [[ "${WHIT_STORIES_SMOKE:-0}" == 1 ]]; then
        case "${WHIT_STORIES_TRIAL:-}" in
            seed|warm|prepared|direct|hot|clone) trial=$WHIT_STORIES_TRIAL ;;
        esac
    fi
    if [[ -z "$trial" && -n "${WHIT_STORIES_IOS_POOL:-}" ]]; then cached=1; fi
fi
if [[ "$backend" == session ]]; then
    session=1
    backend=browser
    TEST_BROWSER=1
    WHIT_MODE=fast
    WHIT_RUNS=
    WHIT_WATCH=1
    unset WHIT_BASELINE WHIT_DEFLATE WHIT_VIEW WHIT_PUSH WHIT_TEST_STALE
fi
if [[ "$backend" == metal ]]; then
    backend=browser
    WHIT_MODE=metal
fi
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
bridge_pid=
pass=
stop_bridge() {
    if [[ -n "$bridge_pid" ]]; then
        # Closing the helper's stdin releases any active HID contact.
        kill "$bridge_pid" 2>/dev/null || true
        wait "$bridge_pid" 2>/dev/null || true
        bridge_pid=
        sleep .2
    fi
}
collect_traces() {
    local name
    for name in geometry.txt touches.csv guest.csv draw.csv; do
        if [[ -f "$docs/$name" ]]; then cp "$docs/$name" "$pass/"; fi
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
    if [[ -n "$driver_pid" ]]; then
        kill -TERM "$driver_pid" 2>/dev/null
        wait "$driver_pid"
    fi
    stop_bridge
    if [[ -n "$pass" ]]; then collect_traces; fi
    if [[ -n "$udid" && "$cached" == 1 ]]; then
        "${sim[@]}" shutdown "$udid" || code=1
        python3 ios_cache.py stopped "$out" "$udid" "${docs:-}" "$fresh_session" || code=1
    elif [[ -n "$udid" && -n "$trial" && "$trial" != clone ]]; then
        # The next reuse trial owns this exact installation. The outer
        # benchmark deletes the device even on interruption.
        if [[ "${WHIT_STORIES_KEEP_APP:-0}" == 1 && "$fresh_session" == 1 ]]; then
            removed=keep
        else
            "${sim[@]}" uninstall "$udid" dev.whit.probe.pad || removed=0
        fi
        if [[ "$removed" == keep && "${WHIT_STORIES_KEEP_BOOTED:-0}" == 1 ]]; then
            if ! "${sim[@]}" terminate "$udid" dev.whit.probe.pad ||
                ! python3 ios_pool.py running "$WHIT_STORIES_POOL" "$out" "$udid" keep "$docs"; then
                "${sim[@]}" shutdown "$udid"
                code=1
            fi
        else
            "${sim[@]}" shutdown "$udid" || code=1
            python3 ios_pool.py stopped "$WHIT_STORIES_POOL" "$out" "$udid" "$removed" "${docs:-}" || code=1
        fi
    elif [[ -n "$udid" ]]; then
        "${sim[@]}" shutdown "$udid" >/dev/null 2>&1
        if ! "${sim[@]}" delete "$udid"; then
            deleted=0
            echo "Could not delete the temporary iPhone $udid" >&2
            if ((code == 0)); then code=1; fi
        fi
        if ((viewer)) && [[ "${WHIT_STORIES_SMOKE:-0}" == 1 ]]; then
            python3 ios_tools.py cleanup "$out" "$udid" "$deleted" || code=1
        elif ((session)); then
            python3 lifetime.py "$out" "$udid" check || code=1
            cat "$out/cleanup.json"
            "$tmp/usage" 3 > "$out/after.json" || code=1
        fi
    fi
    rm -rf "$tmp"
    exit "$code"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
trap 'exit 129' HUP
if [[ "$backend" == serve-sim ]]; then
    mkdir "$tmp/devices"
    sim+=(--set "$tmp/devices")
elif [[ "$backend" != native && "$backend" != browser ]]; then
    echo "Unknown backend: $backend" >&2
    exit 1
fi
# Overlap two slow reads. Neither needs the other's result.
"${sim[@]}" list runtimes --json > "$tmp/runtimes.json" &
runtimes_pid=$!
xcode=$(xcodebuild -version)
echo "$xcode"
macos=$(sw_vers)
echo "$macos"
metal=0
web=0
if [[ "$backend" == browser ]]; then
    modes=("${WHIT_MODE:-fast}")
    if [[ "${TEST_BROWSER:-0}" == 1 && -n "${WHIT_RUNS:-}" ]]; then
        read -r -a modes <<< "$WHIT_RUNS"
    fi
    for mode in "${modes[@]}"; do
        case "$mode" in
            metal) metal=1 ;;
            plain)
                web=1
                if [[ "${WHIT_WATCH:-0}" != 1 || "${TEST_BROWSER:-0}" != 1 ]]; then
                    echo "plain needs WHIT_WATCH=1 and TEST_BROWSER=1" >&2
                    exit 1
                fi ;;
            web|baseline|fast|view|push|fast-zlib|view-zlib) web=1 ;;
            *) echo "Unknown mode: $mode" >&2; exit 1 ;;
        esac
    done
fi
bridge="$tmp/target/release/whit-ios-probe"
if ((web)); then
    if ((viewer)) && [[ -n "${WHIT_BRIDGE:-}" ]]; then
        bridge=$WHIT_BRIDGE
        [[ "$bridge" == /* && -x "$bridge" && -f "$bridge" ]] || { echo "Invalid WHIT_BRIDGE executable" >&2; exit 1; }
    else
        export CARGO_TARGET_DIR="$tmp/target"
        cargo build --locked --release --manifest-path bridge/Cargo.toml
    fi
    if [[ "${TEST_BROWSER:-0}" == 1 ]]; then
        npm install --prefix "$tmp" --no-save --no-audit --no-fund --ignore-scripts playwright-core@1.57.0
    fi
fi
app="$tmp/Pad.app"
host="$tmp/host"
fixture_flags=("-DPROBE_${backend//-/_}")
if ((session || viewer)); then fixture_flags+=(-DWHIT_SESSION); fi
if ((viewer)); then fixture_flags+=(-DWHIT_STORIES); fi
if ((viewer)) && [[ "${WHIT_STORIES_SMOKE:-0}" == 1 ]]; then
    fixture_flags+=(-DWHIT_STORIES_SMOKE)
    if [[ "${WHIT_TEST_REDRAW:-0}" == 1 ]]; then fixture_flags+=(-DWHIT_TEST_REDRAW); fi
fi
if ((session)); then
    [[ ! -e "$out/owned.json" && ! -e "$out/session.json" ]] || { echo "Use a fresh output directory"; exit 1; }
    xcrun --sdk macosx clang -O2 -Wall Usage.c -o "$tmp/usage"
fi
build_fixture() {
    local target frameworks
    target="$(uname -m)-apple-ios18.0-simulator"
    frameworks=(-framework UIKit -framework CoreGraphics -framework Foundation -framework QuartzCore)
    mkdir "$app"
    if ((viewer)); then
        # Fixture.m keeps main. Swift adds the SwiftUI stories and links both.
        xcrun --sdk iphonesimulator clang "${fixture_flags[@]}" -target "$target" \
            -fobjc-arc -O2 -c Fixture.m -o "$tmp/Fixture.o"
        xcrun --sdk iphonesimulator swiftc -target "$target" -O -parse-as-library -module-name WhitStoriesFixture \
            "${frameworks[@]}" Stories.swift "$tmp/Fixture.o" -o "$app/Pad"
    else
        xcrun --sdk iphonesimulator clang "${fixture_flags[@]}" -target "$target" \
            -fobjc-arc -O2 "${frameworks[@]}" Fixture.m -o "$app/Pad"
    fi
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
}
if ((!cached)) && [[ "$trial" != prepared && "$trial" != direct && "$trial" != hot ]]; then
    build_fixture
fi
if [[ "$backend" != serve-sim ]]; then
    flags=("-DPROBE_${backend//-/_}" -fobjc-arc -O2 -Wall -framework AppKit -framework Foundation)
    if ((viewer)) && [[ "${WHIT_STORIES_SMOKE:-0}" == 1 && "${WHIT_TEST_REDRAW:-0}" == 1 ]]; then
        flags+=(-DWHIT_TEST_REDRAW)
    fi
    if ((metal)); then
        flags+=(-DWHIT_PRESENTATION -framework QuartzCore -framework Metal)
    fi
    if [[ "${WHIT_WATCH:-0}" == 1 && "${TEST_BROWSER:-0}" == 1 ]]; then
        xcrun --sdk macosx clang -mmacosx-version-min=15.0 -fobjc-arc -O2 -Wall -framework AppKit -framework Foundation \
            -framework ScreenCaptureKit -framework CoreMedia -framework CoreVideo -framework CoreGraphics \
            Watch.m -o "$tmp/watch"
    fi
    flags+=(-framework IOSurface -framework CoreGraphics -framework CoreImage -framework CoreFoundation -lz)
    store=
    if ((cached)); then store=$WHIT_STORIES_IOS_POOL; elif [[ -n "$trial" ]]; then store=$WHIT_STORIES_POOL; fi
    if [[ -n "$store" ]]; then
        host=$(python3 ios_cache.py host "$store" "$xcode" "$macos" "${flags[@]}")
    else
        xcrun --sdk macosx clang "${flags[@]}" Host.m -o "$host"
    fi
    if [[ -n "$trial" ]]; then echo "Host ready"; fi
fi
wait "$runtimes_pid"
runtimes_pid=
selection=$(python3 ios_tools.py select < "$tmp/runtimes.json")
read -r device runtime <<< "$selection"
echo "Runtime: $runtime"
if ((session)); then "$tmp/usage" 3 > "$out/before.json"; fi
# Let simctl finish returning the owned UDID even on a group-wide stop.
if ((cached)); then
    sdk=$(xcrun --sdk iphonesimulator --show-sdk-version)
    udid=$(trap '' INT TERM HUP; python3 ios_cache.py acquire "$out" "$runtime" "$xcode" "$sdk" "${fixture_flags[@]}")
elif [[ -n "$trial" ]]; then
    if [[ "$trial" != hot ]]; then echo "Boot starting"; fi
    udid=$(trap '' INT TERM HUP; python3 ios_pool.py "$trial" "$WHIT_STORIES_POOL" "$runtime")
else
    udid=$(trap '' INT TERM HUP; "${sim[@]}" create "Whit Probe $$" "$device" "$runtime")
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
    local bundle
    data=$(prepare_app get_app_container "$udid" dev.whit.probe.pad data) || return 1
    bundle=$(prepare_app get_app_container "$udid" dev.whit.probe.pad app) || return 1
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
    docs=$(python3 ios_pool.py resume "$WHIT_STORIES_POOL" "$udid")
    echo "Fixture reused"
else
    if [[ "$trial" != prepared && "$trial" != hot ]]; then
        prepare_app install "$udid" "$app" >/dev/null
        if [[ -n "$trial" ]]; then echo "Fixture installed"; fi
    fi
    data=$(prepare_app get_app_container "$udid" dev.whit.probe.pad data)
    docs="$data/Documents"
    if [[ "$data" != /* || ! -d "$docs" ]]; then
        echo "No usable Documents directory for the installed Pad app" >&2
        exit 1
    fi
    if [[ -n "$trial" ]]; then echo "Fixture container located"; fi
    if [[ "$trial" == prepared || "$trial" == hot ]]; then
        docs=$(python3 ios_pool.py resume "$WHIT_STORIES_POOL" "$udid" "$docs")
        echo "Fixture reused"
    fi
fi
if [[ "$backend" != browser ]]; then
    "${sim[@]}" launch "$udid" dev.whit.probe.pad
fi
check_ui() {
    # The headless benchmark checks the entire host. The interactive viewer
    # owns only the new device and can coexist with other Simulator windows.
    if ((viewer)); then return 0; fi
    if pgrep -x Simulator >/dev/null || pgrep -x 'Device Hub|DeviceHub' >/dev/null; then
        echo "Simulator or Device Hub is running" >&2
        return 1
    fi
    echo "Simulator and Device Hub absent"
}
check_ui
start_bridge() {
    rm -f "$tmp/url"
    "$bridge" "$host" "$udid" "$docs/geometry.txt" > "$tmp/url" 2> "$pass/host.log" &
    bridge_pid=$!
    for i in {1..500}; do
        kill -0 "$bridge_pid" 2>/dev/null || break
        if [[ -s "$tmp/url" ]]; then return 0; fi
        sleep .02
    done
    echo "Bridge failed to start" >&2
    return 1
}
status=0
if ((session || viewer)); then mkfifo -m 600 "$docs/switch"; fi
if ((viewer)); then export WHIT_RESET_FIFO="$docs/switch"; fi
if ((session)); then
    launch=$("${sim[@]}" launch "$udid" dev.whit.probe.pad)
    guest=${launch##*: }
    echo "Session fixture $guest"
    for i in {1..1200}; do
        if [[ -s "$docs/geometry.txt" && -s "$docs/session.txt" ]]; then break; fi
        sleep .1
    done
    [[ -s "$docs/session.txt" ]] || { echo "No session fixture"; exit 1; }
    pass="$out"
    start_bridge
    node session.mjs "$tmp" "$out" "$udid" "$docs" "$guest" "$bridge_pid" "$$" &
    driver_pid=$!
    wait "$driver_pid" || status=$?
    driver_pid=
    check_ui
    exit "$status"
elif [[ "$backend" == serve-sim ]]; then
    npm install --prefix "$tmp" --no-save --no-audit --no-fund --ignore-scripts \
        serve-sim@0.1.50 ws@8.18.3 sharp@0.34.5
    (cd "$out" && node "$here/compare.mjs" "$tmp" "$udid") || status=$?
elif [[ "$backend" == browser ]]; then
    wait_geometry() {
        for i in {1..3000}; do
            if [[ -s "$docs/geometry.txt" ]]; then
                if [[ ( -n "$trial" || "$cached" == 1 ) && "$(cat "$docs/session.txt")" != "${launch##*: } 1 0" ]]; then
                    echo "Expected a fresh UIKit view in the launched process" >&2
                    return 1
                fi
                fresh_session=1
                return 0
            fi
            sleep .02
        done
        echo "Missing UIKit geometry" >&2
        return 1
    }
    check_display() {
        if [[ "${WHIT_WATCH:-0}" == 1 ]]; then
            python3 presentation.py --require-watch "$pass" || status=$?
        else
            python3 presentation.py "$pass" || status=$?
        fi
    }
    # Only a benchmark needs an extra warm-up launch.
    if [[ "${TEST_BROWSER:-0}" == 1 ]]; then
        "${sim[@]}" launch "$udid" dev.whit.probe.pad
        wait_geometry
        sleep 2
    fi
    index=0
    for mode in "${modes[@]}"; do
        index=$((index + 1))
        echo "Pass $index: $mode"
        if [[ "${TEST_BROWSER:-0}" == 1 ]]; then
            "${sim[@]}" terminate "$udid" dev.whit.probe.pad
            rm -f "$docs"/{guest.csv,draw.csv,geometry.txt,geometry.txt.rgba,geometry.txt.ready,touches.csv}
        fi
        pass="$out"
        if (( ${#modes[@]} > 1 )); then
            pass="$out/$index-$mode"
            mkdir "$pass"
        fi
        unset WHIT_BASELINE WHIT_VIEW WHIT_DEFLATE WHIT_PUSH
        if [[ "$mode" == *-zlib ]]; then export WHIT_DEFLATE=1; fi
        if [[ "$mode" == baseline ]]; then export WHIT_BASELINE=1; fi
        if [[ "$mode" == push ]]; then
            export WHIT_VIEW=1 WHIT_PUSH=1
            mkfifo -m 600 "$docs/geometry.txt.ready"
            "${sim[@]}" launch "$udid" dev.whit.probe.pad -whitView -whitPush
        elif [[ "$mode" == view || "$mode" == view-zlib ]]; then
            export WHIT_VIEW=1
            "${sim[@]}" launch "$udid" dev.whit.probe.pad -whitView
        elif [[ -n "$trial" || "$cached" == 1 ]]; then
            launch=$("${sim[@]}" launch "$udid" dev.whit.probe.pad)
            echo "Fixture launched"
        else
            "${sim[@]}" launch "$udid" dev.whit.probe.pad
        fi
        if [[ "${TEST_BROWSER:-0}" == 1 && ( -e "$pass/web.json" || -e "$pass/watch.csv" || -e "$pass/metal.csv" ) ]]; then
            echo "Use a fresh output directory for each run" >&2
            pass=
            exit 1
        fi
        if [[ "$mode" == metal ]]; then
            if wait_geometry; then
                (cd "$pass" && WHIT_METAL=1 TEST_BROWSER="${TEST_BROWSER:-0}" WHIT_GESTURE="$here/gesture.csv" \
                    "$host" "$udid" "$docs/geometry.txt") 2>&1 | tee "$pass/host.log" || status=$?
            else
                status=1
            fi
            collect_traces
            if [[ "${TEST_BROWSER:-0}" == 1 ]]; then check_display; fi
            check_ui
            pass=
            continue
        fi
        if wait_geometry && start_bridge; then
            if [[ "${TEST_BROWSER:-0}" != 1 ]]; then
                if ((!viewer)); then echo "Open this URL in one browser tab. Stop with Ctrl+C."; fi
                if [[ -s "$docs/stories.json" ]]; then echo "Stories $(<"$docs/stories.json")"; fi
                cat "$tmp/url"
                wait "$bridge_pid"
                exit
            fi
            script=browser-test.mjs
            if [[ "$mode" == web || "$mode" == plain ]]; then script=presentation.mjs; fi
            node "$script" "$tmp" "$pass" "$mode" 2>&1 | tee "$pass/browser.log" || status=$?
        else
            if ((viewer)); then exit 1; fi
            status=1
        fi
        collect_traces
        if [[ "${WHIT_COMPARE:-0}" != 0 && -s "$pass/browser.json" ]]; then
            node compare-input.mjs "$tmp" "$pass" 2>&1 | tee "$pass/input.log" || status=$?
        fi
        stop_bridge
        cat "$pass/host.log"
        if [[ "${WHIT_TEST_STALE:-0}" == 1 && "$mode" == fast* ]]; then
            grep -q 'Recovered first press by forced readback' "$pass/host.log" || status=1
        fi
        check_ui
        if [[ "$mode" == web || "$mode" == plain ]]; then
            check_display
            pass=
            continue
        fi
        python3 check-browser.py "$pass" || status=$?
        python3 latency.py "$pass" || status=$?
        python3 responsiveness.py "$pass" || status=$?
        pass=
    done
    exit "$status"
else
    (cd "$out" && "$host" "$udid") || status=$?
fi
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
