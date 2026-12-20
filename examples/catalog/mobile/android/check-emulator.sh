#!/usr/bin/env bash
# One isolated Android 15 emulator per suite on the Linux CI runner.
set -euo pipefail
cd "$(dirname "$0")"
sdk="${ANDROID_HOME:-$ANDROID_SDK_ROOT}"
manager=$(find -L "$sdk/cmdline-tools" -path '*/bin/sdkmanager' -print -quit)
test -x "$manager"
export PATH="$(dirname "$manager"):$sdk/platform-tools:$PATH"
image="system-images;android-35;google_apis;x86_64"
sdkmanager "emulator" "$image" >/dev/null
export ANDROID_AVD_HOME="$RUNNER_TEMP/avd"
mkdir -p "$ANDROID_AVD_HOME"
avdmanager --verbose create avd --name whit --package "$image" --device pixel_6 \
  --path "$ANDROID_AVD_HOME/whit.avd" <<< no
test -f "$ANDROID_AVD_HOME/whit.avd/config.ini"
# Some command-line tools put the AVD pointer in the user's config tree.
printf 'path=%s\ntarget=android-35\n' "$ANDROID_AVD_HOME/whit.avd" > "$ANDROID_AVD_HOME/whit.ini"
"$sdk/emulator/emulator" -list-avds | grep -Fx whit
sudo chgrp "$(id -gn)" /dev/kvm
sudo chmod g+rw /dev/kvm
"$sdk/emulator/emulator" -avd whit -no-window -no-audio -no-boot-anim \
  -no-snapshot -gpu swiftshader > "$RUNNER_TEMP/emulator.log" 2>&1 &
emulator_pid=$!
trap 'timeout 10 adb emu kill || true' EXIT
trap 'tail -60 "$RUNNER_TEMP/emulator.log" && timeout 10 adb logcat -d -b crash || true' ERR
deadline=$((SECONDS + 240))
until timeout 8 adb shell getprop sys.boot_completed | grep -q 1; do
  kill -0 "$emulator_pid"
  test "$SECONDS" -lt "$deadline"
  sleep 2
done
adb shell input keyevent KEYCODE_WAKEUP
adb shell wm dismiss-keyguard
adb install build/outputs/apk/debug/*.apk
for check in "$@"; do
  python3 "$check"
done
