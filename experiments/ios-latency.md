# Latency of a single UIKit story

The [browser probe](ios-stories.md) runs one real UIKit view inside a tiny
standalone fixture. The catalog does not build or start the product app.
The iOS runtime still runs on a disposable, headless iPhone Simulator.
Every path uses the same simulated digitizer and the same UIKit touch
handlers. The page renders only the returned pixels inside the pad.

## Reproduce

Choose an installed Xcode and use a fresh output directory. For interactive
use, omit `TEST_BROWSER` and set `WHIT_MODE` to one of the modes below.

```sh
BACKEND=browser TEST_BROWSER=1 \
WHIT_RUNS="baseline fast-zlib fast view view-zlib view fast fast-zlib baseline" \
bash experiments/ios-device/run.sh /tmp/whit-latency
```

| Mode | Source | Transport | Payload |
| --- | --- | --- | --- |
| `baseline` | Poll the display crop at up to 60 Hz | POST input, long-poll frames and wait for rAF | HTTP deflate |
| `fast-zlib` | Wake on display updates and input | WebSocket, write immediately | Deflate |
| `fast` | Same display path | Same WebSocket | Pixel runs with deflate fallback |
| `view-zlib` | Snapshot the UIKit layer via shared memory | Same WebSocket | Deflate |
| `view` | Same layer path | Same WebSocket | Pixel runs with deflate fallback |

The display path wakes for callbacks and polls for late changes at 2 ms
intervals during interaction. After an input without a changed crop for
32 ms it refreshes the surface and reads its pixels even if the seed did
not change. Identical crops are suppressed. No release waits for a frame
acknowledgement. Keeping each frame independently decodable lets a busy
page skip stale updates.

The direct path snapshots the layer when the pad mounts and in its touch
handler. It skips the system compositor for capture. The [layer rendering
API](https://developer.apple.com/documentation/quartzcore/calayer/render(in:))
ignores render-tree animations. This fixture also has no timer-driven
updates. Use the display path for animated controls and system effects.
Apple describes the use of a small host for previewing library code in
[Build programmatic UI with Xcode Previews](https://developer.apple.com/videos/play/wwdc2023/10252/).
This prototype does not call Xcode Previews.

## Timing and correctness

- Chrome sends 16 paced moves at each of two CSS widths, 320 and 480.
  Each move waits for a matching green marker in the 960 × 576 canvas.
  The host input ID is a watermark. The pixel position and UIKit trace
  independently verify the actual contact. Press and lift are checked
  separately. The verifier also checks edge clamping, lost pointer
  capture and the magenta background outside the component.
- The main interval starts in the pointer handler and ends after the
  matching `putImageData` call. It excludes driver scheduling, browser
  input dispatch before the handler, and physical presentation. The next
  rAF callback includes the test observer's full canvas readback.
- Bridge, HID, UIKit and capture timestamps use Mach time in milliseconds.
  Browser durations use `performance.now()`. The combined transport and
  decode cost subtracts the host duration from the browser interval.
  HTTP exposes headers earlier than the WebSocket exposes a complete
  message, so compare the combined cost across transports.
- The 30-point drag waits for each driver call plus a 35 ms delay, without
  waiting for the marker. The burst instead schedules 60 moves over one
  second without waiting for driver replies. Both report how many events
  reached the handler and how many distinct matching positions reached
  canvas before lift. Browser event coalescing and test readback affect
  these numbers. Neither count is a physical refresh rate.
- Per-pass output includes `browser.json`, `guest.csv`, `touches.csv`,
  `summary.json`, the full-resolution crops and screenshots. Run
  `python3 experiments/ios-device/latency.py /tmp/whit-latency/*-*/`
  to revalidate the traces. Calculate percentiles by pooling individual
  timed moves for each mode on each machine and taking nearest ranks.

## Measurements on 20 December 2026

The [nine-pass comparison](https://github.com/toqoz/whit/actions/runs/50638262770)
ran on GitHub-hosted Macs at [af0d753](https://github.com/toqoz/whit/commit/af0d7530e26ebb087ce98926025ef7334cbf48fa).
Each job reused one warmed portrait iPhone 17 and relaunched the fixture
between passes. These are Chrome 159 results for a 320 × 192 pt position
pad on a shared CI machine. Chrome's patch version changed between passes
on the iOS 26 runner.

| iOS | Mode | Completed passes | Paced moves | Canvas median | Canvas p95 | Median to next rAF |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| [26.2](https://github.com/toqoz/whit/actions/runs/50638262770/job/156252330465) | baseline | 2/2 | 64 | 131.2 ms | 244.7 ms | 180.1 ms |
| 26.2 | fast-zlib | 1/2 | 32 | 29.7 ms | 96.8 ms | 117.0 ms |
| 26.2 | fast | 2/2 | 64 | 19.8 ms | 63.6 ms | 105.2 ms |
| 26.2 | view-zlib | 1/1 | 32 | 26.3 ms | 59.8 ms | 114.9 ms |
| 26.2 | view | 2/2 | 64 | 18.8 ms | 59.8 ms | 116.4 ms |
| [27.2](https://github.com/toqoz/whit/actions/runs/50638262770/job/156252330729) | baseline | 2/2 | 64 | 122.9 ms | 197.4 ms | 198.9 ms |
| 27.2 | fast-zlib | 2/2 | 64 | 27.9 ms | 85.2 ms | 111.0 ms |
| 27.2 | fast | 2/2 | 64 | 23.8 ms | 70.7 ms | 113.5 ms |
| 27.2 | view-zlib | 1/1 | 32 | 71.2 ms | 289.6 ms | 154.2 ms |
| 27.2 | view | 1/2 | 32 | 16.8 ms | 31.0 ms | 104.9 ms |

Both comparison jobs failed one pass. On 26.2, pass 8 recorded the first
move in UIKit without a matching canvas update before timeout. On 27.2,
pass 4 timed out after recording ten moves. Its last move took 1000.7 ms
to canvas and 2664.5 ms to the next callback. The table includes only
complete passes. In particular, the one completed 27.2 view pass is
insufficient evidence that this path reliably beats the display.

The two saved checkpoints per completed pass show the final held position
at both CSS widths. The decoded RGBA data was byte-identical across all
16 checkpoints within each OS. This tests one custom-drawn view in one
state. The two OS versions produce distinct images.

### Where the time went

| Median interval | iOS 26.2 baseline → fast | iOS 27.2 baseline → fast |
| --- | ---: | ---: |
| Bridge ingress to HID | 12.56 → 0.35 ms | 14.31 → 0.78 ms |
| HID to UIKit | 1.53 → 1.69 ms | 1.37 → 1.31 ms |
| UIKit to capture start | 24.69 → 10.94 ms | 27.22 → 10.41 ms |
| Capture and encode | 7.70 → 0.94 ms | 5.84 → 0.80 ms |
| Encoded to bridge send | 0.18 → 0.12 ms | 0.10 → 0.30 ms |
| Remaining transport and decode | 14.49 → 4.07 ms | 10.50 → 3.45 ms |
| Decoded to canvas, including any rAF wait | 63.30 → 0.10 ms | 65.50 → 0.10 ms |

Medians of the intervals do not add up to the median of total latency.
The largest measured change was removing a wait for the next browser frame
before writing the current image. Deflate minimized traffic at around
21.6 kB per crop. Runs used about 59.2 kB for this pad and reduced encode
and decode time. High-detail frames fall back to deflate after a 128 KiB
run budget.

### Dragging while updates are in flight

Each row covers two bursts with 120 driver requests in total. The last
column counts matching writes that remained the last observed image for
their next rAF timestamp, including any that arrived after lift.

| iOS | Mode | DOM moves | Matched writes | Before lift | Last at rAF |
| --- | --- | ---: | ---: | ---: | ---: |
| 26.2 | baseline | 56 | 18 | 15 | 18 |
| 26.2 | fast | 75 | 73 | 72 | 23 |
| 27.2 | baseline | 79 | 19 | 17 | 19 |
| 27.2 | fast | 56 | 40 | 39 | 22 |

Chrome coalesced driver requests and several canvas writes shared the
same rAF. A 20 ms canvas median on these runners does not establish
60 fps or 20 ms input-to-display latency. Measure compositor presentation
on a foreground developer Mac before setting an interaction budget.

### Recovery and decision

In the [first comparison](https://github.com/toqoz/whit/actions/runs/50637768751)
one display pass on iOS 27.2 also missed the first press after UIKit had
received it. The reason for the missed updates remains unknown.
[5599af9](https://github.com/toqoz/whit/commit/5599af93663020717ffb83ba934fffa82564cb93)
adds a forced readback. Run with `WHIT_TEST_STALE=1` and
`WHIT_RUNS="fast view"` to hide the first press from normal display
sampling and require recovery without another input.

The [recovery run](https://github.com/toqoz/whit/actions/runs/50639767940)
passed both paths on both systems. The display logs confirm forced
recovery of the first press. Each path produced matches for all 32 paced
moves and all 30 points of the slower continuous drag. The fault applies
only to the first press, which is outside the timed moves.

| iOS | Mode | Canvas median | Canvas p95 | Median to next rAF |
| --- | --- | ---: | ---: | ---: |
| [26.2](https://github.com/toqoz/whit/actions/runs/50639767940/job/156257103286) | fast | 19.2 ms | 60.4 ms | 119.2 ms |
| 26.2 | view | 15.0 ms | 38.1 ms | 106.8 ms |
| [27.2](https://github.com/toqoz/whit/actions/runs/50639767940/job/156257103009) | fast | 22.2 ms | 79.9 ms | 132.9 ms |
| 27.2 | view | 18.1 ms | 47.7 ms | 110.6 ms |

This tests the recovery mechanism, without identifying the earlier failure
or ruling out a stall elsewhere. The recovery run used a separate machine
per OS and a single pass per mode. Its four saved checkpoints per OS also
matched the earlier comparison byte for byte.

Keep `fast` as the general path. It retains the composited result and
requires only the bounds of the component. Keep `view` opt-in for now.
It was about 4 ms faster at the median in the recovery run but requires
guest-side snapshot scheduling. Before making it the default, compare a
real SwiftUI control, an animated transition and an asynchronous state
update against the system-composited output. This probe needs no
serve-sim runtime dependency. It still depends on private Apple host
interfaces for headless display registration and HID injection.
