#!/bin/bash
set -euo pipefail
out=${1:-"$PWD/android-observations"}
mkdir -p "$out"
out=$(cd "$out" && pwd)
cd "$(dirname "$0")"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
trap 'exit 129' HUP
# In overlap trials the AVD owner starts the build and waits before install.
set -- ./gradlew :app:assembleDebug --no-daemon
if [[ ${WHIT_STORIES_SMOKE:-} == 1 && ${WHIT_STORIES_TRIAL:-} == prepared ]]; then
    # Restore the same clean snapshot and install the seed's exact APK.
    set --
elif [[ ${WHIT_STORIES_SMOKE:-} != 1 || ! ${WHIT_STORIES_TRIAL:-} =~ ^(parallel|seed|warm)$ ]]; then
    "$@"
    set --
fi
if [[ -z "${WHIT_BRIDGE:-}" ]]; then
    export CARGO_TARGET_DIR="$tmp/target"
    cargo build --locked --release --manifest-path ../ios-device/bridge/Cargo.toml
fi
if [[ "${TEST_BROWSER:-0}" == 1 ]]; then
    npm install --prefix "$tmp" --no-save --no-audit --no-fund --ignore-scripts playwright-core@1.57.0 pngjs@7.0.0
fi
python3 emulator.py "$out" "$@" -- python3 launch.py "$tmp"
if [[ "${WHIT_INTERRUPT_TEST:-0}" == 1 ]]; then
    python3 interrupt.py "$out/interrupt" "$tmp"
fi
