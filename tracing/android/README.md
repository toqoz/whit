# Whit LogBox for Android

Add the [Compose sources](src/whit/tracing) to your app's **debug** source set.
The app supplies Compose Material 3 and coroutines. For example, in
`app/build.gradle.kts`:

```kotlin
android {
    sourceSets.getByName("debug").java.srcDir("../vendor/whit/tracing/android/src")
}
```

Create one box per process-wide [panic reporter](../native.md#local-panic-details).
Forward the reporter's lines, in order, from the generated `WhitLogSink`.
The [Catalog sample](../../examples/catalog/mobile/android/src/debug/java/dev/whit/catalog/CatalogLogBox.kt)
uses a Rust export that installs the app's hook once. A sink must never retain
the activity or call back into Rust.

```kotlin
import whit.tracing.Overlay
import whit.tracing.WhitLogBox

private val box = WhitLogBox()
private val reports = object : WhitLogSink {
    override fun writeLine(line: String) {
        Log.e("Whit", line)
        box.report(line)
    }
}

// In your debug composition, after installing the hook with reports:
Box(Modifier.fillMaxSize()) {
    AppContent()
    box.Overlay()
}
```

Use `box.warning(message)` and `box.error(message)` for explicit developer
messages. Ordinary traces are ignored. Tap the banner for details, previous
reports and the raw stack. **Copy** puts the selected report on the clipboard.
**Hide** dismisses the banner until a new report arrives. **Clear all** forgets
the history. The in-memory limit is 20 reports with up to 128 frames per panic
and 1024 UTF-8 bytes per line. Use sample data because a panic can contain
sensitive information. The overlay needs a running UI and cannot recover a
terminated process.

Try a caught panic in a freshly launched Debug Catalog:

```sh
adb shell am start -S -n dev.whit.catalog/.MainActivity --ez logbox true
```

Add `--ez logboxOff true` on a fresh launch to keep Logcat output without
feeding the overlay. The release app skips installation and does not compile the LogBox sources.
