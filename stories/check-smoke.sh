#!/usr/bin/env bash
# Check iOS and Android together on a Mac with the installed CLI. Stories makes
# an iPhone simulator of its own, which this deletes at the end.
set -euo pipefail
cd "$(dirname "$0")/.."
root=$PWD

for tool in adb android; do
    type -P "$tool" >/dev/null || { echo "check-smoke.sh needs $tool on PATH" >&2; exit 1; }
done

work=$(mktemp -d)
cleanup() {
    # Only the iPhone and cache that this check created.
    if [[ -x "$work/whit/bin/whit" ]]; then
        WHIT_STORIES_IOS_CACHE="$work/stories-ios" "$work/whit/bin/whit" stories clean --only ios || true
    fi
    rm -rf "$work"
}
trap cleanup EXIT

cargo install --locked --path cli --root "$work/whit"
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
