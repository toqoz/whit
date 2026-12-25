# Whit LogBox for SwiftUI

In a Debug build, show recoverable Rust panics and explicit app warnings or
errors without interrupting the current screen. The overlay requires iOS 17
or macOS 14. Add the `WhitLogBox` Swift package product to the app.

## Try it

Run the Catalog on [iOS](../../examples/catalog/mobile/ios) or
[macOS](../../examples/catalog/mobile/macos) in Debug with the Xcode launch argument `-whit-logbox-demo`. The example catches
a Rust panic. Tap the banner, expand the backtrace, and copy the report to
keep the frame identifiers for offline symbolication. The copy stays on
the device and expires after five minutes. On a Mac it stays off Universal
Clipboard but does not expire. The close button hides the banner
until another report arrives. **Clear all** removes the history.

Add `-whit-logbox-off` in Catalog to keep OSLog output without feeding the
overlay. The Swift package and sample compile out the UI and history in
Release. The app controls the Rust [panic hook](../native.md#local-panic-details)
independently.

## Connect your own app

Keep a single box for the process. Give the app's panic reporter a sink that
forwards its lines, including stack frames, from the log worker. The sink
should retain only the box and any existing logger.

```swift
#if DEBUG
import WhitLogBox

final class PanicLog: WhitLogSink {
    let box: WhitLogBox
    let system = WhitSystemLog(subsystem: "com.example.app")

    init(_ box: WhitLogBox) { self.box = box }

    func writeLine(line: String) {
        system.writePanicLine(line)
        box.report(line)
    }
}
#endif
```

Create `let box = WhitLogBox()` on the main actor. Pass `PanicLog(box)` to
your app's hook installer at startup. Attach `.whitLogBox(box)` to the scene
root and any sheet that can cover it. Guard these calls with `#if DEBUG`.
Use `box.warning("…")` or `box.error("…")` from any thread for explicit
messages. Ordinary tracing output is ignored. Reserve `report` for a single
ordered panic stream, since stack lines belong to its most recent panic.

## Apple system log

Use `writePanicLine` only for lines from the Rust panic reporter. In Console,
filter by your subsystem and the `whit` category. In Catalog, use
`dev.whit.catalog`. The error entry identifies the panic and publishes the
source line and column for a validated ASCII Rust basename. Other locations
and the payload stay private. Notice entries
include the frame number, component or external classification, Mach-O UUID,
CPU architecture and unslid address. These fields remain visible when the
system redacts the message and symbol details. Save those entries
and the matching app dSYM for [offline symbolication](../../cli/README.md#symbolize-a-panic).

To mark the entire line private, use `system.writeLine(line: line)` instead.
Use that method for ordinary traces. A diagnostic profile can enable private
data, and the system can discard older logs. LogBox copies contain the
original text.

Only send details that are safe for a developer to see and copy. The box
keeps 20 reports in memory, up to 128 frames each, with 1 KiB per line.
An immediately terminating process may exit before the log worker or UI
receives the report.
