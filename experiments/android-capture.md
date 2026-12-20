# Direct Compose capture versus PixelCopy

[The Android fixture](android-device/app/src/main/java/dev/whit/stories/StoryActivity.kt)
has two selectable paths. The default remains pixel. Both send the same
960 × 576 component to the same catalog, use the same touch path and
encode only changed frames. Both use a single readback in flight and
coalesce requests for a newer state.

- **pixel** registers a pre-draw callback, waits for window frame commit
  and reads the component rectangle with PixelCopy.
- **layer** records the Compose drawing commands with rememberGraphicsLayer
  and draws that layer in the window. It requests toImageBitmap on the
  main thread after drawing. On Android 15 the hardware result must become
  CPU-readable for the existing encoder. The worker makes that copy.
  There is no wait for an explicit window frame commit. This path still
  runs a real Activity, Android renderer and emulator.

The [setup and lifecycle instructions](android-stories.md) still apply.
For a manual test, run the following from the repo root.

```sh
WHIT_CAPTURE=layer bash experiments/android-device/run.sh
```

## Paired comparison

```sh
out=$(mktemp -d)
WHIT_COMPARE=1 TEST_BROWSER=1 bash experiments/android-device/run.sh "$out"
python3 experiments/android-stories.py "$out"/[1-4]-*
python3 experiments/story-motion.py "$out"/[1-4]-*
```

This installs one APK and reuses one AVD. It restarts the fixture between
passes in pixel, layer, layer, pixel order. Each pass tests both scales,
drag and release outside the component, loss of pointer capture, an
open-loop drag, a one-second burst and ten remounts. It also tests a
gesture from the Android input service and uses an independent screenshot
for an RGB comparison while the last contact is held.

The [first comparison](https://github.com/toqoz/whit/actions/runs/50692571746)
and [repeat](https://github.com/toqoz/whit/actions/runs/50693483248)
ran on separate Ubuntu runners with KVM, Android 15 and SwiftShader.
All eight passes matched 139 browser contacts apiece with the Compose
log. Each column pools two passes from one runner. Intervals are
nearest-rank p50 / p95 in milliseconds. The browser interval starts
in the input handler and ends at the matching canvas write. Physical
display latency is outside the test. Different phases use different
clocks. Only durations on the same clock are compared.

| Measurement | PixelCopy | Compose layer | PixelCopy repeat | Compose layer repeat |
| --- | ---: | ---: | ---: | ---: |
| Paced move, 64 per path | 35.6 / 46.3 | 50.8 / 58.9 | 31.9 / 42.7 | 49.4 / 52.9 |
| Android dispatch to readable pixels on paced moves | 22.6 / 32.2 | 44.9 / 52.4 | 27.3 / 29.7 | 45.1 / 48.0 |
| Readable pixels to encoded frame | 2.4 / 9.6 | 1.7 / 2.4 | 1.2 / 7.6 | 1.3 / 2.2 |
| Lift, 14 per path | 35.5 / 87.8 | 48.8 / 67.6 | 29.6 / 71.3 | 46.5 / 86.4 |
| Remount, 20 per path | 40.3 / 45.7 | 53.9 / 56.9 | 40.8 / 45.7 | 51.7 / 54.2 |
| Slower drag, visible moves before release | 60 / 60 | 58 / 60 | 60 / 60 | 59 / 60 |
| Burst, visible moves before release | 48 / 120 | 29 / 120 | 56 / 120 | 35 / 120 |
| Burst, delay for visible positions | 67.9 / 85.0 | 86.2 / 156.7 | 64.0 / 85.7 | 72.6 / 103.7 |

Keep PixelCopy as the default. For paced moves the layer added 15.2
and 17.5 ms at the median. The largest difference occurs before the
encoder receives CPU-readable pixels. Skipping one wait did not eliminate
rendering and readback. The p95 ordering for lifts reversed in the repeat.
The burst timings exclude missing positions. The [motion script](story-motion.py)
pairs positions with actual marker coordinates because a dispatch ID
can be ahead of the captured pixels. Even PixelCopy showed fewer than
half the requested positions at 60 moves per second across these trials.

For all four PixelCopy passes the held frame matched the independent
Android crop on all 552,960 pixels. In every layer pass 398 pixels
differed by up to two RGB levels. Each connected idle page received
zero extra frames in three seconds. During separate eight-second idle
samples the emulator process group still used 3,394–3,495 MiB of RSS
and 3.7–9.4% of one CPU. Both runs removed the AVD and owned processes.

An [earlier run](https://github.com/toqoz/whit/actions/runs/50692031989)
lost the first connection during startup. The launcher now dismisses the
keyguard before launch, waits for settled insets and retries only an
initial disconnect before advertising the URL. Neither Linux comparison
needed a retry. The retry never repeats a failed gesture.

## Host graphics

With Chrome, Node 22+ and the matching AOSP image installed, use this
command on a Mac that can run an accelerated Android emulator.

```sh
out=$(mktemp -d)
WHIT_GPU=host WHIT_COMPARE=1 TEST_BROWSER=1 bash experiments/android-device/run.sh "$out"
cat "$out/renderer.txt"
python3 experiments/android-stories.py "$out"/[1-4]-*
python3 experiments/story-motion.py "$out"/[1-4]-*
```

The [launcher](android-device/emulator.py) rejects missing or known
software GLES renderers in this mode. Check the host, emulator log and
SurfaceFlinger renderer together before attributing timings to a GPU.

The hosted Mac runs produced **no hardware timings**. On the virtual
M1, Metal listed an Apple Paravirtual device and the emulator passed
its acceleration check, but kern.hv_support was 0. The workflow skipped
boot. On virtual Intel, kern.hv_support was 1. In both tests the emulator
logged Apple Software Renderer and OpenGL ES 2.0 despite requesting
host graphics.

- [Android 15](https://github.com/toqoz/whit/actions/runs/50692032395)
  warned about the GLES 3.1 requirement and selected SwiftShader for
  Vulkan. Boot timed out after five minutes.
- [Android 14](https://github.com/toqoz/whit/actions/runs/50693482775)
  ran with WHIT_ANDROID_API=34 and Vulkan disabled. The kernel log
  recorded 36 signal 6 exits for SurfaceFlinger before the same timeout.

Both failed boots removed the owned emulator process group, ADB serial
and temporary AVD. The Linux comparison cannot predict the result on a
physical Apple silicon Mac.
