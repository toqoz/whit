# Native tracing

Add the [Rust dependencies](README.md), then export the bridge once in the
component that owns the generated models. Annotate commands that should
accept a native parent, or pass the parent to your own exports as shown
[below](#pass-the-parent-to-your-own-exports). Existing direct command calls
keep their signature.

```rust
uniffi::setup_scaffolding!();
whit_tracing::export!();

#[whit_query_uniffi::command(trace = crate::WhitTrace, writes = [Products])]
fn rename_product(input: Rename) -> Result<(), WriteFailure> {
    // Application write
    save(input)
}
```

Regenerate the bindings and models together with Whit Build. It emits
the task helpers in `WhitModels.swift` and `WhitModels.kt` whenever the
component exports `WhitTrace`, with or without queries, commands or the
`query` setting. A component without queries gets no `WhitCompose.kt` and
no WhitQuery import. The Kotlin helpers need kotlinx-coroutines. See
[UniFFI settings](../query/README.md#uniffi-settings) for how `uniffi.toml`
applies to them. See the
[Catalog component](../examples/catalog/src/lib.rs) and
[command](../examples/catalog/src/writes.rs).

## Choose one subscriber at startup

For local system logs install the bridge once, before creating worker
tasks. A false return means installation failed or the process already
has a subscriber. Skip installation when using a custom Rust subscriber
such as the [OTLP example](../examples/otlp).

Swift on Apple platforms uses a private OSLog message.

```swift
let installed = installWhitTracing(
    detailed: true,
    targets: [],
    sink: WhitSystemLog(subsystem: "com.example.catalog")
)
```

Kotlin on Android supplies the destination. The same interface works on
the JVM without an Android dependency.

```kotlin
val installed = installWhitTracing(true, emptyList(), object : WhitLogSink {
    override fun writeLine(line: String) {
        android.util.Log.d("Whit", line)
    }
})
```

To also see spans and events from the application's own Rust code, pass
their targets, such as `["app_core"]`.
A target matches its prefix, at INFO or DEBUG when detailed. Fields are
printed as recorded, so keep user data out of them. Targets beginning with
`whit` are reserved, and the call returns false without installing.

The process-wide sink runs on a background thread. Keep it independent of
screen and account lifetimes. Avoid throwing, blocking or logging back
through the same subscriber. A foreign exception disables the sink rather
than unwinding into Rust. The queue holds 256 lines, caps each line at
4096 bytes and drops new lines under pressure. Do not use it as an audit log.

## Follow a user action

Use fixed names without account IDs, URLs, file names or typed text.

```swift
try await WhitTracing.withSpan("catalog.rename") {
    WhitTracing.event("submit")
    try await rename(Rename(id: 1, name: "Ruby"))
}
```

```kotlin
withWhitSpan("catalog.rename") {
    whitEvent("submit")
    RenameProductAction(rename)(Rename(1u, "Ruby"))
}
```

Swift 6 preserves the caller’s isolation with `#isolation`. Use the same
helper from the main actor, a background task or a custom actor. Swift
captures the task-local parent before dispatching the blocking call.
Kotlin carries it in a coroutine context element across dispatcher switches.
The Rust command enters the parent only during synchronous execution.
Named events outside the helper scope are ignored. Use structured child
tasks. Detached work must establish its own scope. A busy rejection in
the native wrapper before FFI produces no Rust command span.

A scheduled query refresh can combine several writes and runs as a
separate operation.

## Pass the parent to your own exports

Stateful layers such as an editor object often expose plain
`#[uniffi::export]` methods instead of commands. Accept an optional parent
and run the body under it. `None` runs the body unchanged.

```rust
#[uniffi::export]
impl DraftEditor {
    pub fn save(&self, parent: Option<Arc<WhitTrace>>) -> Result<(), DraftError> {
        WhitTrace::scope(parent.as_deref(), || self.save_now())
    }

    pub async fn sync(&self, parent: Option<Arc<WhitTrace>>) -> Result<(), SyncError> {
        WhitTrace::instrument(parent.as_deref(), self.sync_now()).await
    }
}
```

`scope` enters the parent only for the synchronous call. `instrument`
enters it on each poll, so no guard crosses an await. Pass the current
helper scope from the native side.

```swift
try await WhitTracing.withSpan("draft.save") {
    try editor.save(parent: WhitTracing.current)
}
```

```kotlin
withWhitSpan("draft.save") {
    editor.save(currentWhitTrace())
}
```

Read the current scope before dispatching to another queue or thread.

## Restore

Restore has no Rust dependency. Apple checkpoint loads and writes log their
outcome and duration at debug level in subsystem `dev.whit.restore`,
category `checkpoint`. Compose logs the visit-ID saver's save and restore
time and visit count through `java.util.logging` at FINE on `WhitRestore`.
These are local diagnostics. They exclude IDs, field values and paths.
Compose's timing covers the visit list only, excluding OS persistence.

## Release diagnostics

An application can keep a small set of named events without formatting
messages, fields or spans. Select exact target and name pairs. Levels and
target prefixes alone would also include unrelated and future events.
Use the constants exported by each component. They require that component's
`tracing` feature, so omitting the feature fails at compile time.

```rust
use whit_tracing::native::LogQueue;

let queue = LogQueue::start(|name: &'static str| {
    // Forward a fixed event name to the platform log here.
    true
})?;
let events = queue.clone();
let subscriber = whit_tracing::event_names(&[
    whit_query::events::COMMAND_INDETERMINATE,
    whit_query::events::CALLBACK_FAILED,
    whit_query::events::LISTENER_DETACHED,
    whit_sync::events::UNSUPPORTED,
    whit_sync::events::QUARANTINED,
    whit_sync::events::PREPARE_REJECTED,
    whit_sync::events::WORKER_FAILED,
], move |name| events.try_send(name));
tracing::subscriber::set_global_default(subscriber)?;
```

An admission or execution unwind emits one `command.indeterminate` event.
A failed wake emits `query.callback_failed`. A second event,
`query.listener_detached`, means the failed callback was still registered
and was removed. A callback can replace itself before returning an error.

The application owns its panic hook. A hook runs before unwinding and can
interrupt a subscriber holding a lock. Use the queue directly with a plain
record, for example `queue.try_send("rust.panic")`. Never call tracing,
format the payload or call a foreign sink inside the hook. A queue holds
256 records. Full, disconnected or reentrant sends drop the report.
If a sink panics, Whit drops both fixed and detailed panic reports from
that log worker so a recovering sink cannot keep reporting its own failure.
A sink returning false ends the log thread. There is no flush guarantee on
process termination.

## Local panic details

The application can forward panics to Logcat or OSLog through a
`WhitLogSink`. Install the hook once at startup. Installing tracing alone
leaves the process hook untouched. The reporter has no network transport.

```rust
use whit_tracing::native::{PanicOptions, PanicReporter};

fn install_panic_hook(sink: Box<dyn WhitLogSink>) -> std::io::Result<()> {
    let reporter = PanicReporter::start(PanicOptions::default(), move |line| {
        sink.write_line(line).is_ok()
    })?;
    std::panic::set_hook(Box::new(move |info| reporter.report(info)));
    Ok(())
}
```

If the app already owns a hook, call `reporter.report(info)` inside it.
In both debug and release builds, the reporter includes the file basename,
line, column, string message and Rust backtrace by default. It captures
the stack even with `RUST_BACKTRACE=0` and `RUST_LIB_BACKTRACE=0`.
To skip stack capture while keeping the location and message, use
`PanicOptions { backtrace: false, ..PanicOptions::default() }`.
To retain just the location, use
`PanicOptions { location: true, message: false, backtrace: false }`.
Disable all three to skip the worker entirely.

String payloads can include application data. Keep these messages on a
developer sink. For example, [Catalog](../examples/catalog/src/diagnostics.rs)
sets `message: cfg!(debug_assertions)` and calls the previous hook only in
Debug. Release still records the location and stack. The hook copies up to
768 message bytes when enabled and collects up to
128 return addresses before unwinding. It never acquires the symbol resolver's
mutex. The small [capture crate](stack-capture/) isolates the audited stack
walk for Android, Linux, macOS and 64-bit iOS. Other platforms report an
unavailable stack. A full queue or immediate process exit can lose reports.

A worker emits a `rust.panic` line followed by `rust.backtrace` lines. It
reads the currently loaded images, so the library must stay loaded until
the report is delivered. Each identified frame includes a `[whit:v2 …]`
marker with its role, ELF Build ID or Mach-O UUID, CPU architecture and
unslid call-site address. Debug builds also try to resolve names and source
basenames. If that step panics, the worker keeps emitting the markers alone.
Release builds skip on-device name lookup. Save the markers and archive
the build's symbols for [offline symbolication](../cli/README.md#symbolize-a-panic).

### Apple system logs

In the Swift callback dedicated to this reporter, call
`system.writePanicLine(line)` on a `WhitSystemLog`. The logger records the
panic header at error level, including a validated Rust source basename,
line and column. The message and unrecognized locations stay private. Validated
Mach-O markers are public at notice level, with any symbol text private.
Ordinary `writeLine` output stays private at info level. Use that path if
you also want to hide the markers. See the [Catalog sink](../examples/catalog/mobile/apple/CatalogLog.swift).

System logs have retention limits. A caught panic does not automatically
produce a TestFlight crash report. If a marker is redacted as `<private>`,
obtain the original frames from your developer sink or the Debug LogBox.

A previous hook and UniFFI can each expose the original message independently.
When opting out, check the previous hook before chaining it. To suppress
unexpected messages in foreign exceptions too, see the
[optional UniFFI adapter](../uniffi/redacted).

## When Swift or Kotlin can terminate after an unwind

A generated Swift `try!` can end the process before the worker runs.
[Catalog](../examples/catalog/Cargo.toml) uses a runtime alias for
synchronous exports. Replace the component's direct UniFFI dependency
and keep using its macros and binding generator.

```toml
uniffi = { package = "whit-uniffi-runtime", path = "../vendor/whit/uniffi/runtime" }
```

The alias preserves exception messages. The [redacted adapter](../uniffi/redacted)
includes the same delivery behavior and removes unexpected messages.
Both target UniFFI 0.33.0. Use the same checkout for the adapter and reporter.

`reporter.report(info)` automatically tracks the report. If a hook also
sends a fixed diagnostic, share a single ticket across both queues.

```rust,ignore
std::panic::set_hook(Box::new(move |info| {
    let delivery = whit_tracing::native::PanicDelivery::begin();
    queue.try_send_tracked("rust.panic", &delivery);
    reporter.report_tracked(info, &delivery);
}));
```

After UniFFI catches the unwind, the adapter gives the latest report
in that call a shared 250 ms budget for the sink callbacks to return.
If a queue misses the deadline, later reports still enter that queue
but the adapter skips waiting for it until all its timed-out records
finish or are dropped. Other queues keep their usual shared deadline.

The hook never waits for delivery. A full queue drops its record and
a stopped worker releases pending tickets. A log worker never waits for
its own queue. Avoid sinks that need the calling thread to make progress.
Scheduling can delay the caller further. A completed callback cannot
guarantee that the OS will retain a line.

A normal return, including a declared error, discards the pending wait
for any panic caught within Rust. Nested calls have separate scopes.
Plain UniFFI and asynchronous exports do not participate. The boundary
cannot wait if control never returns, including abort builds, a second
panic during unwinding, or unwinding into a non-unwinding ABI.

## Debug LogBox

Forward the same reporter lines to the [SwiftUI](swift/) or [Compose](android/)
overlay to inspect a caught panic without leaving the app. The newest report
appears in a banner. Tap to inspect its location and stack, copy a report,
or clear the in-memory history. A box accepts explicit app warnings and errors
and ignores ordinary trace lines. Keep one box per reporter and forward the
lines in order. The [Catalog demo](../examples/catalog/mobile/#debug-logbox)
shows how to turn off the overlay independently of the system log.
LogBox starts at the first frame matching the panic's source basename and
line, even when recursive calls repeat that location. Without a match it
shows the whole stack. Expand earlier frames or copy the full report. Release
clients omit the overlay. A terminating process can exit before the UI updates.

## Keep the same diagnostics in development

`event_names_with_traces` adds the detailed Whit formatter. It excludes
selected events before visiting their fields. Give the formatter its own
queue so trace traffic cannot fill the diagnostic queue.

```rust
let events = LogQueue::start(write_diagnostic)?;
let report = move |name| events.try_send(name);
if debug {
    let traces = LogQueue::start(write_private_trace)?;
    tracing::subscriber::set_global_default(
        whit_tracing::event_names_with_traces(
            EVENTS, report, traces.into_writer(std::convert::identity),
        ),
    )?;
} else {
    tracing::subscriber::set_global_default(
        whit_tracing::event_names(EVENTS, report),
    )?;
}
```

Install only one subscriber. The formatter uses Whit's standard detailed
targets. Listing an application event does not turn on other messages
from that target. Debug traces may contain fields and span ancestry.
Keep those lines out of any public diagnostic sink.
