# Headless iPhone results

On 20 December 2026, both iOS 26.2 and 27.2 delivered a single uninterrupted
drag to UIKit while the native host read intermediate pixels. The host used
no Expo or Node dependency. Keep the native macOS adapter for the next
experiment and keep serve-sim as a comparison client.

## What was measured

The [probe](ios-device/README.md) ran on GitHub-hosted Apple silicon runners
with a fresh iPhone 17 per job. The script checked that Simulator and Device Hub
were absent before and after the interaction. The host reads the 1206 × 2622
BGRA surface and samples the middle strip. The comparison client receives
MJPEG from `serve-sim@0.1.50` and sends WebSocket touch events.

Each path sent one press, 60 moves and one release. The 61 candidate positions
include the press and exclude the release. The CSV cross-check matched
each normalized point to the nearest commanded position. Every UIKit trace
contained all 61 positions in the intended order. The native checkpoint
PNGs also had the expected blue, green and red pixels at the target positions.

[Run 50627057122](https://github.com/toqoz/whit/actions/runs/50627057122)
used [3a0b7ce](https://github.com/toqoz/whit/commit/3a0b7cefd5cda348766ddac04838998bc248ce22).
Both hosts waited for visible anchors and requested about 40 ms between moves.

| Xcode / iOS | Backend | UIKit moves | Visible positions | Verdict |
| --- | --- | ---: | ---: | --- |
| 26.3 / 26.2 | [Native, Indigo](https://github.com/toqoz/whit/actions/runs/50627057122/job/156217240932) | 60 | 61 | Pass |
| 27.1 / 27.2 | [Native, dtuhidd](https://github.com/toqoz/whit/actions/runs/50627057122/job/156217240921) | 60 | 59 | Pass |
| 26.3 / 26.2 | [serve-sim](https://github.com/toqoz/whit/actions/runs/50627057122/job/156217240667) | 60 | 58 | Pass |
| 27.1 / 27.2 | [serve-sim](https://github.com/toqoz/whit/actions/runs/50627057122/job/156217240945) | 60 | 34 | Failed midpoint check |
| 27.1 / 27.2 | [serve-sim, unchanged retry](https://github.com/toqoz/whit/actions/runs/50627057122/job/156219132173) | 60 | 61 | Pass |

In the failed iOS 27.2 comparison, all 62 WebSocket requests were acknowledged
and UIKit saw all positions in order. The interval from move 2 to move 3 was
1.587 seconds. The first segment jumped from x = 0.32 to 0.62 in the decoded
images, missing its midpoint. The traces cannot isolate the stall to the
runner, Simulator, server or client.
The unchanged retry passed. The data does not establish a systematic loss in serve-sim.

In an [earlier run](https://github.com/toqoz/whit/actions/runs/50626117345)
the native implementation showed all 61 positions on both platforms. The
comparison client held the press for a fixed 350 ms and missed the first
visible position on iOS 27.2. Waiting for the actual pixels removed that
specific ambiguity.

## Limits and next check

These samples establish feasibility. The native code polls IOSurface and
writes PNGs inline at checkpoints. The other client decodes a compressed
stream on a separate runner. Actual touch timestamps varied substantially.
Position counts cannot establish relative throughput, latency or reliability.

The native experiment directly accesses the pixels needed to crop a story.
It needs no external device server. Serve-sim already delivers a browser-ready
stream and accepts gestures over WebSocket. It remains useful for isolating
browser and transport issues. The native host still needs a streaming layer.

Keep the two private HID implementations in the development host and test
against the loaded CoreSimulator version. The runs used 1051.17.8 and 1215.3.
The next check is a live story crop driven from a browser. Timestamp pointer
dispatch and the first corresponding displayed frame on the same clock, keep
PNG encoding off the input path, and verify lift and cancellation across the
crop boundary. This test covered one finger in portrait. Browser rendering,
SwiftUI controls, keyboards, reconnects and Android remain untested here.
