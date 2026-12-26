# Catalog apps

The apps use the same Rust session with 10,000 in-memory records. They start near ID 100500, fetch windows of 250 rows and shift within 15 rows of an edge. Search, open a row, rename it, or simulate synchronization with **Sync +10**. Relaunching resets the fixture. These are device samples, separate from the desktop checks.

On a subsequent launch the apps can display up to 40 cached IDs from the initial public fixture while the session opens. Labels are reconstructed from the IDs. Search strings and edited names stay out of this cache. The sample uses a single demo account. Applications with multiple accounts must scope the cache and the model to their session.

## Debug LogBox

Both apps install a [local panic reporter](../../../tracing/native.md#local-panic-details).
Debug also forwards the original report to LogBox.
Use a fresh launch to trigger a caught Rust panic. Tap the banner, expand
the backtrace, copy the report or clear it and keep using Catalog.

| Platform | Trigger the demo | Keep only the system log |
| --- | --- | --- |
| [Android](../../../tracing/android/) | `adb shell am start -S -n dev.whit.catalog/.MainActivity --ez logbox true` | Append `--ez logboxOff true` |
| [iOS and macOS](../../../tracing/swift/) | Add the Xcode launch argument `-whit-logbox-demo` | Add `-whit-logbox-off` |

LogBox starts at the first frame matching the panic location.
**Show earlier frames** reveals the calls before it. Copying always
includes the complete stack.

## Release panic logs

Release omits LogBox, its history and the demo launch controls. The
[Catalog hook](../src/diagnostics.rs) disables message capture before queuing
the report and skips the previous hook. Logcat and OSLog retain the source
location and image markers for [offline decoding](../../../cli/README.md#symbolize-a-panic).
Keep the matching Android symbols or Xcode archive with each build.

The mobile workflow sets `WHIT_CATALOG_CI_PANIC=1` **at build time** for
its Release test apps only. Those builds trigger one caught panic when
installing the hook. Both checks recover the panic line from the markers
and reject the test payload in the system log. Leave the variable unset
for ordinary builds.

The iOS job sets the Swift compilation condition `WHIT_CATALOG_CI_PANIC`
for the Release simulator fixture and launches it 20 times with
`WHIT_CATALOG_CI_FATAL=1`. The panic escapes to UniFFI and the generated
Swift `try!` ends the process. The job verifies that termination separately.

For each PID, the job compares location and component frame counts at
two points. The Swift sink increments a counter after `writePanicLine`
returns. A temporary shared memory mapping holds only the PID and counters.
After exit the job reads the public OSLog entries and tries to recover the
panic site from the markers with the matching dSYM. A process can die
between a log call and its counter update. The counts describe this run
and do not guarantee persistence or complete stacks. At least 12 of 20
exits must reach the sink with a location and component frames and leave
both the location and a decodable panic site in OSLog. This threshold
allows for scheduling delays. Missing instrumentation, a logged payload or
failure to recover the final caught control fails the check.

## Build

Run these commands in this directory. Both IDEs run [Whit Build](../../../cli)
from the repository on every build. Cargo checks for Rust changes. The CLI generates
bindings from the requested target and updates changed files only. Debug and release
builds use separate output directories.

### iOS

Use a Mac with Xcode 16 or later and XcodeGen. Install the device target and the
simulator targets you intend to build. This example uses iOS 18 or later.

```sh
rustup target add aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios
# Through a link, as in a Nix profile, XcodeGen cannot find its presets.
(cd ios && "$(realpath "$(which xcodegen)")" generate)
open ios/Catalog.xcodeproj
```

Select a simulator or configure a signing team for a physical device, then press
Run. The [build phase](apple/catalog.yml) runs `whit build xcode --locked` from the
component directory. The `WHIT_CARGO` build setting defaults to `cargo` on
PATH. If Xcode was launched from Finder or Dock and Cargo is not on PATH,
the phase also checks `${CARGO_HOME:-$HOME/.cargo}/bin/cargo`. For a custom
installation, set `WHIT_CARGO` to the absolute path of the desired Cargo
executable. Whit reads `PLATFORM_NAME`, `ARCHS` and `CONFIGURATION`
and writes to `$DERIVED_FILE_DIR/whit` unless `--out-dir` is set. Release uses
Cargo release mode. For custom configurations, pass `--release` when appropriate.
The project uses the local `WhitQuery` and `WhitRestore` Swift package
products; no adapter source files are copied. Register generated Swift
sources, headers, module map and linker flags in the [shared settings](apple/catalog.yml).
The sample disables script sandboxing for this target so Cargo can read the workspace and use its caches.
Rerun XcodeGen when the project specification or list of Swift sources changes.

For a simulator build from the command line after project generation:

```sh
xcodebuild -project ios/Catalog.xcodeproj -scheme Catalog -configuration Debug \
  -sdk iphonesimulator -destination 'generic/platform=iOS Simulator' \
  ARCHS="$(uname -m)" CODE_SIGNING_ALLOWED=NO build
```

### macOS

The [Mac app](macos) requires macOS 15 and has a project of its own. It shares
its [screens and build settings](apple) with the iOS app. Generate the project
and press Run.

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
(cd macos && "$(realpath "$(which xcodegen)")" generate)
open macos/Catalog.xcodeproj
```

The screens and launch arguments are those of iOS, except the Japanese input
test screen `-note`. The app is signed to run locally and uses the App Sandbox,
so its files stay in `~/Library/Containers/dev.whit.catalog`. A window starts
over after you close it, and after you quit if macOS is set to close windows
when quitting an application. From the repository root, the following check
builds a universal Release app and uses the screens with the Mac's own pointer
and keyboard.

```sh
bash check-mac.sh macos
```

### Android

Use JDK 17 or 21, Android SDK 36 and the NDK. Set
`ANDROID_NDK_HOME` to your NDK root or install the NDK selected by the Android
Gradle plugin. Open `android` in Android Studio and press Run after installing
the Rust targets. Gradle runs Whit Build without a separate preparation step.

```sh
rustup target add aarch64-linux-android x86_64-linux-android
../../../gradlew -p android :assembleDebug :core:assembleRelease
```

For a single ABI, add `-PwhitAbis=arm64-v8a` or `-PwhitAbis=x86_64`. The app
depends on [the core module](android/core/build.gradle.kts). Its release AAR
in `android/core/build/outputs/aar/core-release.aar` contains the matching native
libraries, compiled Kotlin bindings, Query models, Query adapters and manual
comparison. The application compiles Restore from the same checkout. Both
compile the adapter sources directly using their Kotlin and Compose toolchain;
no source copying or unpublished adapter dependency is required. Consumers
of the raw AAR must supply the module's declared external dependencies,
including the JNA Android AAR. The debug APK is for functional checks.
Profile an optimized build signed locally.

## Try ordered canvas layers

Launch with the Xcode scheme argument `-canvas` or the Android intent extra:

```sh
adb shell am start -S -n dev.whit.catalog/.MainActivity --ez canvas true
```

Prism opens without a catalog session. Tap the gem through the gold stripe
to turn it, drag horizontally to choose one of twelve angles, or use the
panel's accessibility actions. **Reset** starts a new scope and clears the
editor. The normal launch still shows the catalog.

| Stripe | Layers from back to front |
| --- | --- |
| In front | Canvas (background), panel, Canvas (stripe), answer field |
| Behind | Canvas (background and stripe), panel, answer field |

[Whit Canvas](../../../canvas) aligns edges to pixels, combines consecutive draws and
gives each native slot a stable identity within its scope. The panel and
editor keep their reading order across both layouts. [SwiftUI](apple/CanvasDemo.swift)
and [Compose](android/src/main/java/dev/whit/catalog/CanvasDemo.kt) use the same
ordered frame. A decoration has no input handler or accessibility stop.

Both examples share the Rust presenter and [SwiftUI](../../../canvas/swift)
and [Compose](../../../canvas/kotlin) hosts. The hosts measure, acknowledge
each applied revision and reconnect after detachment. The presenter returns
any deferred change with the acknowledgement. While rotating, hold the gem
and drag it a short distance. A turn displayed between touch-down and drag
recognition should remain the starting pose. Moving the divider should
never change the initial finger offset.

The [gem](../src/canvas/prism.rs) is an example of app-owned slot content.
Rust projects the 3D vertices and shades the visible faces. An MTKView
(or a Canvas fallback without Metal) and an AndroidEmbeddedExternalSurface
paint the triangles. The native clock drives a 320 ms turn. The host requests
no animation ticks while idle. Typing does not call Rust. Independent renderers
can present at different times. The sample keeps UI state for one mounted
screen and does not persist it across activity recreation or process death.

### Check the composition

The [host checks](../README.md#run-the-contract-checks) exercise both layouts
and deferred input through UniFFI. For the UI tests, run the following from this
directory on the respective platform after generating the Xcode project or
installing the debug APK on a dedicated API 35 emulator.

```sh
bash ../../../check-mac.sh canvas
python3 android/check-canvas.py
```

These checks sample pixels on the panel, tap through the foreground and
verify that switching layers keeps the typed text and resetting clears it.
Also check the following on a device.

1. Tap both ends of the stripe outside the panel. The count should stay put.
   Flick the prism back and forth, interrupt a drag by scrolling, and tap
   again before a turn finishes. Check for missed taps and trailing motion.
2. Tap **Switch in 5 seconds** and start Japanese text composition. Check focus,
   selection and marked text across the switch in each direction. Reset the
   screen while editing and check that the keyboard closes.
3. With VoiceOver or TalkBack, visit the panel and field in order, adjust to
   each angle, and check that the decoration adds no stop. With reduced motion
   enabled, check that a tap changes the pose immediately.

### Try two movable editors

Use the Xcode argument `-fields` or the following intent extra.

```sh
adb shell am start -S -n dev.whit.catalog/.MainActivity --ez fields true
```

Both fields use the same native control. Enter different values in A and B.
While A has focus, tap **Swap** and keep typing without tapping A again.
The draft should follow A to its new position. Hide A and show it again.
Only A should be empty. Drag the divider and keep your finger still.
The knob should stay at the new position. Reset starts a new scope.

The UI tests check these interactions on both platforms. For Japanese input,
schedule the swap, start conversion and verify the marked range after the
fields move. Verify reading order A, divider, B with VoiceOver and TalkBack.
The IDE previews have a fixed 360 by 240 point or dp stage at 2x. The
host checks compare both fixtures to complete Rust frames. The previews
do not construct a live screen, though building the project still generates
and links the native bindings.

### Compare slot layouts

Run `python3 android/check-timing.py` on the dedicated debug emulator.
The timing screen alternates two preloaded frames at 720 by 480 pixels.
Each contains 256 rectangles. Compare 0, 1, 16, 64 and 256 native boxes
after the draw list and interleaved with it. The script collects 100 Compose
clock intervals per layout after 12 warmup intervals. Logs report the
median, p95 and p99 in microseconds. These include emulator scheduling
and exclude Rust and FFI calls in the measured loop. They cannot establish
frame deadlines or GPU performance on a physical device.

## Try Android restoration

The optional Android example uses [Whit Restore](../../../restore/kotlin)
with an ordinary Compose dialog. Launch a fresh task with the opt-in flag.

```sh
adb shell am start -S -n dev.whit.catalog/.MainActivity --ez restore true
```

Open an original product and edit its name without submitting. Press Home,
then run `adb shell am kill dev.whit.catalog`. Return via Recents. The saved
dialog can reopen once the Rust session connects, even when the list has not
loaded the product yet. Dismiss it and open it again to start a fresh edit.
Use sample text only. This mode saves the visit and the name using Android
saved instance state. A force stop or removing the task can clear that state.
Rows created by **Sync +10** disappear when the fixture resets.

Tap **New post**, type a message and repeat the same Home, kill and return
sequence. The unsent text should reappear. **Send & new** simulates a
successful send and opens a blank post in place. **Discard** closes the
editor. Opening **New post** again should also start empty. The demo sends
nothing over the network.

## Compare the list drivers

The default launch uses the generated directory query. Relaunch with the Xcode scheme argument `-manual` or an Android intent extra to compare the direct UniFFI implementation.

On Apple platforms, `-tall` makes every third row taller.

```sh
adb shell am start -S -n dev.whit.catalog/.MainActivity --ez manual true
```

The [Swift](../swift/ManualDirectory.swift) and [Kotlin](../kotlin/ManualDirectory.kt) baselines own their pagination and refresh decisions. They use the same native list, detail query, write commands and bounded Rust reader. Only the list path changes. Both implementations are linked in the sample, so compare binary size in separate builds if that matters.

## Device checklist

- On first display, scroll until a row is partly clipped. Record its ID and offset, sync ten rows, and compare both values after settling. Repeat while scrolling and at the head.
- Open a row and rename it. Verify the new label in the list. Search for the new name and clear the filter. Rapidly alternate filters and check for stale rows.
- Scroll forward and back through 10,000 rows. Repeat after backgrounding the app. Check observer counts after disposal and record the change in edge waits.
- Use Instruments or Perfetto to record cold launch, input-to-display, p95 and p99 frame durations, memory high-water mark and time spent crossing the native boundary. Use the same device and fixture across runs. Record device, OS and build profile.

The [host comparison](../README.md) compares direct and generated calls without a UI. It cannot measure layout, animation, device memory or binary size deltas between complete applications.
