#!/bin/bash
# Build the Compose app and show it on a disposable Android Virtual Device.
set -euo pipefail
: "${WHIT_VIEWER_ORIGIN:?Start the viewer with stories.py}" "${WHIT_BRIDGE:?}"
mkdir -p "$1"
out=$(cd "$1" && pwd)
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
python3 emulator.py "$out" "$@" -- python3 launch.py "$tmp"
