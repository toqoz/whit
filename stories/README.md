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
| Android 16 in an emulator | `whit stories --emulator` |
| A temporary iPhone | `whit stories --only ios --fresh` |
| Delete the saved iPhone | `whit stories clean` |

If one platform fails to start, the page says so and the other stays usable.

## Show your own components

Write a component twice and its stories once. The SwiftUI and the Compose
version are native code, next to each other. The stories are in Rust, and
Stories writes the Swift and Kotlin that shows them.

```text
stories.toml
ui/
  Package.swift          the Swift package of your iOS app
  build.gradle.kts       a Gradle module of your Android app
  components/
    Rating.swift
    Rating.kt
  stories/
    Cargo.toml
    main.rs
    rating.rs
```

A story is a component with its arguments. The type has the name of the
native component.

```rust
// ui/stories/rating.rs
use whit_story::{Component, Story, story};

#[derive(Component)]
struct Rating {
    #[bind]
    value: i32,
}

pub fn stories() -> Vec<Story> {
    vec![
        story("Unrated", Rating { value: 0 }),
        story("Three stars", Rating { value: 3 }),
    ]
}
```

`main.rs` lists the components.

```rust
mod rating;

fn main() {
    whit_story::export([rating::stories()]);
}
```

The package needs only one dependency, here from a checkout of Whit.

```toml
[package]
name = "ui-stories"
edition = "2024"

[[bin]]
name = "stories"
path = "main.rs"

[dependencies]
whit-story = { path = "../../vendor/whit/stories/story" }
```

If you pin Whit like this, as a submodule or another checkout, start Stories
from the same checkout, so that the viewer and `whit-story` agree. Run this
from the root of your app, or give the path to the checkout from where you
are.

```sh
cargo run --locked --manifest-path vendor/whit/Cargo.toml -p whit-build -- stories
```

`stories.toml` in the root of your app says where everything is. Leave out a
platform that you do not have.

```toml
stories = "ui/stories"
ios = "ui"
android = "ui"
```

Run `whit stories` anywhere in your app. The row under the title switches
components, and the one below it their states. **Reset** starts a story again.
The address keeps your choice across a reload. Start again to see a change.
There is no live reload yet.

The [example](../examples/stories) has all of this. None of it ships with
your app, and your components do not depend on Whit.

### Arguments

Both versions of a component take the same arguments under the same names. A
change in only one of them stops the build.

| Rust | Swift | Kotlin |
| --- | --- | --- |
| `count: i32` | `count: 12` | `count = 12` |
| `#[bind] value: i32` | `value: $value` | `value = value, onValueChange = { value = it }` |
| `on_close: Action` | `onClose: {}` | `onClose = {}` |
| `tone: Tone`, an enum | `tone: .danger` | `tone = Tone.Danger` or `Tone.DANGER` |
| `item: Item`, a struct | `item: .init(id: 1)` | `item = Item(id = 1)` |
| `note: Option<String>` | `note: nil` | `note = null` |

- The fields follow the order of the Swift initializer. Leave out an argument
  that has a default.
- Kotlin gets the type that you name in Rust, such as `Long` for `i64` or
  `Float` for `f32`. Swift gets a literal, so your component can take an `Int`,
  a `Double` or a `CGFloat`.
- Your enums and structs derive `Arg`. A `Vec` is a list.

### When the two differ

- **Different arguments** — Put a small `RatingStory` view in
  `ui/stories/RatingStory.swift` and `RatingStory.kt` that calls each version
  in its own way. It is a component like any other, so its story names it. If
  that feels forced, you have two components. Give each its own.
- **On one platform only** — Add `#[component(ios)]` or
  `#[component(android)]` to the Rust type. The other side says that it has no
  such story.
- **A theme** — A view with the name `Stage` in `ui/stories/Stage.swift` and
  `Stage.kt` goes around every story.

### Your build

The components can also stay in separate directories. Then `ios` and `android`
name two of them, such as `ios/DesignSystem` and `android/design-system`.

- **iOS** — Xcode builds your package with its resources, macros and
  dependencies. A component and its initializer can be `internal`. If the
  package uses a macro from another one, enable it in Xcode once, as for any
  build from the command line. Xcode resolves the dependencies for this build
  alone, so they can be newer than the versions that your app has pinned.
  Dynamic libraries are not supported yet.
- **Android** — Your own Gradle build gets one more module for the time of the
  build. If your settings file does not include the module of your components,
  under any name, Stories adds that too, as `:whit-components`. Gradle prints
  a line about it when it reads your settings, but not when it reuses its
  configuration cache. Your IDE does not see a module added this way. Stories
  stops if your settings already use `:whit-components` or `:whit-stories` for
  another directory. The components use your plugins and your Compose version,
  which must be 1.7 or newer. The root build script must know the Android
  application plugin. Stories finds `settings.gradle` above the module or in a
  directory beside `stories.toml`. Add `gradle = "path"` if it is somewhere
  else. Product flavors are not supported yet.

  That module depends on yours as on a library, and only your `api`
  dependencies reach it. If `Stage.kt` or the arguments of a component use a
  type from a library, such as `MaterialTheme`, add that library with `api`
  rather than `implementation`.
- **A step before the build** — If your components need sources that a
  command generates, such as bindings, name that command for each platform.
  Stories runs it in the directory of `stories.toml`, without a shell, each
  time just before it builds that platform. If it fails, that platform does
  not start.

  ```toml
  [prebuild]
  ios = ["make", "ios-bindings"]
  android = ["make", "kotlin-bindings"]
  ```

  With both platforms the two commands run at the same time, so they must not
  write the same files. A path such as `./gen.sh` is in the directory of
  `stories.toml`. For shell syntax, run a shell, as in
  `["sh", "-c", "make gen && ./post.sh"]`. Stories stops anything that the
  command leaves running in the background.
- **Generated Kotlin** — Stories reads your Kotlin sources to find the
  package of each component and argument type, and skips `build/`
  directories. If a type is in sources that a build generates, list their
  directories, relative to `stories.toml`. Stories only reads them, because
  your module compiles them. Generate them with `[prebuild]` above, as they
  have to exist before Stories reads them. Like `android`, the key goes above
  `[prebuild]`, or TOML puts it in that table.

  ```toml
  android = "ui"
  kotlin_sources = ["ui/build/generated/source/uniffi/debug/kotlin"]

  [prebuild]
  android = ["make", "kotlin-bindings"]
  ```
- **A component that is not public** — The stories reach the `internal`
  declarations of your package or module, as its tests do. Stories imports
  your Swift package with `@testable`, which its Debug build allows, and
  compiles the stories as a friend of your Gradle module. A binary target
  cannot be testable, so only its public declarations work. Your own Swift
  files beside the stories, such as `Stage.swift`, need `@testable import`
  themselves to use an `internal` declaration. Kotlin files need nothing.

  For a `private` component, put a wrapper in the same file and name the
  wrapper in the story, as for different arguments above. In Swift the
  wrapper can stay out of your release builds inside `#if DEBUG`. In Kotlin
  it remains in them. A component in the target of the app itself, outside a
  package or a library module, has to move into one first.
- **Locale and time zone** — Both apps start in `en-US` and `UTC`, so that
  text and dates match on both sides. This includes the iPhone and the
  emulator, whose own settings Stories does not use. Set others for the whole
  session. `locale` is a language tag, and `timezone` a name from
  `/usr/share/zoneinfo`.

  ```toml
  [device]
  locale = "ja-JP"
  timezone = "Asia/Tokyo"
  ```
- **The stage** — Every story gets a stage of 320 × 192 points. Set another
  size for the whole session as `[width, height]`, from 64 × 64 up to
  360 × 640, which fills the display of apksim. Like `android`, the key goes
  above any table. Editable arguments are not supported yet.

  ```toml
  stage = [240, 400]
  ```

## Setup

`whit stories doctor` checks all of this and suggests fixes. It installs
nothing and starts no device. Your own stories also need Cargo.

- **iOS** — Xcode with an iOS 26 or 27 simulator runtime for iPhone 17.
  Select Xcode with `DEVELOPER_DIR` if needed.
- **Android** — JDK 17–25, an Android SDK, for the samples with
  `platforms;android-36` and `build-tools;36.0.0`, and the [Android CLI](https://developer.android.com/tools/agents/android-cli/download)
  as `android` on PATH. Set `ANDROID_HOME` unless the SDK is in Android
  Studio's default location on macOS. Your own components need the platform
  of their `compileSdk`, including a minor or extension level such as 37.1.
  Gradle runs from the `gradlew` beside your settings file. Without one,
  Stories brings Gradle 9.3, which runs AGP 8 but not AGP 9.5 or later.
  Those need Gradle 9.6, which no longer runs AGP 8.

Android runs in **apksim**, an experimental Android CLI pack that starts
the app as a local process with no virtual device. Stories enables it for
its own process, and the first launch can download it. Stories relies on
the instance layout of Android CLI 1.1.17205650, and on macOS on how it names
the socket of the app: `/tmp/ds-abs-PID-HASH.sock`, with the FNV-1a hash of
the socket's name. A newer version may need changes here. Use `--emulator` for system services, Activity lifecycle
and Android 16 itself. That route needs these packages, with `x86_64` in
place of `arm64-v8a` on Linux.

```sh
sdkmanager "platform-tools" "emulator" "system-images;android-36;default;arm64-v8a"
```

Set `WHIT_ANDROID_API` to `34` or `35` to use the `default` image of an older
Android instead.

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
  keeps build products there, for each app in its own directory under
  `projects`. Nothing removes the directory of an app that you no longer have,
  so delete it when you need the space. You can delete all of it whenever
  Stories is not running. Your Gradle
  modules build in their own directories, as they do for your app.
- **In your app** — Stories leaves build products next to your sources: a
  `.build/` directory in the Swift package that `ios` names, from reading the
  package, and `target/` and `Cargo.lock` in the package of your stories,
  unless it belongs to a Cargo workspace. Ignore them with your other build
  products.

  ```gitignore
  # The Swift package
  ui/.build/
  # The package of the stories
  ui/stories/target/
  ui/stories/Cargo.lock
  ```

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
pad. `T` and `U` are a press and a release in any view. For other stories
they show the request (`Q`), the added component (`V`) and the end of its
first commit (`P`).

When a touch changes no pixel for 250 ms, the Mac host sends the latest move
once more if UIKit never got it, or asks for one redraw. It never repeats a
press or a release. It holds a release back until the app has shown the press
for a frame, for at most 2 seconds, because a switch ignores a tap that begins
and ends in one frame.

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

Add `--runs 20` to launch 20 times. A failed launch does not stop the
benchmark. Its line names the failure and the last line counts them.

| Failure | Meaning |
| --- | --- |
| `anr` | apksim ended the app as unresponsive before its first view |
| `exited` | apksim stopped for another reason before the first view |
| `other` | Anything else, such as a missing frame or press |

Only apksim reports the first two, so iOS and the emulator report every
failure as `other`. After an `anr`, a line from apksim says how long the main
thread did not respond and what it was running (`main_top`).

With apksim, `warmup` and `warmed` mark the start and end of the app's first
touch, which it sends to itself before anyone waits, and `bounds` its first
view.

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
