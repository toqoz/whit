# A live Jetpack Compose control in Whit Stories

This opt-in experiment shares the [iOS catalog](ios-stories.md), WebSocket,
decoder and pointer handling. It runs a single Compose position pad in a
debug fixture. The 320 × 192 dp component has the same logical bounds as
the UIKit control. No product app, Expo package or device streaming service
is required. This branch does not add a production CLI command.

For the latest measurements see the [paired PixelCopy and Compose layer
comparison](android-capture.md). The [browser storage probe](story-web.md)
tests how the viewer could remember comparisons between sessions. The
timings below are from the earlier single-path experiments.

## The same gesture in both previews

| [iOS 27.2 · UIKit](https://github.com/toqoz/whit/actions/runs/50639767940/job/156257103009) | [Android 15 · Jetpack Compose](https://github.com/toqoz/whit/actions/runs/50690747225/job/156417229583) |
| --- | --- |
| <img src="story-frames/uikit.png" width="320" alt="UIKit pad held at 0.160, 0.780"> | <img src="story-frames/compose.png" width="320" alt="Compose pad held at 0.160, 0.780"> |

These are independent 960 × 576 frames from the two test runs at the last
held waypoint of the 320 CSS pixel drag. They are unmodified PNG exports of
the streamed components. In both runs the 480 CSS pixel drag produced the
same PNG as the 320 CSS pixel drag on that platform. The [shared viewer](viewer.md)
now opens both platforms side by side. The standalone commands below
launch Android only.

## Run one session

Use Linux with KVM or an Apple silicon Mac with virtualization support.
Install JDK 17–25, Python 3, stable Rust and Android command-line tools.
The included wrapper downloads Gradle 9.3.1 on first use. Run
`experiments/android-device/gradlew --version` from the repository root
to check which JVM Gradle is using. The app still targets Java 17 bytecode.
Set ANDROID_HOME to the SDK directory. Install the image matching the host
with sdkmanager. On Apple silicon substitute arm64-v8a for x86_64.

```sh
sdkmanager "platform-tools" "emulator" "platforms;android-36" "system-images;android-35;default;x86_64"
out=$(mktemp -d)
bash experiments/android-device/run.sh "$out"
```

Open the printed private loopback URL in one Chromium tab. Drag the marker,
expand the preview and use Reset to replace the pad. Stop the command with
Ctrl+C. The [launcher](android-device/emulator.py) creates a temporary AVD,
checks its identity before changing screen settings and scopes all app
commands to its serial. It stops the owned process groups, removes the AVD
and records the checks in cleanup.json. No snapshots, background pool or
persistent helper are installed. The shared SDK adb server and build caches
are independent of the preview. Closing the tab alone leaves the session
ready for reconnection. A hard kill can bypass cleanup.

## How it works

1. [StoryActivity](android-device/app/src/main/java/dev/whit/stories/StoryActivity.kt)
   centers a ComposeView in an opaque magenta surround at 3× density. Each
   remount changes its Compose key. The app has no Internet permission.
2. [The launcher](android-device/launch.py) forwards a Unix socket
   through ADB to an abstract socket owned by a session ViewModel. The
   endpoint and view coordinates are published together after a focused
   frame commits. The authenticated connection, pad state and bounded
   input queue survive configuration changes. During a drag, the new view
   gets its own down event at the held position before queued moves resume.
   The debug fixture checks the session token before enabling frame delivery. The
   [bridge](ios-device/bridge/main.rs) serves the catalog on loopback after
   receiving the first complete frame.
3. The page sends normalized single-pointer events. The fixture uses a
   common down time and a fresh event time for each MotionEvent, then
   dispatches it through the Activity to the real
   [Compose pad](android-device/app/src/main/java/dev/whit/stories/PositionPad.kt).
   The right and bottom edges map to the last pixel inside the view.
   A lost browser capture ends the contact with a lift.
4. A pre-draw listener registers a frame commit callback. PixelCopy reads
   the 960 × 576 window rectangle after the frame has been submitted. One
   trailing check after input covers missed notifications. A worker compares
   two reusable bitmaps with Android's sameAs and encodes changed RGBA pixels
   into runs or a complete deflate frame. There is one copy in flight and at
   most one pending request. The Rust bridge keeps just
   the newest complete frame while waiting for the browser to acknowledge
   the previous canvas write.

The normal input path is app-local and the capture is window-local. Separate
popup windows, the IME, system gestures, multiple fingers and arbitrary apps
are outside this test. SwiftShader runs inside an emulator on hosted CI.
Expect different timings with a local GPU, other composables or different
pixel densities. The app and emulator remain alive while the command runs.

## Verify

Install Chrome and Node 22+ for the automated path. Test dependencies
are installed in a temporary directory.

```sh
out=$(mktemp -d)
TEST_BROWSER=1 WHIT_INTERRUPT_TEST=1 bash experiments/android-device/run.sh "$out"
python3 experiments/android-stories.py "$out" "$out/warm"
python3 experiments/story-motion.py "$out" "$out/warm"
```

- The automated launch forces Activity recreation after authentication
  before publishing the first frame. It must reuse the connection. This
  exercises the [startup disconnect](https://github.com/toqoz/whit/actions/runs/50705743100)
  that occurred when the Activity owned the socket. The first remount
  after the timing trials forces another replacement during a press.
  The test checks that the replacement gets the held touch and responds
  to the next move. The trace must show the old view's cancel and the
  replacement's restored down at the same coordinates with the same
  browser event ID, followed by a move and a release.
- The optional [interrupt test](android-device/interrupt.py) then boots
  a separate disposable AVD on the interactive path. It fetches the
  catalog after the first frame, sends SIGINT to the launcher and checks
  status 130, process group cleanup, removal from ADB and AVD deletion.
- [Chrome](ios-device/browser-test.mjs) checks the actual rendered marker
  color, position and input ID at both 320 and 480 CSS pixels. It checks
  the entire border and a 4-pixel grid for magenta leakage. It exercises
  out-of-bounds drags, lost capture, open-loop motion and a one-second
  burst. The driver compares every page input against Compose's contact
  log, including phase, order and position to within 1.1 physical pixels.
- [The second test](android-device/session.mjs) reconnects, drives a swipe
  through Android's input service, remounts and interacts ten times, and
  verifies the process ID. It reads the current screen coordinates of the
  same session before the swipe and again before capturing the reference.
  While the last drag is held, the test compares the canvas with an
  independent crop from Android screencap. This one
  screenshot stays outside the streaming path and timing trials. The test
  rejects a discrepancy over two RGB levels on 0.1% or more pixels.
- The primary latency is from the browser input handler to the matching
  canvas write. It includes the round trip but excludes physical display
  latency. Guest dispatch to PixelCopy completion is measured on Android's
  clock. Bridge and browser timestamps use separate clocks. The report
  never subtracts one clock from another.

On Linux the driver also measures the emulator process group over two
eight-second intervals with Chrome closed and the guest and bridge alive.
The second interval starts after an additional 30 seconds. The same
browser suite then runs on the same guest after a reset. The second pass
is warm with respect to Android, with a fresh Chrome process. CPU is
relative to one logical core. The end-of-window sum of resident sizes can
count shared pages more than once. Android's separate app PSS is inside
the emulator and must not be added to the host RSS.

## Measurements on hosted Linux x86_64

Chrome 159 and Android 15 ran on the same Ubuntu runner with KVM and
SwiftShader. Each timing column below reports p50 / p95 in milliseconds, using
nearest ranks for 32 individually paced moves and seven lifts per pass.
A pass covers both preview scales. The seven lifts include the stress test.
The first pass begins after boot and installation. It excludes both from
the input timings.

| Trial | Handler to canvas, move | Handler to canvas, lift | PixelCopy completion to encoded, lift |
| --- | ---: | ---: | ---: |
| [Google APIs, 1080 × 2400, TCP](https://github.com/toqoz/whit/actions/runs/50688673255) | 96.7 / 578.5 | 206.1 / 847.9 | 96.1 / 201.4 |
| [AOSP, 1008 × 1104, Unix socket](https://github.com/toqoz/whit/actions/runs/50689515919) | 22.3 / 24.8 | 62.3 / 87.0 | 42.1 / 47.5 |
| Same AOSP process, warm | 24.9 / 26.1 | 60.6 / 91.8 | 38.9 / 50.9 |
| [AOSP, native bitmap comparison](https://github.com/toqoz/whit/actions/runs/50690747225) | 32.2 / 44.5 | 31.7 / 76.7 | 1.4 / 2.3 |
| Same final process, warm | 32.3 / 37.2 | 33.0 / 78.5 | 1.4 / 5.3 |

The virtual display shrank while the component stayed at 960 × 576.
The switch to the AOSP image also moved frame callback registration
from draw to pre-draw and replaced the TCP forward with a Unix socket.
Different runners, background boot work and these simultaneous changes
make the result unsuitable for attributing an improvement to any one of
them. The first full-size trial still matched all 139 page inputs.

The [next trial](https://github.com/toqoz/whit/actions/runs/50690119414)
reported bounds but never delivered a recognized frame. It provides no
timings. The updated fixture waits for focus and frame commit before
publishing its endpoint, and the bridge now times out on a missing frame
before printing the URL. That change only covered setup. The subsequent
viewer work moved the authenticated socket into a retained ViewModel.
The view itself can still be replaced during configuration changes.
An in-flight touch is not replayed across a remount.

The first AOSP run matched 139/139 contacts on each pass. Its independent
Android gesture produced 31 moves. A held marker at (660, 180) matched
the OS compositor on every RGB channel of all 552,960 pixels. Ten
remounts of the same type took 26.5 / 37.4 ms from the reset click to the
new centered blue marker in canvas. The process stayed the same. After
a final reset, the connected page received zero new frames in three seconds.

The final build matched 137/137 and 139/139 page contacts with Compose,
with 29 more moves in a separate OS-driven swipe outside those totals. The held frame again matched all 552,960 RGB pixels. Ten
remounts took 41.7 / 50.0 ms and the idle page received zero new frames
in three seconds. View remounting does not test hot code replacement.

A lift changes the marker color and leaves most of the image untouched.
The original IntArray comparison could scan hundreds of thousands of
identical pixels before reaching the marker. Using two reusable bitmaps
and [Bitmap.sameAs](https://developer.android.com/reference/android/graphics/Bitmap#sameAs(android.graphics.Bitmap))
reduced the observed median between completed copy and encoded release
from about 40 ms to 1.4 ms. Paced moves were slower on the final runner.
In the warm pass, Android dispatch through PixelCopy alone took 28.0 ms
at p50, compared with 21.8 ms in the earlier warm pass. That interval
precedes the bitmap comparison. The final warm median from browser
packet reception through the canvas write was 0.6 ms.

### Sustained movement

For open-loop drags, the last input dispatched when PixelCopy starts can
be newer than the content. The ID records this latest dispatch. The following
counts use the marker visible in canvas before the lift. For each mint
marker, take the closest requested position in physical pixels, reject a
distance over two pixels and count just the first appearance per move.
Compute elapsed times against that position's browser input timestamp.
Only the displayed subset contributes timings. These are canvas writes,
not distinct display refreshes.

| Trial | Positions before lift, slower drag | p50 / p95 ms | Positions before lift, one-second burst | p50 / p95 ms |
| --- | ---: | ---: | ---: | ---: |
| Google APIs | 14/30 | 88.5 / 129.6 | 7/60 | 150.8 / 269.2 |
| AOSP | 30/30 | 19.7 / 31.6 | 35/60 | 55.6 / 73.4 |
| AOSP warm | 30/30 | 20.1 / 29.4 | 33/60 | 51.4 / 72.6 |
| Final | 30/30 | 25.6 / 32.0 | 26/58 | 69.6 / 102.4 |
| Final warm | 30/30 | 30.0 / 34.1 | 25/60 | 65.3 / 82.5 |

The burst driver scheduled 60 moves each time. On the first final pass
58 reached the page. On the last pass 60 reached both the browser and
Compose, but just 25 different intermediate positions reached the canvas
before release. Of these, 12 had a newer input ID than the one matching
the pixels. [The analyzer](story-motion.py) uses positions for this reason.
The two final burst releases reached the orange marker after 76.7 and
78.5 ms. A sustained 60 fps preview is still an open performance problem.

### Resource cost

| Trial | Emulator CPU, first → later | Host RSS, MiB | Guest app PSS, MiB |
| --- | ---: | ---: | ---: |
| Google APIs | 280% → unmeasured | 3572 | 38.6 |
| AOSP | 5.1% → 2.6% | 3412 → 3412 | 62.0 → 61.0 |
| Final | 10.9% → 5.6% | 3416 → 3416 | 61.6 → 60.7 |

The Google APIs sample began earlier in boot, immediately after the
browser tests, without the extra remount trial. It cannot establish
steady-state cost. On AOSP the emulator raised the requested 2048 MiB
to 2560 MiB. Boot alone took 21.5 s on the first AOSP run. The two
final boots took 28.4 and 28.7 s. Normal exit and a separate SIGINT test
both removed the owned process groups, ADB serial and temporary device.
Both observed startup failures also passed these cleanup checks. Keep one device per active session and avoid retaining it when
the command exits. These numbers are specific to the runner and do not
predict the cost of running both platforms together on a development Mac.
