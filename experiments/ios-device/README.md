# Headless iPhone experiment

Can a catalog drive one continuous touch and observe the native result before
the finger lifts? This experiment uses a UIKit test pad on a disposable
portrait iPhone 17. There is no browser in the loop.

## Run

Use an Apple Silicon Mac with an installed iOS 26 or 27 simulator runtime.
Select Xcode with `DEVELOPER_DIR` if needed. Keep Simulator and Device Hub
closed. From the repository root, use a fresh output directory per run.

```sh
bash experiments/ios-device/run.sh /tmp/whit-native
```

The native path needs Xcode and Python 3. The script creates its own iPhone
in the default set, boots it, installs the fixture and deletes that device on
exit. The private Apple interfaces are confined to a macOS test executable.
The guest uses public UIKit touch callbacks.

For comparison, the following variant installs `serve-sim@0.1.50`, `ws` and
`sharp` under a temporary npm prefix. Use Node 22 or newer for this variant.
It uses a separate device set so serve-sim does not open Simulator.app.
Only the test client connects to the loopback server.

```sh
BACKEND=serve-sim bash experiments/ios-device/run.sh /tmp/whit-serve
```

To exercise the verdict logic on synthetic traces, run
`python3 experiments/ios-device/test_verify.py` on any platform with Python 3.

## Evidence

Both paths use the same gesture. They send a single down, 60 position updates
along three segments, then a single up. The two changes of direction are
deliberate. The pad renders blue before the first touch, green during the
contact and red after release.

- `touches.csv` records phase, UITouch timestamp and normalized x and y. A
  cancellation, a new touch taking over, a missing lift or a second down fails.
- `frames.csv` records marker color and centroid measured from pixels on the
  host. The native path samples the live IOSurface and saves checkpoint PNGs.
  The comparison client decodes the MJPEG stream and saves the first JPEG of
  each phase. Both discard repeated samples of the same position.
- The verifier requires at least 12 UIKit move events. Both traces must cross
  each segment's quarter, halfway and three-quarter points in order, with
  normalized distance below 0.05, and the endpoints within 0.02. It allows
  intermediate frames or input events to be coalesced. The end position must
  be visible in green before the final red marker.

Both paths wait for visible checkpoints at the initial touch and the three
ends of the segments. Both pace intermediate movements at a nominal 40 ms.
The native probe samples the display in that interval and encodes PNGs at
checkpoints. The comparison client receives JPEGs over HTTP while it drives
the device over WebSocket. The different processing costs and scheduling
make these functional checks unsuitable for comparing latency or frame rate. The test covers neither
text entry, multitouch, reconnects, rotation nor multiple simultaneous stories.

## Implementation references

- [SimDeck display bridge](https://github.com/NativeScript/SimDeck/blob/28f101cdeaeff0ec8e1be8bd3c5aab572b980f16/packages/server/native/DFPrivateSimulatorDisplayBridge.m)
  and [dtuhidd transport](https://github.com/NativeScript/SimDeck/blob/28f101cdeaeff0ec8e1be8bd3c5aab572b980f16/packages/server/native/DFDTUHIDClient.m)
  for the two input paths and CoreSimulator version check. The MIT notice for
  this reference is included in `SimDeck-LICENSE`.
- [Meta idb](https://github.com/meta/idb/blob/main/PrivateHeaders/CoreSimDeviceIO/SimScreen-Protocol.h)
  for callback signatures.
- [serve-sim](https://github.com/EvanBacon/serve-sim/tree/v0.1.50/packages/serve-sim/Sources/SimNative)
  for the normalized single-touch convention and display port lookup.
