# A live UIKit control in the browser

This experiment displays one iOS position pad in a local web catalog. The
crosshairs, numeric readout and dot inside the pad are drawn by the iPhone
simulator. The page uses a canvas to display the incoming pixels. Its status,
input coordinates and frame counter are local.

## Try it

Use an Apple silicon Mac with Xcode selected, an iOS 26 or 27 iPhone 17 runtime,
Python 3 and stable Rust. Close Simulator and Device Hub before running the
command from the repository root. The interactive path uses no npm packages.

```sh
BACKEND=browser bash experiments/ios-device/run.sh
```

Open the printed loopback URL in one browser tab. First launch on a new
simulator can take several minutes. The toolbar button switches the
preview between 320 and 480 CSS pixels. Drag across the pad, move outside it,
then release. The marker changes from blue to mint while pressed and orange
after the lift. The marker stays 10 pt inside the control so its edges remain
visible. The contact itself can reach the edge.

Ctrl+C stops the local server and removes the temporary iPhone. Use only one
session and avoid sharing the session URL. The native host uses private Apple
interfaces, isolated from the fixture and the normal app build.

## Data path

1. [LivePad.h](ios-device/LivePad.h) reports its 320 × 192 pt bounds in screen
   pixels after layout. The surrounding view is magenta to expose crop leaks.
2. [Live.h](ios-device/Live.h) reads only the indicated rows and columns from
   the display surface, converts BGRA to RGBA and sends changed crops to a
   worker for lossless deflate compression. One frame at a time may be in
   flight. Input continues to arrive while the frame is written.
3. The [Rust bridge](ios-device/bridge/main.rs) serves the latest 960 × 576
   crop over loopback HTTP. It rejects unexpected dimensions. The browser
   waits for a newer sequence number and decompresses the payload through
   HTTP content decoding.
4. [app.js](ios-device/app.js) captures a single pointer and normalizes its
   coordinates against the displayed rectangle. The native host maps those
   fractions into the full screen, clamps to the last pixel of the pad, then
   sends a continuous contact through the [iOS host](ios-device/Host.m).
   Browser cancellation or lost capture sends a release. There is no synthetic
   UIKit cancellation. A later press clears a stale contact after a lost tab.

## Reproduce the measurements

The automated variant uses Chrome, Node 22+ and a temporary installation of
Playwright Core. Choose a fresh output directory.

```sh
BACKEND=browser TEST_BROWSER=1 bash experiments/ios-device/run.sh /tmp/whit-story
```

[Chrome](ios-device/browser-test.mjs) records a timestamp in the input handler.
For each of 16 individual moves at each scale, it waits for the green marker
at the expected coordinates. It records the first matching canvas write and
the next animation frame callback on the same browser clock. The primary
duration ends when `putImageData` returns. It includes the HTTP round trip,
simulator, capture and browser work. It does not measure physical display
latency. The extra callback duration includes pixel verification.

A separate 30-move drag proceeds without waiting for visual feedback. The
test also covers dragging beyond two edges and losing pointer capture.
[The verifier](ios-device/check-browser.py) checks actual UIKit phases and
coordinates independently. See `browser.json`, `touches.csv`, `geometry.txt`
and the screenshots in the output directory.

## Results on 20 December 2026

[Chrome 159 on GitHub-hosted Apple silicon](https://github.com/toqoz/whit/actions/runs/50629916146)
passed both configurations at [cc243bf](https://github.com/toqoz/whit/commit/cc243bfca6ba9e0d8769e4411d44e5e13b8cae39).
Each used a fresh portrait iPhone 17. The 1206 × 2622 frame yielded a 960 × 576
crop starting at pixel (123, 1023). No sampled magenta pixels appeared inside
the canvas. The saved traces show all 77 pointer inputs in UIKit, in order.
The largest difference between browser and guest coordinates was 0.48 pt or
less, including clamping at the bottom right. Both continuous drags showed 25
intermediate marker positions inside the measured segment before release.

| Xcode / iOS | Moves timed | Median to canvas | p95 to canvas | Median to next callback | Median body |
| --- | ---: | ---: | ---: | ---: | ---: |
| [26.3 / 26.2](https://github.com/toqoz/whit/actions/runs/50629916146/job/156226147000) | 32 | 133.2 ms | 240.5 ms | 175.0 ms | 21,487 B |
| [27.1 / 27.2](https://github.com/toqoz/whit/actions/runs/50629916146/job/156226147111) | 32 | 127.6 ms | 204.9 ms | 169.8 ms | 21,481 B |

The [uncompressed run](https://github.com/toqoz/whit/actions/runs/50629063874)
used 2,211,840 bytes per crop and measured 136.6 ms and 135.2 ms to canvas at
the median. Compression removed about 99% of the payload for this flat-color
component. The measurements come from separate machines and include the cost
of competing with the simulator and test driver. They do not establish a
latency improvement. A new run on a developer Mac should time each stage,
especially app presentation, surface availability, transfer and browser scheduling.
Only the automated test reads pixels back from the canvas.

## Boundaries

The controller is fixed in portrait for a single iPhone 17. A new component
or rotation would need a fresh geometry record and matching frames. This
probe has no support for keyboard input, popovers, multiple clients or
simultaneous stories. The [earlier headless probe](ios-device-results.md)
compares the native input path and serve-sim without a browser.
