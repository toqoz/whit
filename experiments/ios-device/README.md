# Headless iPhone experiment

On an Apple Silicon Mac with an installed iOS 26 or 27 simulator runtime,
run `bash experiments/ios-device/run.sh /tmp/whit-phone` with the desired
Xcode selected. Use a fresh output directory. Keep Simulator and Device Hub
closed. The script creates an iPhone 17, launches a UIKit fixture, and removes
only the device that it created. It needs no signing team or third-party SDK.

The macOS host attaches to a display through CoreSimulator. It checks the blue
marker before injecting a single continuous contact with 60 position updates,
two reversals and a release. Green pixels must follow the finger before release.
The marker turns red on release. The verifier compares touch events observed by
UIKit with positions measured from the IOSurface. The output contains both
traces and the full frames at each checkpoint.

This is a development experiment using unsupported Apple interfaces. Keep the
host separate from shipping apps. The test does not measure network transport
or browser latency.

## Sources

- [SimDeck display bridge](https://github.com/NativeScript/SimDeck/blob/main/packages/server/native/DFPrivateSimulatorDisplayBridge.m)
  and [dtuhidd transport](https://github.com/NativeScript/SimDeck/blob/main/packages/server/native/DFDTUHIDClient.m)
  for the two input paths and CoreSimulator version check. The MIT notice for
  this reference is included in `SimDeck-LICENSE`.
- [Meta idb](https://github.com/meta/idb/blob/main/PrivateHeaders/CoreSimDeviceIO/SimScreen-Protocol.h)
  for callback signatures.
- [serve-sim](https://github.com/EvanBacon/serve-sim/tree/main/packages/serve-sim/Sources/SimNative)
  for the normalized single-touch convention and display port lookup.
