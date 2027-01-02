# Developing Whit

Run commands from the repository root. The Cargo workspace requires Rust
1.91 or newer. CI runs the Rust checks on that minimum and the latest stable
toolchain. The scripts also use Python 3 and Git.

## Run the checks

```sh
bash check.sh
```

[The script](check.sh) checks migration history, runs the SQLite upgrade
example, and runs formatting checks, Clippy and tests for the main workspace,
Catalog and the OpenTelemetry example. It also builds a standalone UniFFI
fixture with Whit Build. The core tests use explicit timestamps and controlled
completion order. They need no mobile SDK or running network service.
It also tests Whit Sync without its `sqlite` feature and checks that build
for `wasm32-unknown-unknown`, adding that target through rustup.

To exercise the Swift and Kotlin clients ten times each, install the
[Catalog dependencies](examples/catalog/README.md#run-the-contract-checks)
and run the checks with both hosts enabled.

```sh
HOST_CHECKS=both CHECK_RUNS=10 bash check.sh
```

## Run the Mac checks

GitHub's Apple silicon runners are short of capacity and often cancel a job
that waited 15 minutes, so no push or pull request starts the checks that
need one. The Swift checks on macOS took about 25 minutes on the Intel Macs,
so they run here too, and the Check workflow runs Swift on Linux only. Run
them on a Mac before pushing a change they cover.

[ci.yaml](ci.yaml) lists them for [`ci`](https://github.com/toqoz/ci), which
runs them for the commit you have checked out, in a working tree of its own,
and sets a commit status for each.

```sh
nix run github:toqoz/ci                                  # all checks, prints "run 1 queued"
nix run github:toqoz/ci -- --check restore-iphone        # or name the ones to run
nix run github:toqoz/ci -- wait 1
nix run github:toqoz/ci -- logs 1 --check restore-iphone
```

`ci` has one queue for the Mac, and the checks that use simulators take turns,
so they never replace each other's app. To try something that is not committed,
run the command of a check yourself. Nothing keeps it apart from a run of `ci`
or another checkout then, so do not use the same simulator at the same time.

```sh
bash examples/catalog/apps/ios/check-canvas.sh                   # the newest installed iPhone
bash examples/catalog/apps/ios/check-canvas.sh my-iphone         # or one with this name
```

The scripts create a simulator with a name that does not exist yet. They leave
the simulator booted, which saves the next check the start but takes memory.
In `ci.yaml`, only one of the named simulators stays booted at a time. Shut it
down with `xcrun simctl shutdown whit-ci-iphone`, and free its disk space with
`xcrun simctl delete whit-ci-iphone`. The next run creates it again.

| Check | Run it after changing | It covers |
| --- | --- | --- |
| `swift` | `query/swift`, `restore/swift`, `tracing/swift`, `Package.swift`, the Catalog's Swift client, or `stories/ios` and the Swift that Stories generates | The Swift package tests and the Catalog's Swift client, both on macOS with SwiftUI, and the [Stories example](examples/stories) built with Xcode. On Linux, the Check workflow runs the package tests and the Catalog's Swift client without SwiftUI, and runs [tools/test_build.py](tools/test_build.py) in `check.sh`. The `rust` check does that on the Mac, so this one leaves it out |
| `catalog-ios` | The CLI, tracing, Query, or the Catalog component and its iOS app | The Catalog iOS build, dSYM symbolication, the XCFramework and panics recovered from the simulator log |
| `canvas-ios` | `canvas`, `query/swift/SwiftUI.swift`, or the Catalog component and its iOS app | The Canvas UI tests of the Catalog app on an iPhone, and that its list starts at its anchor, stays there after a sync, keeps its rows when its window moves during a drag either way, also with rows of two heights, and stops on rows in order after a flick |
| `input-ios` | `EditBinding`, `FieldText.swift` or the iOS `NoteField` files | A field whose text another screen changes while Japanese is being converted. The Japanese input workflow also runs it on the Intel Mac |
| `input-android` | `rememberEdit`, `FieldText.kt` or the Android `NoteField` files | The same with Gboard on an Android emulator. The workflow also runs it on Linux |
| `restore-iphone`, `restore-ipad` | `restore/swift`, `restore/tests`, `examples/restore/ios` or `Package.swift` | The RestoreLab UI tests on an iPhone and an iPad, one check for each |
| `stories` | `stories` | Both platforms through the installed CLI, the saved iPhone and its cleanup, also with a tall stage (`WHIT_TEST_STAGE`, which only the samples read). Also needs the Android SDK and the Android CLI |

The Whit Build, Whit Restore and Stories workflows run the same scripts on a
Mac when started by hand. Everything else still
runs on Linux and the Intel Mac for every pull request.

### What the Mac checks need

The scripts install none of these except the Rust targets. They use the
selected Xcode and the newest installed simulator runtime, and pin neither.
They last passed with Xcode 27.3 and iOS 27.3.

| Needed | By | Notes |
| --- | --- | --- |
| An Apple silicon Mac, Rust through rustup and Python 3 | All | |
| Xcode 26 or newer with the iOS SDK | `swift` | It builds the Stories example for the simulator but starts none |
| Xcode with an iOS simulator runtime | All but `input-android` and `swift` | iOS 18 or newer. The `restore` checks also run on iOS 17. A new named simulator is an iPhone 17 or an iPad (A16). `stories` has [its own list](stories/README.md#setup) |
| [XcodeGen](https://github.com/yonaskolb/XcodeGen) on PATH | `catalog-ios`, `canvas-ios`, `input-ios`, `restore-iphone`, `restore-ipad` | CI pins 2.49.1 |
| JDK 17 or 21, and an Android SDK with the NDK, the Command-line Tools, `platforms;android-36`, `build-tools;36.0.0`, `emulator` and `system-images;android-35;google_apis;arm64-v8a` | `input-android` | [gradlew](gradlew) downloads Gradle. Set `ANDROID_HOME` unless the SDK is in Android Studio's default location. The check prints the command for a missing image |
| Node.js, npm, Chrome or Chromium, and network access | `stories` | The smoke check prepares Playwright in a temporary directory |
| A JDK and an Android SDK with `platforms;android-36`, `platforms;android-37.1` and `build-tools;36.0.0` | `stories` | Set `ANDROID_HOME`. The example in [examples/stories](examples/stories) needs `android-37.1` |
| `adb` and the [Android CLI](https://developer.android.com/tools/agents/android-cli/download) as `android` on PATH | `stories` | The Android CLI must offer `apksim`. 1.1.17205650 does and 1.1.16919734 does not |

The checks also write outside this checkout.

| Where | By | What |
| --- | --- | --- |
| `~/.gradle` | `input-android` | Gradle itself and the libraries of the build |
| `~/.rustup` | `catalog-ios`, `canvas-ios`, `input-ios`, `input-android` | The `aarch64-apple-ios`, `aarch64-apple-ios-sim`, `x86_64-apple-ios` and `aarch64-linux-android` targets, added on the first run |
| `~/.rustup` | `rust` | The `wasm32-unknown-unknown` target, added by `check.sh` |
| An iPhone simulator named whit-ci-iphone | `catalog-ios`, `canvas-ios`, `restore-iphone` | Created by the first check and left booted, with the Catalog and RestoreLab apps and their UI test runners |
| An iPad simulator named whit-ci-ipad | `restore-ipad` | The same for the RestoreLab app |
| An iPhone simulator named Whit Japanese input | `input-ios` | Created with a Japanese keyboard and deleted afterwards |
| A temporary Android emulator on port 5584 | `input-android` | Created and deleted by the check. Other emulators and devices are left alone |
| `~/Library/Developer/Xcode/DerivedData` | `canvas-ios`, `input-ios`, `restore-iphone`, `restore-ipad` | The build and the test results |
| `~/.android/cli/packs` | `stories` | The apksim pack, about 280 MB, downloaded by the Android CLI on first use |
| `~/Library/Caches/whit/stories` | `stories` | What [Stories keeps](stories/README.md#what-stays-on-your-mac). The check uses and removes its own iPhone |
| `~/.cargo` and `target/` | All | Cargo's registry and build output |

`catalog-ios` ends the Catalog app on purpose, 20 times in the Release fixture,
to check that the panic survives. The fixture detaches its crash port first,
so macOS shows no "Catalog quit unexpectedly" window. Some of the reports
still reach `/Library/Logs/DiagnosticReports`.

### Check the Mac app by hand

`ci.yaml` does not run the UI tests of the Mac app. They need an unlocked
desktop, and macOS can ask for a password before it lets them control the
screen. Run them by hand after changing the CLI, `query/swift`,
`canvas/swift`, `tracing/swift`, or the Catalog component and its Mac app:

```sh
bash examples/catalog/apps/macos/check.sh
```

The script builds a universal Release app and then uses it in a Mac window.
Unlock the screen first, and leave the pointer and the keyboard alone for about
a minute while the tests run. It needs [XcodeGen](https://github.com/yonaskolb/XcodeGen)
on PATH. macOS can ask whether `testmanagerd` may enable the ABC input source.
That is Xcode's test runner typing text.

It adds the `x86_64-apple-darwin` target to `~/.rustup`, and the app and its test
runner keep files in `~/Library/Containers/dev.whit.catalog` and
`dev.whit.catalog.macuitests.xctrunner`.

The Whit Build workflow builds the app on the Intel Mac for every pull request
that changes it, but does not run these tests. Without a run by hand, report
them as unverified.

## Packages

- **Rust** — Use path dependencies on [whit-query](query/rust/whit-query)
  and [whit-query-uniffi](query/rust/whit-query-uniffi). [Whit Build](cli/README.md)
  uses [whit-query-bindgen](query/rust/whit-query-bindgen) to generate models.
- **Swift** — Add the [root package](Package.swift) and select WhitQuery,
  WhitRestore or both. Run `swift test` to check restoration.
- **Kotlin** — Run `./gradlew -p query/kotlin build` for the [JVM library](query/README.md#build-the-jvm-artifact).
  The host supplies a compatible Compose runtime and foundation. Run
  `./gradlew -p restore/kotlin check jar` for [standalone restoration](restore/kotlin/README.md).

## Work on Stories

Run the viewer from this checkout with `cargo run -p whit-build -- stories`.
[build.rs](stories/build.rs) embeds both apps and the browser script, so a
change to any of them needs a new build of the CLI. The tests replace Xcode,
the Simulator and the Android SDK with shell scripts. The second command also
drives the page in Chrome and needs Node.js, npm and network access. It also
runs the Gradle init script on small builds, which needs a JDK.

```sh
cargo test -p whit-stories
cargo test -p whit-stories -- --ignored
```

[CI](.github/workflows/stories.yml) also checks Compose on apksim and an
Android 15 emulator. The `stories` check covers both platforms on one Mac
with the installed CLI, and does the same with the
[example app](examples/stories). Run the workflow by hand to measure startup
times.

The samples build the Stories app on its own with AGP 8. The example adds it
to a build on AGP 9.5 with built-in Kotlin. No check adds it to a build on
AGP 8. For a change to [the app's build script](stories/android/app/build.gradle.kts),
check that too: put the example on its AGP 8 setup from before #125 (AGP
8.12.3 with the Kotlin Android plugin, `compileSdk = 36`), remove its
`gradlew`, and run `whit stories doctor --smoke --only android` in it. The
script also has to compile with AGP 8.9, the last one without minor SDK
levels.

To see how a busy Mac affects the start of apksim, put a load on it, such as
an Xcode build in a loop in another terminal, and launch Android many times
from a directory outside any app.

```sh
whit stories doctor --smoke --benchmark --only android --runs 20
```

The [startup lines](stories/README.md#startup-time) name each failure.

## Measure paging

```sh
cargo bench -p whit-query --bench window
```

The benchmark compares a manual bounded read loop with `Pager` over 10,000
visible-row changes. Both use the same in-memory source, cursor, output type
and margin. The harness checks source reads, total rows and a checksum
before timing. It alternates execution order, discards ten warmups and
reports 100 samples per path.

This measures CPU work in Rust only. Use the [app checklist](examples/catalog/apps/README.md#device-checklist)
to measure input latency, native allocations, FFI copies, rendering and
frame times in an app.

## Check sync scheduling

Read [Verifying state machines](VERIFICATION.md) before changing a state
machine or its model. This section and the next ones describe the current
checks.

[Whit Machine](machine/README.md) runs as a development dependency of
Whit Sync. The workspace tests explore the real Driver with a simulated
clock and a separate history of requests. Run the focused checks with

```sh
cargo test --locked -p whit-machine
cargo test --locked -p whit-sync --lib driver::model -- --nocapture
```

The [Driver model](sync/src/driver/model.rs) covers one account, manual
refresh, foreground or reconnect, successful pushes, and pulls that
succeed, defer or fail transiently. It assumes time advances, available
jobs can start and running jobs complete. It checks the returned job
and wake time, including polls that start nothing. The existing worker,
outbox and randomized tests cover behavior outside this model.

Five [additional models](sync/src/driver/model/scenarios.rs) each explore
one account with manual refresh and new writes, including requests during
a job. Each records obligations from inputs and checks the next poll against
them. A one-second tick advances time. Backoff starts at one tick and caps
at two. The printed counts include self-loops. Exceeding a state budget
fails the test.

| Model | Bounds and obligations |
| --- | --- |
| Push | One delivery deadline, a push retry and a pull retry. Fresh work can start early. An automatic pull retry waits for a failed push, not for a stalled scan. A stalled scan must back off unless another request or deadline permits a job. |
| Outage | One hold and a current or stale connection. An explicit refresh bypasses the hold once. Reconnecting clears it and an old failure cannot restore it. |
| Authorization | Current or replaced credentials. A current refusal blocks work until authorization, even when refresh is pending. An old refusal cannot block new credentials. |
| Completion identity | One previous token and one delivery deadline. Replay the original completion and a late refusal on copies of each state. Both must leave the entire Driver unchanged. Interrupted work must be eligible again. |
| Combined | Every event and outcome above in one graph, with the connection and the credentials replaced independently. A push or sync cut short by an outage, refusal or interruption keeps its failure count and deadline. Reconnecting clears push and pull retries, and a pending pull retry runs at once. Delivery and retry deadlines are owed unless credentials are refused. |

The [Runner model](sync/src/driver/model/runner.rs) drives the real Driver,
Runner and outbox together the way the standard Worker runs a job, so
every report comes from an actual batch. It runs over SQLite, over rows
in memory, and over rows in memory behind awaited transactions. The three
graphs must have the same size: the outbox's decisions, in
`sync/src/lib.rs` and [the scan](sync/src/scan.rs), depend neither on the
store nor on whether it is awaited. Two keys, a scan limit of one and
budgets for writes, delivery and pull faults, a remote removal, a refresh and
a resume. Inputs and one-second ticks can also arrive while a delivery waits
for its reply or a pull runs. A step can also drop a delivery unsettled. A
reference history tracks writes and replies on its own. It checks that no delivery starts before its backoff, no job is
started for nothing at one instant, the Driver is never idle while a write or
refresh is owed, every write is delivered or removed, every refresh pulls, and
the Runner forgets retries of removed rows. A wider configuration with both
scan limits takes about two minutes in release over SQLite, and seconds in
memory:

```sh
cargo test --release -p whit-sync --lib driver::model::runner -- --ignored --nocapture
```

The [worker's thread interleavings](sync/src/worker/shuttle_tests.rs) run
under [Shuttle](https://github.com/awslabs/shuttle) when built with
`--cfg shuttle`, which swaps the worker's mutex, condition variable, channels
and thread for Shuttle's. A completed refresh includes every write committed
before it, a stop during a job waits for the running step and starts no
further step, and a waiter released by a terminal failure already sees it.
The stop test also requires that some schedule lands a stop between two
steps of one job.

```sh
RUSTFLAGS="--cfg shuttle" cargo test -p whit-sync --lib worker::shuttle_tests
```

Progress assumes that time advances while a deadline is pending, eligible
jobs start and running jobs finish. No outcome is guaranteed. Authorization
can stay blocked forever. Once credentials arrive, demand must be served
or encounter a new refusal. Only the original refresh model is compared
with TLC.

Two additional checks are available when changing the scheduling rules.

```sh
TLA_JAR=/path/to/tla2tools.jar python3 sync/model/check.py
python3 sync/model/mutations.py
```

The first command uses Java and [TLC 2.19 from TLA+ 1.7.4](https://github.com/tlaplus/tlaplus/releases/tag/v1.7.4).
It checks the [independent specification](sync/model/Resume.tla) and compares
the initial state and all distinct labeled edges with Rust. The comparison
includes explicit self-loops and excludes implicit stuttering. TLC does
not observe the return value of a poll that starts no work.

The [Sync mutations workflow](.github/workflows/sync-mutations.yml) runs the
second command on Linux with stable Rust for PRs touching the Driver, its
models, the Runner, the outbox's scan and its stores, the Query Store and its pagers, the Canvas Presenter, Whit Machine or that workflow. The
[Sync shuttle workflow](.github/workflows/sync-shuttle.yml) runs the thread
interleavings for PRs touching the worker. TLC remains a local check.

The script uses a temporary copy of the Git-tracked working files.
It checks each baseline, then changes one part of the Driver, the Runner,
the Store or a pager at a time.
Each change must fail the model test for the expected reason. Update the
source fragments if the corresponding implementation moves. Neither check
requires modifying the working tree.

## Check shared query cancellation

```sh
cargo test --locked -p whit-query --test shared_read -- --nocapture
```

The [shared read model](query/rust/whit-query/tests/shared_read.rs) replays
each path on a fresh Store with a fixed clock, one key, at most two observers
and no idle cache. Branches never share a cancellation flag. A returning
observer waits for the cancelled worker to finish. A late success supplies
the value. An interruption must leave a new read eligible without exposing
the error. The test checks admission and the snapshots of all live observers.
It assumes no eventual worker response and makes no claim about key switches
or invalidation.

## Check the Query Store

```sh
cargo test --locked -p whit-query --lib model -- --nocapture
```

The [Store model](query/rust/whit-query/src/model/mod.rs) drives the real Store
with two keys, two observers and an idle cache of one key. One observer keeps
previous data and debounces key switches by a tick. Writes, discards, key
switches, prefetch hints, pauses, failed and panicked reads, ticks and up to
two concurrent reads interleave within budgets. Each branch works on a deep
copy of the Store, and the graph key reads its private state. A read samples
the source when it starts. Every value names its key, the discard epoch and
the source version it saw.

It checks that no value read before a discard is shown after it, a kept
previous value is marked and opted into, an idle observer shows the current
source or a failure no write has overtaken, an error from a cancelled read
stays hidden, every successful read since the last discard is shown even if a
write overtook it, every visible change is notified, a key has one read at a time,
the idle cache stays bounded, only a switch to a key without data, error or
read waits for the debounce, only the interval or another observer's read ends
that wait, and admission agrees with the deadline and pause. Every observer
eventually settles while reads start and finish and time advances. The three small budgets run in CI. A
wider configuration takes about a minute and a half in release:

```sh
cargo test --release -p whit-query --lib model -- --ignored --nocapture
```

The [scheduler model](query/rust/whit-query/src/scheduler/model.rs) runs the
real admission policy for the shared read slots with up to six threads. A
notified thread takes the lock back later, in any order, and may find any
demand or none. It checks that no thread stays asleep while it may run, the
counters match the threads, and only missing values use the reserved slot.

The [Pager model](query/rust/whit-query/src/paging/model.rs) drives the
real Pager the same way over a source of up to seven rows with gaps,
three-row windows and no margin. Up to two observers scroll one or two rows,
switch between two filters and leave, while edits with their refresh,
failed and malformed reads and up to two concurrent reads interleave. It
checks that an idle window is a gap-free slice of the current rows that
contains the leading visible row, every window shown as its own data keeps
that row even while a later write overtakes its read, a shown window never
turns empty, every successful read that has that row is shown, a shift seeks a visible row rather than the head, restoration points at that row or its
successor, a scroll to an edge row moves the window, a position is offered
only for a settled window, a malformed read never replaces a window, every
visible change is notified, and every observer eventually settles. The
`--ignored` command above also runs its wider configuration of about 1.3
million states, which takes about four minutes.

The [ForwardPager model](query/rust/whit-query/src/forward/model.rs) does the
same for continuation tokens with two-row pages and a history of two pages,
adding discards. It checks that every successful read of the head is shown,
even one a later write overtook, a settled window is a gap-free run of the
current rows, rows stay ordered, the history stays bounded, a discard clears
every window and a read begun before it never shows, a malformed page never replaces a window, every visible change
is notified, and every observer eventually settles.

## Check the shared pool

```sh
./gradlew -p query/kotlin build
```

The [pool check](examples/catalog/kotlin/Pool.kt) runs the real Kotlin
`SharedPool` through every order of up to eight steps on one key: a screen
opens or leaves, a save starts or ends, the instance becomes unusable and the
account closes. A plain list of who uses what is the reference. It checks that
an instance is released exactly once, as soon as nobody uses it, and that a
screen gets the existing instance while it is reusable. It covers no second
key, no failing callback and no other thread. The
[Compose check](query/kotlin/src/retain/kotlin/RetainCheck.kt) runs
`rememberUsing` in real compositions on Compose 1.10, with a retained store in
place of a recreated Activity. The Swift pool has examples only.

## Check the text a field shows

```sh
./gradlew -p query/kotlin check
bash examples/catalog/check.sh swift
cargo test --manifest-path examples/catalog/Cargo.toml edits
```

The [Kotlin](examples/catalog/kotlin/FieldTextCheck.kt) and
[Swift](examples/catalog/swift/FieldTextCheck.swift) checks run `FieldText`
through every order of a few steps: typing, an outside change, a refusal, a
redraw, and an operation of the field whose text and completion arrive in
either order. No outside change may be lost, no later input stay refused, and
the field's own operation is drawn once. The first command also types into a
[real Compose field](query/kotlin/src/fields/kotlin/FieldCheck.kt). The Rust
test explores typing in two fields at once under both
[policies](examples/catalog/src/edits.rs) for text typed over an old version.

These use no keyboard. The `input-ios` and `input-android` checks convert
Japanese text on the platforms' own keyboards while another screen changes
the text, which no other check covers.

## Check Canvas delivery

```sh
cargo test --locked -p whit-canvas --lib model -- --nocapture
```

The [Presenter model](canvas/src/model.rs) drives the real Presenter with one
slot that is at one of two places or absent, two scopes, two viewport sizes
and no viewport. The application moves the slot, the host adopts or discards
the frame it holds, replies a second time, reconfigures, reports the same
configuration again, detaches and reconnects, and one pointer goes down on the
adopted frame or on the candidate and is released or cancelled. The
application can also stop all input, and it can name an operation that is not
the held one. Nothing is budgeted: revisions only grow, so the graph keeps
their roles and closes at 1,082 states.

The reference is what the host was handed and what it adopted. It checks that
the host never holds two candidates, an unchanged slot is not offered again, a
reply or a new scope, viewport or connection returns the frame that is due at
once, every frame carries the current scope, a newer revision and the current
slot, a late reply or an unchanged configuration changes nothing, input sees
the layout of the adopted frame and of a current candidate and of no other,
and a pointer lasts exactly until it is released, cancelled or stopped, the
scope or viewport changes, the host reconnects, a scene without its slot is
adopted or the frame it went down on is discarded.

It does not drag. Of the frames that input must no longer see, it probes the
last one decided and the last one replaced. The [contract
tests](canvas/tests/contract.rs) cover the latched origin of a drag,
overlapping slots and exact edges.

## Check restoration saves

The [SavePolicy model](restore/tests/SavePolicyModelTests.swift) runs with
`swift test`. It drives the real Swift policy through every order of up to
four changes (fields, navigation and navigation that cannot be encoded),
flushes, write outcomes, late timers and closing within nine ticks. Each step
must start the write, set the timer and report the result that the
[README](restore/swift/README.md#saving-changes) promises, and a change is
never left without a write or a timer until one write has attempted it.
