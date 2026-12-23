# Whit Restore

Keep your native navigation stack and choose which fields to restore.
For example, if the system recreates a product editor, the name you were
typing comes back and the preview starts closed. Neither platform requires Rust.

## [SwiftUI](swift/README.md)

Give each visit its own identity in the window's navigation state. Inside
the visit scope, mark the fields to save in the window checkpoint.

```swift
@RestorableState("name") private var name = ""
@State private var preview = false
```

[Set up the window host](swift/README.md#a-screen-with-two-kinds-of-state) ·
[Try Restore Lab on iOS](../examples/restore/ios/README.md)

## [Jetpack Compose](kotlin/README.md)

Wrap the navigation tree in `RestorationHost(sessionId)` to isolate saved
state by session. Use Compose's own state APIs inside each visit.

```kotlin
var name by rememberSaveable { mutableStateOf("") }
var preview by remember { mutableStateOf(false) }
```

[Navigation 3](kotlin/README.md#navigation-3) ·
[Custom tabs and overlays](kotlin/README.md#custom-tabs-and-overlays) ·
[Try the Android editor](../examples/catalog/mobile/README.md#try-android-restoration)

## What survives?

Open the same product twice and give each visit a different name. Restoring
the window brings back both edits. Dismiss one editor and open the product
again to start a fresh visit.

Closing the window or removing the task can discard its saved state.
Save drafts that must outlive the window in your app's own storage.
