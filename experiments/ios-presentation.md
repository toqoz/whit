# Comparing a foreground Chrome canvas with a Metal window

Both show the same 320 × 192 pt [UIKit pad](ios-device/LivePad.h) running in a
tiny app on an iPhone 17 Simulator. Both crop the composited 960 × 576 pixels.
The Simulator UI and Device Hub stay closed. No product app is launched.

See the [session experiment](ios-session.md) for view replacement, idle
resource costs and device teardown tests.

## Try the viewers

Use an Apple silicon Mac, a logged-in graphical session and Xcode with an iOS
26 or 27 iPhone runtime. Close Simulator and Device Hub first. Run from the
repository root. The helpers create and delete only their own temporary device.
Private CoreSimulator and SimulatorKit calls stay in this experiment.

```sh
BACKEND=metal bash experiments/ios-device/run.sh
```

Drag the dot in the window and close the window to exit. Metal-only use needs
neither Rust nor Node. The [viewer](ios-device/Metal.h) forwards mouse
contacts from an AppKit view. On the rendering queue it imports the shared
BGRA IOSurface as a texture, then blits the relevant rectangle to a
CAMetalLayer drawable. There is one GPU copy. The interactive viewer skips
the encoder, socket and CPU readback. It retains the source and increments
its use count through GPU completion. A seed change prompts a retry.

For [the catalog](ios-stories.md), install stable Rust and run the following.
Open the printed loopback URL and stop the server with Ctrl+C.

```sh
BACKEND=browser bash experiments/ios-device/run.sh
```

## Compare on a development Mac

Use macOS 15+, Chrome, Python 3 and Node 22+ in addition to the prerequisites
above. Keep both the display and the test windows awake and visible.
`WHIT_WATCH=1` opts into ScreenCaptureKit for just the dedicated window
identified by PID and title. It requires existing screen recording permission.
The [observer](ios-device/Watch.m) checks permission before opening a stream
and writes timestamp, marker color, location and area only. The Web driver
also saves its own viewport after the final lift. Use a new output directory.

```sh
out=$(mktemp -d)
BACKEND=browser TEST_BROWSER=1 WHIT_WATCH=1 WHIT_RUNS="plain metal metal plain web" \
  bash experiments/ios-device/run.sh "$out"
python3 experiments/ios-device/presentation.py --require-watch "$out"
```

Without capture permission, omit `WHIT_WATCH` and use `WHIT_RUNS="web metal"`.
This records only the path-specific diagnostics. The two APIs observe
different things, so there is no common window comparison in this case.

Each pass writes `presentation.json` alongside the guest traces and, with
capture enabled, `watch.csv`. The shared metric is `hid_window`. `web.json`
includes the Chrome event and frame timestamps. `metal.csv` includes GPU
and layer times, with ID 0 reserved for the initial blue drawable.

## What the numbers mean

- Every pass relaunches the fixture on the same warmed simulator. The
  [gesture](ios-device/gesture.csv) has 11 presses, 33 moves and 11 lifts.
  A long move separates adjacent positions. The lift at the same point changes
  the dot from mint to orange. The first full gesture is excluded from the
  warm distribution. The median uses the mean of the two middle values for
  even samples. p95 is nearest rank. This is a paced response test, with no
  estimate of sustained frame rate.
- The common interval starts immediately before the host injects the contact.
  It excludes upstream driver scheduling, browser input dispatch, the trip
  from the browser to the helper and physical mouse latency. The native test
  feeds synthetic NSEvents to the view's contact handler. Interactive mouse
  routing is separate. The [verifier](ios-device/presentation.py) checks
  phases and coordinates against both guest traces.
- The endpoint is the first matching frame's
  [WindowServer display time](https://developer.apple.com/documentation/screencapturekit/scstreamframeinfo/displaytime)
  from a single-window stream, converted from host ticks to milliseconds.
  Matching requires the correct color and position within 2 pt on each
  axis before the next input. Repeated frames are ignored. Missing matches
  are counted and fail a required capture. The observer can itself add
  overhead or miss a frame. A virtual display cannot establish panel scanout
  time or input-to-photon latency.
- `plain` opens the ordinary Web page in foreground Chrome. It records the
  host input ID and time from frame metadata. Only the independent observer
  confirms that the expected pixels reached the window.
- `web` also checks the live canvas after each write and inserts new visible
  text in the same JS task as a verified update. The [driver](ios-device/presentation.mjs)
  records Chrome Element Timing when available. This is a proxy from a
  neighboring text element. Chrome may round this timestamp on an ordinary
  page. Missing values stay null. Event-to-canvas and event-to-element
  both use the browser clock. The additional event-to-window estimate uses the clock
  bounds below.
- `metal` copies a single destination pixel to a shared buffer in the test
  blit. It joins GPU completion and [drawable presentation](https://developer.apple.com/documentation/metal/mtldrawable/presentedtime)
  by frame, checking the marker color and surface seed. A zero timestamp
  remains missing even if the GPU marker matches. Both viewers use the same
  window observer for the comparison.

## Estimating time from the Chrome event

The page's event timestamp includes browser input dispatch that the shared
HID start omits. To relate it to the window observer, assume a fixed offset
between the browser and host clocks during one short pass. Each packet
constrains the offset in both directions. The bridge receives after the page
handler starts, and the page receives after the bridge sends.

```
low  = max(bridge_sent - browser_received)
high = min(bridge_ingress - browser_handler_start)
event_window_low  = window_display - browser_event - high
event_window_high = window_display - browser_event - low
```

These are estimates subject to timestamp precision and the fixed-offset
assumption. The verifier omits them when the intersection is empty. The
common host-only comparison does not depend on that assumption.

## Results on hosted Macs

These jobs used an Apple Paravirtual device and a 1024 × 768 virtual
display at 1×. Chrome was foregrounded with a temporary profile. The
two runners had distinct Xcode, macOS and Chrome versions and different
loads. Compare the viewers within a job. Each row below covers 50 warm
events, including 30 moves. Latencies are in milliseconds. The first
column after the viewer is the first press on a fresh fixture. The
window columns start at HID injection. The last column starts at the
Chrome event and reports the interval for the warm median.

### [Initial pair](https://github.com/toqoz/whit/actions/runs/50681965399)

| iOS | Order | Viewer | First | Window p50 | Window p95 | Move p50 | UIKit p50 | Event to window |
| --- | ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 26.2 | 1 | Chrome | 583.1 | 48.9 | 105.1 | 47.4 | 1.5 | — |
| 26.2 | 2 | Metal | 328.6 | 30.4 | 84.4 | 25.8 | 2.0 | — |
| 26.2 | 3 | Chrome + instrumentation | 491.3 | 32.0 | 64.6 | 32.3 | 1.7 | 33.0–33.9 |
| 27.2 | 1 | Metal | 389.1 | 23.9 | 69.0 | 23.4 | 1.1 | — |
| 27.2 | 2 | Chrome | 335.0 | 33.0 | 79.2 | 32.4 | 1.6 | — |
| 27.2 | 3 | Chrome + instrumentation | 704.1 | 53.4 | 153.7 | 62.9 | 1.7 | 56.0–56.8 |

All six passes matched 55 of 55 events, including the first gesture.
In the instrumented Chrome passes, median event-to-canvas times were
17.7 and 29.8 ms. The adjacent text element reported 57.2 and 72.0 ms,
respectively. Neither measurement identifies when the moving dot
appeared in the window. The normal Chrome passes in this run did not
record the return timestamps needed for the offset estimate.

Metal reported zero for all 110 drawable presentation timestamps, yet
the observer matched all 110 window positions. This made the separate
window measurement essential. GPU completion alone would also give
an optimistic estimate. Median HID-to-GPU times were 17.9 and 17.7 ms
on iOS 26.2 and 27.2.

### [Reversed order within each job](https://github.com/toqoz/whit/actions/runs/50683031646)

The repeat retains the original order for the first pair and swaps it
for the second pair on the same Simulator. The instrumented Web pass
runs last. Each pass relaunches the fixture and the relevant viewer.

| iOS | Order | Viewer | First | Window p50 | Window p95 | Move p50 | UIKit p50 | Event to window |
| --- | ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 26.2 | 1 | Chrome | 695.3 | 27.3 | 95.6 | 29.0 | 1.7 | 28.2–29.0 |
| 26.2 | 2 | Metal | 52.3 | 16.0 | 27.9 | 14.8 | 0.9 | — |
| 26.2 | 3 | Metal | 91.2 | 30.1 | 54.4 | 31.5 | 2.1 | — |
| 26.2 | 4 | Chrome | 113.4 | 26.1 | 43.6 | 26.7 | 1.5 | 27.5–28.1 |
| 26.2 | 5 | Chrome + instrumentation | 273.9 | 26.1 | 42.8 | 27.7 | 1.1 | 27.5–28.2 |
| 27.2 | 1 | Metal | 468.3 | 44.1 | 141.2 | 44.1 | 1.7 | — |
| 27.2 | 2 | Chrome | 635.9 | 59.7 | 125.8 | 53.9 | 2.2 | 62.3–63.3 |
| 27.2 | 3 | Chrome | 164.6 | 39.9 | 62.9 | 40.1 | 1.4 | 40.7–41.5 |
| 27.2 | 4 | Metal | 58.8 | 29.1 | 84.9 | 28.9 | 1.0 | — |
| 27.2 | 5 | Chrome + instrumentation | 324.2 | 42.7 | 215.8 | 41.2 | 1.3 | 45.1–45.7 |

All ten passes matched 55 of 55 events, bringing the two runs to 880
window matches in 880 attempts. All 330 Metal contacts matched the GPU
marker. The virtual device returned zero for every corresponding drawable
timestamp. Both machines ran at display sync defaults. The Xcode 26.3
machine ran macOS 15.8.3 and Chrome 159.0.8154.59. The Xcode 27.1 machine
ran macOS 27.0.1 and Chrome 159.0.8154.108.

## Combined comparison

Each row pools the individual warm events from three passes, 150 in all
including 90 moves. This excludes the instrumented Chrome passes. Values
are median / p95 in ms. The two timing columns on the right split the
same interval at the UIKit handler. Percentiles do not add.

| iOS | Viewer | HID to window | Moves only | HID to UIKit | UIKit to window |
| --- | --- | ---: | ---: | ---: | ---: |
| 26.2 | Chrome | 30.1 / 96.0 | 32.3 / 95.6 | 1.5 / 7.8 | 28.3 / 93.1 |
| 26.2 | Metal | 22.9 / 63.4 | 20.8 / 54.4 | 1.5 / 13.0 | 20.4 / 51.0 |
| 27.2 | Chrome | 42.6 / 104.6 | 41.9 / 103.5 | 1.7 / 4.8 | 40.0 / 98.8 |
| 27.2 | Metal | 31.0 / 99.9 | 29.2 / 91.6 | 1.2 / 5.4 | 29.7 / 97.9 |

For the ordinary Chrome page in the repeat, the estimated median from
browser event timestamp to matching window was 27.9–28.5 ms on iOS 26.2
and 48.8–49.7 ms on iOS 27.2. These intervals reflect clock alignment
only, not uncertainty about future performance. They cover 100 warm
events per OS. The native scripted handler does not measure an equivalent
hardware pointer start.

Metal had a lower median in five of six adjacent pairs. The exception
was the reversed iOS 26.2 pair, with 30.1 ms for Metal and 26.1 ms for
Chrome. The iOS 27.2 repeat alone had a higher p95 on Metal than on
Chrome (112.0 versus 108.6 ms). There is no reliable tail win here.
The six pairs come from four virtual machines. Events within a gesture
are correlated. These are exploratory measurements.

The first press after relaunch varied from 113 to 695 ms for ordinary
Chrome and 52 to 468 ms for Metal. In the first iOS 27.2 Metal pass of
the repeat, 115.8 ms elapsed before the guest handler, another 315.4 ms
before the matching surface sample, and 37.0 ms from there to the window.
Even a free blit would leave most of that pause intact.

Keep Chrome as the shared catalog surface. The Metal path is useful as
an interactive reference and a possible Mac viewer. The next experiment
worth running on a development Mac is a persistent fixture that remounts
the pad between stories. Compare its first press to a fresh process on
the same machine with the same observer. This could isolate initialization
costs without firing a synthetic press on an arbitrary product control.
