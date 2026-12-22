# From a pointer event to the iOS story

The [first latency probe](ios-latency.md) timed the interval from entry into
the pointer handler to a matching canvas write. It timed only individual
moves. That leaves out the browser's delivery delay and the cost of pressing
and releasing a component. This experiment measures all three phases.

## What changed

1. Use [pointerrawupdate](https://www.w3.org/TR/pointerevents3/#the-pointerrawupdate-event)
   for motion where supported in a secure context. Fall back to `pointermove`.
   Subscribe to one path so an older aligned move cannot follow a newer raw
   sample. Down, capture loss and release retain their ordinary semantics.
2. Send the input first. Update the local coordinate and phase labels when
   the native frame arrives. If the preview does not change, flush the
   readout after 120 ms. This timer never holds back a touch or a frame.
3. Keep the WebSocket decoder on the page by default. A separate Worker can
   write an OffscreenCanvas sooner, but the page can still be waiting for
   the new image. The Worker option remains available as a diagnostic.
4. Keep system-composited capture as the general path. A new `WHIT_MODE=push`
   variant publishes the UIKit layer to shared memory and signals completion
   through a nonblocking FIFO. Only a hint traverses the pipe. The generation
   guards against incomplete copies, and polling recovers missed hints.
   In this variant the fixture logs touches after publishing the image.
   It has the same animation and update limitations as `view`.

### Why a label can matter

Chrome 159 can defer renderer tasks after a discrete input that is expected
to cause a frame. Its scheduler tracks when the next main frame is processed.
The WebSocket channel also relies on renderer task queues. A label write in
the input handler can therefore compete with processing the incoming image.
The comparison isolates the effect of changing the timing of those writes.
It does not identify a specific Chromium scheduling decision for every input.

Chromium source for the measured version includes the
[feature defaults](https://github.com/chromium/chromium/blob/159.0.8154.108/third_party/blink/common/features.cc#L450-L481),
[main frame logic](https://github.com/chromium/chromium/blob/159.0.8154.108/third_party/blink/renderer/platform/scheduler/main_thread/main_thread_scheduler_impl.cc#L2836-L2856),
[queue selection](https://github.com/chromium/chromium/blob/159.0.8154.108/third_party/blink/renderer/platform/scheduler/main_thread/frame_scheduler_impl.cc#L1441-L1495)
and [WebSocket implementation](https://github.com/chromium/chromium/blob/159.0.8154.108/third_party/blink/renderer/modules/websockets/websocket_channel_impl.cc#L267-L282).
The [Mac canvas implementation](https://github.com/chromium/chromium/blob/159.0.8154.108/third_party/blink/renderer/modules/canvas/htmlcanvas/canvas_context_creation_attributes_helpers.cc#L35-L42)
disables desynchronized rendering for this version.

## Measurement boundaries

Each page sends five down → move → move → up gestures with Playwright.
Every step waits for its own result before continuing. The Simulator,
fixture, HID client and bridge stay alive while swapping page variants.
The new page receives the last image before accepting input.

- **Dispatch** covers `event.timeStamp` through entry into the input handler.
  This is a browser timestamp for a driven mouse event. It omits earlier
  physical device and OS processing.
- **Event to canvas** ends immediately after writing a frame. Verify the
  actual marker color at the commanded point in writer-side pixels and
  require the expected input ID. A timestamp from a Worker is converted to
  the page clock using the difference between their performance time origins.
- **Event to DOM check** ends when an animation-frame callback on the page
  successfully reads the expected marker from the HTML canvas. The check
  starts after the writer reports the frame, so it can miss an earlier
  presentation. It includes test readback, scheduling and, for the Worker,
  message delivery. It does not measure physical scanout.

The standard test separately exercises the full input path including
simultaneous motion and updates. It uses marker centroids, two CSS sizes,
the actual UIKit event log, edge clamping, capture loss and a 60-point
open-loop burst. The comparative trials run after this test. The first
press in the standard test includes cold work that the paired trials omit.

## Isolating the changes

The [exploratory run](https://github.com/toqoz/whit/actions/runs/50641649249)
at [4163530](https://github.com/toqoz/whit/commit/416353023bd462bbeb643466b204a4ed3eeee02b)
used Chrome 159 on GitHub-hosted Macs with iOS 26.2 and 27.2. This table
pools both devices and three capture paths, with equal weighting by path
within each variant. Values are nearest-rank medians in milliseconds.
Only stock browser sessions are included.

| Browser variant | Gestures | Down to canvas | Move to canvas | Up to canvas | Down to DOM check | Move to DOM check |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Previous browser path | 60 | 91.2 | 110.2 | 76.3 | 148.4 | 174.2 |
| Defer labels | 30 | 19.3 | 100.4 | 16.9 | 95.6 | 143.4 |
| Raw motion | 30 | 68.4 | 14.6 | 62.3 | 127.8 | 88.4 |
| Worker | 30 | 18.9 | 86.5 | 15.5 | 124.5 | 180.5 |
| Worker and raw motion | 30 | 20.6 | 16.5 | 15.3 | 138.3 | 122.5 |

Median move dispatch fell from 81.5 to 0.3 ms with raw motion. This
explains how a roughly 19 ms handler-to-canvas result could coexist
with a 110 ms event-to-canvas result. The CI browser often advanced
animation callbacks slowly. Absolute savings on a foreground developer
Mac may be much smaller. These measurements are specific to this pad.

The iOS 27.2 exploratory job failed in the separate polling-view test while
Playwright was accessing the canvas to save an image. The completed
browser comparisons on that same device were retained. All 36 stock
comparison pages completed. A timer-based Chromium diagnostic is excluded.

For ordinary paced moves on iOS 26.2, median time from publishing the
layer's bitmap to sampling it fell from 4.52 ms with polling to 0.95 ms
with the hint. On iOS 27.2 the notified path measured 0.59 ms. The
interrupted polling run does not supply a complete control there.

## Paired comparison on 21 December 2026

[69c8974](https://github.com/toqoz/whit/commit/69c89746ac072b66937e6b9420c822559b43cce2)
combines the raw motion path with deferred labels. The new default keeps
the original screen capture and the page's canvas. The
[first paired run](https://github.com/toqoz/whit/actions/runs/50643346518/attempts/1)
compared the previous and combined browser paths on each host.
The composited path used previous / combined / combined / previous.
The push path reversed that order. Each OS ran both paths in one warmed
Simulator. The order of the native paths was reversed on the second OS.
All 16 comparison pages completed, yielding 320 verified events.

### General display path

Results pool the two OS versions on the composited path only.
The browser is the only selected difference within each pair.
Both endpoints use the event timestamp as the start, in milliseconds.

| Phase | n per variant | Canvas p50 before → after | Canvas p95 before → after | DOM check p50 before → after |
| --- | ---: | ---: | ---: | ---: |
| Down | 20 | 54.8 → 14.7 | 192.6 → 48.5 | 106.6 → 55.8 |
| Move | 40 | 62.1 → 11.2 | 184.5 → 59.3 | 112.6 → 64.9 |
| Up | 20 | 46.3 → 9.3 | 123.7 → 15.7 | 90.8 → 61.2 |

The median move dispatch interval alone fell from 31.9 to 0.2 ms.
The handler-to-canvas median changed from 14.5 to 11.0 ms.
Medians of individual intervals do not add up to the median total.

### Move results by host and capture path

Each entry includes 20 previous and 20 combined moves. These medians
describe isolated browser-driven moves. They are not a throughput test.

| Platform | Capture | Event to canvas before → after | Event to DOM check before → after |
| --- | --- | ---: | ---: |
| [26.2](https://github.com/toqoz/whit/actions/runs/50643346518/job/156268300140) | Display | 30.2 → 10.9 ms | 74.1 → 56.6 ms |
| 26.2 | Push | 55.1 → 7.9 ms | 140.9 → 99.5 ms |
| [27.2](https://github.com/toqoz/whit/actions/runs/50643346518/job/156268300360) | Display | 78.1 → 11.2 ms | 152.5 → 88.4 ms |
| 27.2 | Push | 61.1 → 12.9 ms | 125.6 → 102.5 ms |

The layer path had no consistent lead at the page. Keep it opt-in.
Between different pages, the nearest-rank median idle rAF interval varied from
16.7 to 116.7 ms on these CI machines. Recheck on a foreground Mac at
its normal refresh rate before drawing conclusions about perceived latency.

### First contact and continuous drag

The separate standard test found a much slower first press on a newly
launched fixture. Event-to-canvas took 181.2 ms for the 26.2 display
and 159.2 ms for the 27.2 display. A single cold sample per device
cannot establish a distribution. Keep the preview process warm between
stories where isolation permits and measure the first real gesture
separately. A hidden preflight tap must never activate a user's control.

On the slower 30-point drag, all four standard passes matched all 30
positions before lift. The 60-request burst was much more variable.

| OS | Capture | DOM moves | Matched writes | Before lift | Last at rAF |
| --- | --- | ---: | ---: | ---: | ---: |
| 26.2 | Display | 58 | 38 | 38 | 16 |
| 26.2 | Push | 60 | 60 | 59 | 11 |
| 27.2 | Display | 2 | 2 | 1 | 2 |
| 27.2 | Push | 53 | 34 | 34 | 11 |

In the 27.2 display pass the driver did not issue the first move until
657.4 ms into the one-second burst. The preceding down took 6729.5 ms
from handler to canvas, including 2517.5 ms from bridge ingress to HID.
Only two motion events reached the page. The final lift still arrived.
The CI check requires correct endpoints in the burst, so this pass was
green. Do not infer sustained interactive frame rate from that verdict.

The [iOS 27.2 repeat](https://github.com/toqoz/whit/actions/runs/50643346518/job/156271941525)
used the same commit. It is kept separate from the table above. The
display driver issued the first move at 27.6 ms. Of 60 requests, 54
moves reached the DOM, 26 had matching writes before lift and 9 remained
the last matching write at a frame callback. For push the counts were
51, 36 and 12. On both paths the slower drag matched 30/30.

In the repeated display comparison the move median was 119.4 → 18.6 ms
to canvas and 181.0 → 104.8 ms to the page check. The first press of
the standard display test took 188.2 ms. The 12 saved full-resolution
checkpoints from the paired comparison and repeat matched the earlier
held position byte for byte within each OS and across both CSS sizes.

The actionable priorities are to retain raw movement with the pointer
fallback, keep unrelated DOM changes out of input handlers and investigate
the cost of first contact. Browser thread placement or the choice of
capture path alone does not guarantee a faster visible response.

## Reproduce

Follow [the prerequisites](ios-stories.md). From the repo root, collect all
passes into an empty directory on a Mac. The comparison uses Chrome and
installs Playwright Core temporarily.

```sh
BACKEND=browser TEST_BROWSER=1 WHIT_COMPARE=paired WHIT_RUNS="fast push" \
  bash experiments/ios-device/run.sh /tmp/whit-input
python3 experiments/ios-input.py /tmp/whit-input
```

The number pairs in this output are p50 and p95 in milliseconds. To
compare just one capture path, pass its directory instead of the parent.
To run the exploratory variants set `WHIT_COMPARE=1` and
`WHIT_RUNS="fast view push"`. The separate timer diagnostic in that run
uses a Chromium debugging flag and is excluded from stock comparisons.
`input.json` holds those per-page traces. `responsiveness.json` and
`summary.json` cover the standard test only.

Run `BACKEND=browser bash experiments/ios-device/run.sh` for interactive
use. The printed URL uses both browser changes. Append `?main` to compare
against the previous browser path, `?raw` or `?defer` to isolate a change,
or `?worker&raw` to try the transferred canvas. Use one tab at a time.
The same Simulator and guest stay alive while switching page options.
