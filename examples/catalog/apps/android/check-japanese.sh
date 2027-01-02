#!/usr/bin/env bash
# Build the Catalog and convert Japanese text on an Android emulator of its own.
set -euo pipefail
cd "$(dirname "$0")"

export ANDROID_HOME="${ANDROID_HOME:-$HOME/Library/Android/sdk}"
rustup target add aarch64-linux-android
../../../../gradlew -p . -PwhitAbis=arm64-v8a :assembleDebug
bash check-emulator.sh check-japanese.py
