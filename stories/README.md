# Whit Stories

See the SwiftUI and Jetpack Compose versions of a component side by side
and use both from one browser page. The pixels come from a real iOS
Simulator and a real Compose runtime. Your clicks and drags go to them as
touches.

Stories is a development tool for Apple silicon Macs. The Compose side also
runs on x86_64 Linux. It shows the components of your own app, or a few
samples to try it out.

## Start

From the root of this checkout, install the [Whit CLI](../cli/README.md#first-build)
and check your setup.

```sh
cargo install --locked --path cli
whit stories doctor
whit stories
```

Open the printed address in one Chromium tab. Stop with Ctrl+C. Stories
shuts down its iPhone and removes the Android instance. A forced exit can
leave them running.

| Show | Command |
| --- | --- |
| iOS and Android | `whit stories` |
| One platform | `whit stories --only ios` or `--only android` |
| Android 15 in an emulator | `whit stories --emulator` |
| A temporary iPhone | `whit stories --only ios --fresh` |
| Delete the saved iPhone | `whit stories clean` |

If one platform fails to start, the page says so and the other stays usable.

## Show your own components

Your components stay where they are, in a Swift package and in Gradle
library modules. Add three files next to them. None of them ships with your
app, and your app does not depend on Whit.

`stories.toml` in the root of your app says where everything is. Leave out a
platform that you do not have.

```toml
[ios]
stories = "ios/Stories"
package = "ios/DesignSystem"
products = ["DesignSystem"]

[android]
stories = "android/stories"
project = "android"
modules = [":design-system"]
```

The Swift files in `ios/Stories` register the components.

```swift
import DesignSystem
import SwiftUI

@MainActor let stories = [
    Story("rating", "Rating") { RatingStory() },
]
```

So do the Kotlin files in `android/stories`. Wrap a component in your theme
if it needs one.

```kotlin
package stories

import dev.whit.stories.Story

val stories = listOf(
    Story("rating", "Rating") { AppTheme { RatingStory() } },
)
```

Run `whit stories` anywhere in your app. The same ID puts two components side
by side. If only one platform has it, the other side says so. An ID is
lowercase words joined by hyphens. The [example](../examples/stories) has all
of this.

The row under the title switches stories in the running apps. **Reset**
starts the current one again with fresh state. The address keeps your
choice across a reload. Start again to see a change. There is no live reload.

- **iOS** — Xcode builds your package with its resources, macros and
  dependencies. A component must be `public`. If the package uses a macro
  from another one, enable it in Xcode once, as for any build from the
  command line. Xcode resolves the dependencies for this build alone, so
  they can be newer than the versions that your app has pinned. Dynamic
  libraries are not supported yet.
- **Android** — Your own Gradle build gets one more module for the time of the
  build. The components use your plugins and your Compose version, which must
  be 1.7 or newer. The root build script must know the Android application
  plugin. Product flavors are not supported yet.
- Each story gets a 320 × 192 stage. Other sizes and editable properties are
  not supported yet.

## Setup

`whit stories doctor` checks all of this and suggests fixes. It installs
nothing and starts no device.

- **iOS** — Xcode with an iOS 26 or 27 simulator runtime for iPhone 17.
  Select Xcode with `DEVELOPER_DIR` if needed.
- **Android** — JDK 17–25, an Android SDK, for the samples with
  `platforms;android-36` and `build-tools;35.0.0`, and the [Android CLI](https://developer.android.com/tools/agents/android-cli/download)
  as `android` on PATH. Set `ANDROID_HOME` unless the SDK is in Android
  Studio's default location on macOS.

Android runs in **apksim**, an experimental Android CLI pack that starts
the app as a local process with no virtual device. Stories enables it for
its own process, and the first launch can download it. Stories relies on
the instance layout of Android CLI 1.1.17205650, so a newer version may
need changes here. Use `--emulator` for system services, Activity lifecycle
and Android 15 itself. That route needs these packages, with `x86_64` in
place of `arm64-v8a` on Linux.

```sh
sdkmanager "platform-tools" "emulator" "system-images;android-35;default;arm64-v8a"
```

The iOS side uses private Simulator interfaces from the selected Xcode in a
separate Mac process. The app itself uses public UIKit and SwiftUI. An Xcode
update can break this until Stories catches up.

## What stays on your Mac

- **The saved iPhone** — Stories creates one iPhone and reuses the installed
  app while its sources and Xcode are unchanged. It shuts the phone down on
  exit and never touches your other simulators. Its record is in
  `~/Library/Application Support/whit/stories/ios`. Set
  `WHIT_STORIES_IOS_CACHE` to an absolute directory to use another one.
- **Sources and builds** — The CLI unpacks the viewer in
  `~/Library/Caches/whit/stories` (`~/.cache/whit/stories` on Linux) and
  keeps build products there. You can delete it at any time. Your Gradle
  modules build in their own directories, as they do for your app.

If a forced exit leaves the saved iPhone running, shut it down in Xcode or
with `xcrun simctl shutdown` before the next start.

The page and both connections listen on the loopback interface under
unguessable addresses. The Android session token is visible to other local
processes, so use Stories on a machine you trust.

## Check a real session

```sh
whit stories doctor --smoke
```

This starts both apps, opens the page in Chrome and shows every story of your
app. It fails if a component does not build or draws nothing, and verifies
that the devices are gone at the end. Set `WHIT_STORIES_SCREENS` to a
directory to keep a picture of each story. The check needs Node.js 22+, npm
and Chrome, and uses a temporary iPhone.

Outside your app the same command checks Stories itself with the samples. It
uses and resets each one, compares the pixels, overlaps two touches and
checks that one side never changes the other.

If an iOS check fails, look at the UIKit events it prints. They show each
contact (`B`, `M`, `E`), a requested redraw (`R`) and each draw (`D`) of the
pad. For other stories they show the request (`Q`), the added component (`V`)
and the end of its first commit (`P`).

When a touch changes no pixel for 250 ms, the Mac host sends the latest move
once more if UIKit never got it, or asks for one redraw. It never repeats a
press or a release.

## Startup time

Seconds to the first press visible in Chrome, on one Apple silicon Mac with
Xcode 27.3 and iOS 27.2, averaged over two trials in December 2026.

| iPhone | Seconds |
| --- | ---: |
| Restarted, app reused (the normal launch) | 7.96 |
| Restarted, app installed again | 24.93 |

After a restart, iOS lists every installed app again before it accepts an
install. That took 16 to 18 seconds here, so Stories reuses the app whenever
it can. Booting and launching account for about 6.5 seconds of the normal
launch. Stories does not keep the phone running between sessions.

Measure several launches on your own machine, one platform at a time.

```sh
whit stories doctor --smoke --benchmark --only ios
whit stories doctor --smoke --benchmark --only android
```

Each `[startup]` line gives seconds from the start of a launch, without the
Android build. On iOS, `install` creates an iPhone and installs the app, and
each `reuse` is a normal launch with both. The benchmark deletes its iPhone.

## How it works

`whit` contains this directory. It builds what changed, starts both apps and
serves the [page](web/app.js) from one process. A [bridge](src/bridge.rs) per
platform passes the newest complete frame to the page and touches back. A
slow page skips frames instead of falling behind.

- **[iOS](src/ios/mod.rs)** — A [Mac host](ios/Host.m) reads the stage from the Simulator's
  display and sends touches through its input service. Commands reach the
  [app](ios/LivePad.h) through a pipe in its container.
- **[Android](src/android/mod.rs)** — The [app](android/app/src/main/java/dev/whit/stories/StoryActivity.kt)
  captures its own stage and dispatches touches in its own window.

Popups, the keyboard, several fingers on one component and rotation are
outside the stage and not supported.

The measurements behind this design, including input latency, idle cost and
capture methods, are kept with their code [at the commit that preceded this
directory](https://github.com/toqoz/whit/tree/e76fc8c9506333c4cd251873e5db64166b046c9a/experiments).
