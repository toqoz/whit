#!/usr/bin/env bash
# Run checks on an Android 15 emulator of their own, made and deleted here.
# Takes the names of the check scripts. Run after :assembleDebug.
set -euo pipefail
cd "$(dirname "$0")"
sdk="${ANDROID_HOME:-$ANDROID_SDK_ROOT}"
case "$(uname -m)" in arm64|aarch64) abi=arm64-v8a ;; *) abi=x86_64 ;; esac
image="system-images;android-35;google_apis;$abi"
manager=$(find -L "$sdk/cmdline-tools" -path '*/bin/sdkmanager' -print -quit)
[[ -x "$manager" ]] || { echo "Install the Android SDK Command-line Tools in $sdk" >&2; exit 1; }
export PATH="$(dirname "$manager"):$sdk/platform-tools:$PATH"
if [[ -n "${CI:-}" ]]; then
  sdkmanager "emulator" "$image" >/dev/null
elif [[ ! -x "$sdk/emulator/emulator" || ! -d "$sdk/${image//;//}" ]]; then
  echo "Run: \"$manager\" platform-tools emulator \"$image\"" >&2
  exit 1
fi

work=$(mktemp -d)
export ANDROID_AVD_HOME="$work/avd"
mkdir -p "$ANDROID_AVD_HOME"
avdmanager --verbose create avd --name whit --package "$image" --device pixel_6 \
  --path "$ANDROID_AVD_HOME/whit.avd" <<< no
test -f "$ANDROID_AVD_HOME/whit.avd/config.ini"
# Some command-line tools put the AVD pointer in the user's config tree.
printf 'path=%s\ntarget=android-35\n' "$ANDROID_AVD_HOME/whit.avd" > "$ANDROID_AVD_HOME/whit.ini"
"$sdk/emulator/emulator" -list-avds | grep -Fx whit
if [[ -n "${CI:-}" && -e /dev/kvm ]]; then
  sudo chgrp "$(id -gn)" /dev/kvm
  sudo chmod g+rw /dev/kvm
fi

# A port of its own, so that adb and the checks leave other devices alone.
export ANDROID_SERIAL=emulator-5584
if adb devices | grep -q "^$ANDROID_SERIAL"; then
  echo "$ANDROID_SERIAL is already running" >&2
  exit 1
fi
# macOS has no timeout command.
limit() { perl -e 'alarm shift; exec @ARGV or die' "$@"; }
"$sdk/emulator/emulator" -avd whit -port 5584 -no-window -no-audio -no-boot-anim \
  -no-snapshot -gpu swiftshader > "$work/emulator.log" 2>&1 &
emulator_pid=$!
cleanup() {
  limit 10 adb emu kill || true
  for _ in {1..20}; do kill -0 "$emulator_pid" 2>/dev/null || break; sleep 0.5; done
  kill "$emulator_pid" 2>/dev/null || true
  rm -rf "$work"
}
trap cleanup EXIT
trap 'tail -60 "$work/emulator.log"; limit 10 adb logcat -d -b crash || true' ERR
deadline=$((SECONDS + 240))
until limit 8 adb shell getprop sys.boot_completed | grep -q 1; do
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
