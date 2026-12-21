# Whit Stories · iOS and Android

Run the same Position pad story in UIKit and Jetpack Compose. One local
page shows both live 320 × 192 controls. Drag on either side, move both
with two fingers on a touch screen, or reset one while keeping the other
in place. The scale control changes both displays together. Narrow windows
stack the previews. The crosshairs, marker and in-pad coordinates are the
actual pixels returned by each device. The footer reports viewer input.
See [the same gesture captured independently on each platform](android-stories.md#the-same-gesture-in-both-previews).

## Doctor

From the repository root, check both platforms or limit the checks to one.

```sh
python3 experiments/stories.py doctor
python3 experiments/stories.py doctor --only ios
python3 experiments/stories.py doctor --only android
```

The viewer runs the same checks before starting. Doctor shows successes,
all detected failures and suggested fixes. It does not run Gradle, install
packages, build the bridge, start ADB or create devices. It checks the
launcher JDK from JAVA_HOME or PATH, the bundled wrapper, Android SDK
packages for the selected CPU and API, emulator acceleration, and the
active Xcode, Simulator runtime and iPhone type. A separate Gradle daemon
JDK override takes effect during the build.

Add `--smoke` to exercise a complete session. This requires Node.js 22+,
npm and Chrome or Chromium. Set CHROMIUM_PATH to the browser executable
if needed. The test installs pinned playwright-core in a temporary directory,
builds the fixtures and starts disposable devices. First use can also
download build dependencies.

```sh
python3 experiments/stories.py doctor --smoke
python3 experiments/stories.py doctor --only android --smoke
```

The browser checks the first frame, presses, drags, releases and resets
using the rendered pixels. With both platforms it also tests simultaneous
touches. After shutdown, the launcher verifies removal of the temporary
iPhone and checks the emulator processes, ADB serial and AVD. Set
WHIT_STORIES_SCREENS to a dedicated directory to keep browser screenshots.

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
complete browser checks and stops each device between trials. Omit
`--only` to run the two series in sequence.

```sh
python3 experiments/stories.py doctor --smoke --benchmark --only ios
python3 experiments/stories.py doctor --smoke --benchmark --only android
```

- **iOS** creates one iPhone (`seed`), then boots it from shutdown six
  times in the order `warm`, `prepared`, `direct`, `direct`, `prepared`,
  `warm`. Both `warm` controls install the app. The middle four boots keep
  the first control's installation. `prepared` asks simctl for the app
  container again. `direct` uses the saved directory so the first simctl
  call after bootstatus is launch. Every trial builds and signs the fixture.
  The launcher verifies the device, directory identity and fresh UIKit
  view in the launched process. It clears probe files after shutdown.
  A missing app or a changed directory fails the trial. A final `clone`
  boots a copy of the stopped phone with the fixture removed, then installs it.
- **Android** compares a fresh AVD after Gradle (`cold`) with a fresh AVD
  booted alongside Gradle (`parallel`). A third boot (`seed`) saves a
  named snapshot before installation. Two `warm` trials load it alongside
  Gradle. Two more (`prepared`) install the same APK saved during `seed`
  with no Gradle invocation. These measure the case where the build output
  is already known to be current. A different kernel boot ID or an already
  installed fixture fails the check. To exclude first-build downloads, run
  `experiments/android-device/gradlew -p experiments/android-device :app:assembleDebug --no-daemon`
  once before comparing, as in CI.

Each `[startup]` JSON line reports seconds from the native launch script.
This includes native builds, installation and browser interaction. The
doctor checks, Playwright setup and shared Rust build precede this clock.
`ready` marks bridge discovery, `frame` the centered blue marker, and
**`press` the first off-center mint marker after pressing in Chrome**.
Compare `press` within each platform on successful runs. The seed on Android
also pays for writing the snapshot. `boot` covers device selection or
creation through bootstatus on iOS, and emulator launch through screen
configuration on Android. `built` marks Gradle completion in the same timeline.

For iOS, `installed` marks completion of `simctl install`, `container`
marks the data directory lookup and `reused` marks a validated handoff.
Compare `launched - boot_end` across all three restart modes to see
whether the wait shifted to another command. The final line compares
mean time to first press for each mode on the same iPhone.

The benchmark removes the private devices and snapshot at the end, including
on a handled interrupt. It never reuses an existing developer device.
Regular viewer and smoke runs still use disposable devices. A push with
`[stories-startup]` in the commit message on the experiment branch selects
the comparison in the Stories viewer workflow.

## Try the Android CLI simulator

The default Android preview still uses the Android 15 emulator. On an
Apple silicon Mac or x86_64 Linux host, `--apksim` runs the same prebuilt
Compose fixture headlessly in a fresh Android 17 (API 37) process. The
experiment targets [Android CLI](https://developer.android.com/tools/agents/android-cli/download)
1.1.17205650 with the apksim pack. Put `android` on PATH. macOS also
needs `lsof`. Linux needs EGL/GLES with a working GPU renderer (Mesa
llvmpipe works on the hosted runner).

Prepare the pack and build the trusted fixture from this branch once.
Rebuild after editing Android code. The launcher uses the debug APK on
disk and skips Gradle, ADB and AVD creation entirely.

```sh
ANDROID_CLI_APKSIM=1 android --no-metrics apksim -- version
experiments/android-device/gradlew -p experiments/android-device :app:assembleDebug
python3 experiments/stories.py doctor --apksim --only android
python3 experiments/stories.py --apksim
```

Add `--only android` to run just Compose. Omit `--apksim` to return
to the emulator. There is no automatic switch between renderers.
Doctor checks the host, command paths and APK without downloading the
pack. Use the existing browser smoke test to verify the runtime.

```sh
python3 experiments/stories.py doctor --apksim --smoke --only android --benchmark
```

Each of the three trials starts a new process and private instance.
The `press` time includes launch, discovery of the app socket and the
round trip to the browser. It excludes APK and bridge builds and driver
installation. Compare it with the emulator's `prepared` trials on the
same host. The first run may also initialize graphics caches.

This probe uses a 480 dpi profile, Compose layer capture and explicit RGBA
packing. It skips WebView, which the pad does not use. It depends on
experimental details of apksim, including its instance layout and the way
macOS maps an abstract Android socket to a temporary file. The fixture
session argument is visible to local process inspection. Use this only
on a trusted development machine. Keep using the emulator for Android 15,
system services, the device lifecycle and PixelCopy checks.

## Start

For both platforms on one Mac, install Xcode with an iOS 26 or 27 simulator
runtime for iPhone 17, Python 3.9+, stable Rust, JDK 17–25 and the Android SDK
command-line tools. The Android fixture uses its own Gradle wrapper. It
downloads Gradle 9.3.1 on first use and checks the distribution checksum.
Use an Apple silicon Mac with VM acceleration. Select Xcode with
DEVELOPER_DIR if needed. Use the usual Android Studio SDK location or set
ANDROID_HOME. Stories also accepts ANDROID_SDK_ROOT as a fallback. When
both are set they must resolve to the same directory, and only ANDROID_HOME
is passed to the build. Install the arm64 image and build tools with

```sh
sdkmanager "platform-tools" "emulator" "platforms;android-36" "build-tools;35.0.0" "system-images;android-35;default;arm64-v8a"
```

From the repository root run

```sh
python3 experiments/stories.py
```

Open the printed private loopback URL in one Chromium tab. Each preview
becomes interactive on its first frame. The terminal shows per-platform
startup logs. If one launcher fails, the other stays usable. Stop with
Ctrl+C to remove the temporary simulator and AVD. Closing the tab allows
reconnection and keeps the devices alive. Build caches and the shared ADB
server have independent lifetimes. Forced process termination can bypass
cleanup.

After an Xcode update, a CoreSimulator connection can drop even after
the device reports that it booted. The launcher retries `simctl install`
and `get_app_container` on exit 53 only, after one and two seconds, on
the same temporary device. A persistent failure reports the command name.

Use `--only ios` or `--only android` to run one side. Linux with KVM
can run the Android side with the x86_64 image. For detailed setup see
the [iOS](ios-stories.md) and [Android](android-stories.md) experiments.
Android uses PixelCopy and SwiftShader by default. The optional
[host graphics check](android-capture.md) is separate from viewer testing.

## Connections

The [launcher](stories.py) builds the [Rust bridge](ios-device/bridge/main.rs)
once and starts both fixtures in parallel. It serves the shared UI and
answers discovery requests on a random loopback port under an unguessable
session path. Each bridge checks the exact viewer Origin, its own Host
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

The [native jobs](../.github/workflows/stories.yml) run UIKit on a
macOS host and Compose on a Linux host independently on ordinary viewer
pushes. On `codex/android-stories`, include `[stories-both]` in the tip
commit message of a push matching the workflow paths to run both on
one Intel Mac instead. The Android emulator uses software graphics.
Check `startup.png` in the `viewer-both` artifact for the state of both
streams. The driver saves `together.png` only when it reaches the
overlapping drag and verifies both pressed markers.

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

Simultaneous interaction with both native devices still needs a run on
a Mac that can boot both. The normal Android startup budget remains 300 s.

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
