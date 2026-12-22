# Whit Stories · iOS and Android

Run the same Position pad story in UIKit and Jetpack Compose. One local
page shows both live 320 × 192 controls. Drag on either side, move both
with two fingers on a touch screen, or reset one while keeping the other
in place. The scale control changes both displays together. Narrow windows
stack the previews. The crosshairs, marker and in-pad coordinates are the
actual pixels returned by each device. The footer reports viewer input.
See [the same gesture captured independently on each platform](android-stories.md#the-same-gesture-in-both-previews).

## Start

On an Apple silicon Mac, run both previews with a single command.

```sh
python3 experiments/stories.py
```

Android uses **apksim** by default. It runs the Compose fixture in a fresh
Android 17 (API 37) process alongside the iOS Simulator. Use `--emulator`
to run the Android 15 AVD instead. A startup failure stays visible on the
affected side. Stories never retries with a different Android runtime.

| Preview | Command |
| --- | --- |
| UIKit and Compose | `python3 experiments/stories.py` |
| Compose with apksim | `python3 experiments/stories.py --only android` |
| Compose with the emulator | `python3 experiments/stories.py --only android --emulator` |
| UIKit and the Android emulator | `python3 experiments/stories.py --emulator` |
| UIKit alone | `python3 experiments/stories.py --only ios` |
| Temporary iPhone | `python3 experiments/stories.py --only ios --fresh` |
| Delete the saved iPhone | `python3 experiments/stories.py clean --only ios` |

Open the printed private loopback URL in one Chromium tab. Each preview
becomes interactive on its first frame. Closing the tab allows reconnection.
Stop the launcher with Ctrl+C. Stories shuts down its iPhone and removes
the Android instance. Build caches and the shared ADB server have independent
lifetimes. Forced process termination can bypass cleanup.

### Stories

The row under the title lists the components both apps registered. Choosing
one remounts it in the running apps. Reset does the same for the current
story. The address keeps the choice across a reload. A story that only one
app registers is still usable there, and the other side says it is missing.

Add a story to [Stories.swift](ios-device/Stories.swift) and
[Stories.kt](android-device/app/src/main/java/dev/whit/stories/Stories.kt)
under the same ID, in lowercase words joined by hyphens.

```swift
Story("button", "Button") { ButtonStory() }
```

```kotlin
Story("button", "Button") { ButtonStory() }
```

Each story gets a 320 × 192 stage. The first ones are a button, a toggle and
a slider from SwiftUI and Material 3. Sizes, editable properties and
components from another package are not supported yet. Changing either file
rebuilds that app on the next launch. There is no live reload.

### iOS reuse

The first launch creates a dedicated iPhone and installs Pad. Later launches
boot that phone from shutdown, ask Simulator for the app and data directories
and start a fresh UIKit process. Look for `Fixture reused`. Changes to the
fixture sources, build script, flags, architecture, Xcode or SDK invalidate
the installation. A missing or changed app or data directory also triggers
a rebuild and install. The Mac host helper is compiled once and kept beside
the manifest until its sources, flags, Xcode or macOS change.

Stories checks the process ID and fresh mount, then waits for the centered
blue marker and four background corners before sending a frame. Shutdown
clears the contact traces, geometry, session file and reset pipe. No running
Simulator is needed between sessions.

The private directory `~/Library/Application Support/whit/stories/ios`
holds the device identity, manifest and lock. Set `WHIT_STORIES_IOS_CACHE`
to an absolute directory to isolate a checkout in its private
`whit-stories-ios` subdirectory. Only the recorded
UDID with its matching random name and runtime is eligible for reuse or
removal. After a lost creation reply, Stories can recover the UDID for
cleanup from a unique match on the pending random name, runtime and device
type. A runtime upgrade replaces the stopped phone. If another viewer
holds the lock or the phone is already running, use `--fresh` to create
a temporary iPhone without touching the cache. After a forced exit, shut
down the listed Stories iPhone before starting again or running `clean`.

### Setup

Use Python 3.9+ and stable Rust 1.85+. For UIKit, install Xcode with an
iOS 26 or 27 simulator runtime for iPhone 17. Select Xcode with
`DEVELOPER_DIR` if needed.

For Android, install JDK 17–25 and the Android SDK with
`platforms;android-36` and `build-tools;35.0.0`. Use the Android Studio
SDK location on macOS or set `ANDROID_HOME`. Stories accepts
`ANDROID_SDK_ROOT` as a fallback. If both are set they must resolve to
the same SDK for a build. Gradle gets one canonical path.

Install [Android CLI](https://developer.android.com/tools/agents/android-cli/download)
and put `android` on PATH. The launcher enables its experimental apksim
pack for the child process. The first launch can download the pack.
To prepare it ahead of time, especially before benchmarking, run

```sh
ANDROID_CLI_APKSIM=1 android --no-metrics apksim -- version
```

The default route automatically builds the debug APK with the included
Gradle 9.3.1 wrapper. Later launches skip Gradle when the source paths,
source contents, build files, wrapper and APK match the last successful
build. Removing the APK or its adjacent `.inputs` file forces a build
check. No ADB server, AVD, system image or VM acceleration is needed.
The explicit `--apksim` flag is still accepted.

This experiment targets Android CLI 1.1.17205650 on Apple silicon macOS
(with `lsof`) and x86_64 Linux (with EGL and GLES, including Mesa
llvmpipe). It depends on the apksim instance layout and the mapping of
abstract sockets to temporary files on macOS. The app session argument
is visible to local process inspection. Use it on a trusted development
machine. The fixture uses a 480 dpi profile, Compose layer capture and
explicit RGBA packing. It skips WebView.

### Android emulator

Use `--emulator` for Android 15, system services, Activity lifecycle
and PixelCopy checks. This route uses SwiftShader by default, runs Gradle
on each regular launch and works without Android CLI. Install an arm64
image on Apple silicon or replace `arm64-v8a` with `x86_64` on Linux
with KVM.

```sh
sdkmanager "platform-tools" "emulator" "platforms;android-36" "build-tools;35.0.0" "system-images;android-35;default;arm64-v8a"
```

See the [iOS](ios-stories.md), [Android](android-stories.md) and
[host graphics](android-capture.md) experiments for details.

## Doctor

```sh
python3 experiments/stories.py doctor
python3 experiments/stories.py doctor --only ios
python3 experiments/stories.py doctor --only android
python3 experiments/stories.py doctor --only android --emulator
```

The viewer runs the same checks before starting. Doctor reports setup
issues together with suggested fixes. It does not install packages, run
Gradle or start devices. For apksim it checks the host and command paths,
and checks the Android build tools only if the APK needs a build. Use
smoke to check that the pack and graphics stack work together.

Add `--smoke` to exercise a complete session. This requires Node.js 22+,
npm and Chrome or Chromium. Set CHROMIUM_PATH to the browser executable
if needed. The test installs pinned playwright-core in a temporary directory,
builds the fixtures and starts disposable devices. The instrumented iOS
build uses a temporary phone by default. Set `WHIT_STORIES_IOS_CACHE`
to a separate private directory to test reuse across smoke runs. First use
can also download build dependencies.

```sh
python3 experiments/stories.py doctor --smoke
python3 experiments/stories.py doctor --only android --smoke
```

The browser checks the first frame, presses, drags, releases and resets
using the rendered pixels. With both platforms it also tests simultaneous
touches. After shutdown, the launcher verifies removal of the temporary
iPhone (or shutdown and fixture cleanup for a saved iPhone), apksim
process and instance directory. With `--emulator` it
checks the emulator processes, ADB serial and AVD instead. Set
`WHIT_STORIES_SCREENS` to a dedicated directory to keep browser screenshots.

If the iOS crop stays unchanged for 250 ms after input, the host checks
the last touch recorded by the pad. It retries the latest move once only
if the drag is still active and UIKit is at a different point. Otherwise
it asks UIKit for one redraw. It never retries a press or release. The
smoke driver spaces iOS drag steps by 35 ms after checking each point.
This delay starts after the first press measurement and only affects the
test. On failure, check the recent UIKit events for a move (`M`) and draw
(`D`) at the expected point. A final `E` can be a release on disconnect.

Doctor exits nonzero if any requested platform fails, including a missing
cleanup confirmation. If only one platform passes preflight, the viewer
or smoke test can still run that side. Use `--only` when you want a result
for just one platform.

### Compare startup times

Run each platform separately on the same host. The command runs several
complete browser checks with fresh app processes. Omit
`--only` to run the two series in sequence.

```sh
python3 experiments/stories.py doctor --smoke --benchmark --only ios
python3 experiments/stories.py doctor --smoke --benchmark --only android
python3 experiments/stories.py doctor --smoke --benchmark --only android --emulator
```

- **iOS** creates one temporary iPhone (`seed`), then runs `warm`,
  `prepared`, `direct`, `direct`, `prepared`, `hot`, `hot`, `warm`.
  Both `warm` controls build and install Pad. The six trials in between
  keep that installation and skip the app build. `prepared` boots the
  phone and asks simctl for the data container. `direct` boots it and uses
  the recorded directory. `hot` keeps the phone booted, terminates Pad,
  looks up its container and launches a new process. All three verify
  directory identity and a fresh UIKit view. A missing app or changed
  directory fails the trial. A final `clone` boots a copy of the stopped
  phone with the fixture removed, then builds and installs it.
- **Android with apksim** starts three independent processes and private
  instances. The APK is checked before each timed trial. Compare the first
  press with the emulator's `prepared` trials on the same host.
- **Android with `--emulator`** compares a fresh AVD after Gradle (`cold`) with a fresh AVD
  booted alongside Gradle (`parallel`). A third boot (`seed`) saves a
  named snapshot before installation. Two `warm` trials load it alongside
  Gradle. Two more (`prepared`) install the same APK saved during `seed`
  with no Gradle invocation. These measure the case where the build output
  is already known to be current. A different kernel boot ID or an already
  installed fixture fails the check. To exclude first-build downloads, run
  `experiments/android-device/gradlew -p experiments/android-device :app:assembleDebug --no-daemon`
  once before comparing, as in CI.

Each `[startup]` JSON line reports seconds from the native launch script.
Doctor checks, Playwright setup, the shared Rust build and apksim APK
preparation precede this clock. It includes the iOS host check, its build in the
`seed` trial (`host` marks when it is ready) and each Gradle
invocation in the emulator trials.
`ready` marks bridge discovery, `frame` the centered blue marker, and
**`press` the first off-center mint marker after pressing in Chrome**.
Compare `press` within each platform on successful runs. The emulator
seed also pays for writing the snapshot. `boot` covers device selection
through bootstatus on iOS, simulator launch through discovery of the app
socket on apksim, or emulator launch through screen configuration on the
AVD. `built` marks Gradle completion for an emulator trial.

For iOS, `installed` marks completion of `simctl install`, `container`
marks the data directory lookup and `reused` marks a validated handoff.
An already booted device reports `hot` instead of boot timestamps.
Compare `launched - boot_end` across all three restart modes to see
whether the wait shifted to another command. The final line compares
mean time to first press for each mode on the same iPhone.

Reinstalling after a restart is slow because iOS rebuilds its app list
first. In the device's `mobile_installation.log` on iOS 27.2, `lsd` asks
for an enumeration of installed apps as `installd` starts. It took 16 to
18 seconds on an Apple silicon Mac, and an install requested meanwhile
finished only after it. Reusing the installed app avoids that wait. The
remaining five seconds in `simctl launch` after a restart are unexplained.

The benchmark removes the private devices and snapshot at the end, including
on a handled interrupt. It never reuses an existing developer device.
It leaves the regular viewer's iPhone untouched. A push with
`[stories-startup]` in the commit message on the experiment branch selects
the comparison in the Stories viewer workflow.

If CoreSimulator does not return a valid runtime or device type list
during preflight, Stories retries the failed read once. An empty list is
valid and immediately reports the missing target.
After an Xcode update, a CoreSimulator connection can drop even after
the device reports that it booted. The launcher retries `simctl install`
and `get_app_container` on exit 53 only, after one and two seconds, on
the same device. A persistent failure reports the command name.

## Connections

The [launcher](stories.py) builds the [Rust bridge](ios-device/bridge/main.rs)
once, prepares the apksim APK if needed, then starts both fixtures
in parallel. It serves the shared UI and
answers discovery requests on a random loopback port under an unguessable
session path. The apps list their stories before the page learns where to
connect. Each bridge checks the exact viewer Origin, its own Host
and its own random path. The page connects directly to each WebSocket.
No frames or pointer events pass through the launcher. Discovery ends
once both sides are live or unavailable.

Each [preview](ios-device/app.js) has independent contact state, input
sequence numbers, frame acknowledgements and a decoder. Release or loss
of capture ends only that contact. A reset remounts the selected native
control in its running process. iOS uses the existing app-container
[session FIFO](ios-session.md) and Android replaces the Compose key. The
browser keeps the same socket through the remount.

## Scope and checks

This experiment runs one fixture per platform, with one active pointer
per fixture. The viewer does not embed device windows. Saved comparisons,
Web storage and a general story registry are outside this first integration.
There is no new production CLI subcommand.

[Browser checks](stories-test.mjs) read rendered marker colors during
each drag, on release and after resetting. The paired case also compares
the untouched canvas before and after each operation, then drives two
overlapping touch contacts. At 1.5× in a stacked layout, the test holds a
drag on Android while delaying and then closing the iOS connection. It
checks that the Android pad and the row under the pointer stay in place.
Run the launcher tests without native SDKs with
`python3 -m unittest discover -s experiments -p 'test_stories*.py'`.

The [native jobs](../.github/workflows/stories.yml) exercise both controls
on one Apple silicon Mac. Separate jobs cover UIKit recovery, Linux
apksim and an Android 15 AVD. On `codex/android-stories` use
`[stories-both]` for just the paired run. In the `viewer-both` artifact,
`together.png` records both pressed markers during the overlapping drag.

The [input isolation job](../.github/workflows/viewer-pair.yml) runs both
real bridge processes together with [deterministic test frames](test_viewer_pair.py).
It checks the browser and both connections without either device.

### Verification on 2026-12-21

| Run | What it established |
| --- | --- |
| [Separate native jobs](https://github.com/toqoz/whit/actions/runs/50714948644) | UIKit and Compose each passed drag, release and reset at 320 and 480 CSS pixels, plus input in a narrow window. |
| [Two bridges in one browser](https://github.com/toqoz/whit/actions/runs/50716530534) | Overlapping touches and independent resets passed with test frames. At a window width of 720 px and 1.5× scale, connecting and disconnecting iOS during an Android drag no longer shifts the lower pad by 84 px. |
| [Compose lifecycle](https://github.com/toqoz/whit/actions/runs/50716530507) | Four runs matched 139 browser contacts each. The gesture continued after Activity recreation. |
| [Joint native run](https://github.com/toqoz/whit/actions/runs/50716530532) | On the hosted Intel Mac, UIKit delivered a frame. The Android 15 emulator missed its 600 s boot deadline. Its processes, ADB serial and temporary AVD were removed. The browser never reached the paired gesture. |

The [paired Apple silicon run](https://github.com/toqoz/whit/actions/runs/50808116810)
verified simultaneous touches in UIKit and Compose with apksim, independent
resets and a stable Android drag while the iOS stream reconnected.

### Check both live devices locally

To exercise both live devices on a Mac, start the viewer above, then
run the following in a second terminal at the repository root with
Chrome and Node 22+ installed. Paste the private URL at the prompt.
Keep other tabs for this session closed while the test is running.

```sh
tmp=$(mktemp -d)
npm install --prefix "$tmp" --no-save --no-audit --no-fund --ignore-scripts playwright-core@1.57.0
printf 'Viewer URL> '
read -r url
node experiments/stories-test.mjs "$tmp" "$tmp/screens" "$url" both
echo "$tmp/screens"
```
