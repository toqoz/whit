# Whit Build

Build a Rust library and its Swift or Kotlin bindings together. Use the
standalone `whit` binary with UniFFI 0.33, with or without Whit Query.
The same binary runs [Whit Stories](../stories/README.md).

## First build

From the root of this checkout, install with Rust 1.91 or newer.

```sh
cargo install --locked --path cli
cd examples/catalog
whit build host --locked
```

The host command builds a dynamic library for the development machine. It
writes `lib/`, `swift/` and `kotlin/` under
`target/whit/whit-catalog/host/debug`. Cargo's target directory is respected.
The [Catalog checks](../examples/catalog/check.sh) compile native clients
and run them against that library.

Use `--manifest-path path/to/Cargo.toml` from another directory and
`-p package-name` for a virtual workspace. Pass `--release`, `--features`,
`--no-default-features`, `--all-features` or `--locked` as needed. The CLI
uses Cargo's reported artifact filenames, including custom `[lib].name`.

## Release source paths

For each `--release` target, Whit remaps Rust source paths in the app and
its dependencies. The checkout becomes `/workspace`. Cargo's `registry/src`
and `git/checkouts` become `/registry` and `/git`. An unset or empty
`CARGO_HOME` uses the user's `.cargo` directory. Relative paths start at
the component's manifest directory. Whit also maps resolved cache paths
when a symlink points outside the checkout.

The checkout starts at the nearest
ancestor of the Cargo workspace containing `.git` or `vendor/whit/Cargo.toml`,
falling back to the workspace itself. Debug builds keep original paths.

A small offline `cargo check` in a temporary project reads Cargo's effective
flags for that target through the build-script environment. This preserves
target-specific configuration, environment flags and compiler wrappers.
Explicit remaps supplied by the project take precedence.

Remapping covers paths handled by rustc, including source locations in
panics. Other paths can remain in a binary, for example from native code,
independent checkouts, literal strings or build scripts.

## Symbolize a panic

Save the symbols **when you build the release**. A later build of the same
commit can have a different ID or code layout. Whit prints an archive
reminder after the build. Preserve these files outside the build directory
before another build or a CI cleanup replaces them.

| Release build | Keep with the release |
| --- | --- |
| Android | The output's `symbols/<abi>/*.so` for every ABI. With the Catalog Gradle setup this is `core/build/generated/whit/release/symbols/`. Only the stripped copies in `jniLibs/` ship. |
| iOS and macOS | The final app's matching dSYM from the Xcode archive's `dSYMs/` directory. Enable **DWARF with dSYM File** for Release. The Rust static library or XCFramework alone has no final image UUID. |
| Linux host | The output's `symbols/host/*.so`. |

Whit requests line tables when the release profile disables debug info.
Keep symbols private. They can reveal internal functions and paths.
On another machine, copy the matching files and the log from the
[panic reporter](../tracing/native.md#local-panic-details). No source checkout,
network service or platform SDK is needed to decode them. Use a log with
readable `[whit:v2 …]` markers. On Apple platforms, use the dedicated
[panic logging method](../tracing/native.md#apple-system-logs) to keep the markers
readable when OSLog redacts private text.

```sh
whit symbolize --symbols ./symbols < crash.log
whit symbolize --symbols ./MyApp.app.dSYM < crash.log
adb logcat -d | whit symbolize --auto
```

Select a source explicitly. Repeat `--symbols` for additional files or
directories. It never falls back to other locations. Alternatively,
`--auto` searches `./symbols`, `~/.whit/symbols` and each package's
`{android,host}/release/symbols` under `$CARGO_TARGET_DIR/whit` (default
`./target/whit`). For a Gradle directory, Xcode archive, custom target
directory or CI artifact, pass the path directly.

The CLI prints search paths and matched files on stderr. It verifies the
ELF Build ID or Mach-O UUID **and architecture** from the object itself.
It appends names and available file locations to the original frames on
stdout. It accepts identical copies of the matching CPU slice. If their
contents differ, the CLI lists the conflicting files and refuses to choose.

- `component` identifies the binary containing the panic reporter. For
  example, this is often the Rust shared library on Android and the app
  executable on iOS and macOS. Every component build in the log must have matching
  symbols and at least one resolved frame. Some executable code, such as
  linker stubs, may have neither a function name nor a source line. The
  CLI reports these gaps and checks that the PC is within a code section.
- `external` covers other images, including the OS and other app libraries,
  and addresses outside the component such as JIT-generated code.
  Missing external symbols remain visible as `[unresolved: …]` and do not
  fail the command when each component build has been identified and decoded.
  Bad files in a directory produce warnings and the scan continues.
- Add `--strict` to fail on any unresolved frame or scan warning. An invalid
  frame, unreadable explicit input, conflicting symbols, missing component
  build, no frames or only external frames always gives a nonzero exit status.

If Whit reports `component image ID unavailable`, check that the shipped
binary has an ELF Build ID or Mach-O UUID. A bare `<unavailable>` means the
reporter could not capture a usable frame address and image ID. Neither
case can be recovered by searching more symbol directories.

## Android

Install the Android NDK and set `ANDROID_NDK_HOME` or pass `--ndk`. For example,
to build for a phone and an x86 emulator from your library directory, run

```sh
rustup target add aarch64-linux-android x86_64-linux-android
whit build android --abi arm64-v8a,x86_64 --min-sdk 26 --release --out-dir build/whit
```

- Add `build/whit/kotlin` as a generated source root and `build/whit/jniLibs` as
  a JNI library root for that variant. Release libraries are stripped with
  the NDK after reading metadata. Sizes are reported per ABI.
- The defaults are `arm64-v8a` and API 26. `armeabi-v7a` and `x86` also have
  target mappings. Install each corresponding Rust target and NDK compiler.
- [Catalog's Gradle library](../examples/catalog/mobile/android/core/build.gradle.kts)
  runs the CLI for each variant and compiles the generated sources into an AAR.
  The host supplies JNA and compiles the pinned Kotlin adapter sources in
  the native module. See [the app setup](../examples/catalog/mobile) and the
  [direct application check](gradle/tests/android-app).

## iOS

Install the Apple targets and use Xcode on macOS for packaging.

```sh
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
whit build ios --release
whit build ios --target aarch64-apple-ios-sim --out-dir build/simulator
whit build ios --release --xcframework --out-dir build/distribution
```

The default target is an ARM64 device. A single-platform build writes a
static archive under `lib/` and bindings, headers and module maps under
`swift/`. The [Xcode build phase](../examples/catalog/mobile/ios/project.yml)
uses the active SDK, configuration and architectures. For a universal simulator
archive include both `aarch64-apple-ios-sim,x86_64-apple-ios`.

`--xcframework` packages the static device and simulator libraries and FFI
headers. It defaults to ARM64 on both. To include Intel simulators, install
`x86_64-apple-ios` and supply all three triples in one `--target` list.
Compile the generated Swift files beside the XCFramework in your app.
Xcode owns the app build, signing and distribution. Add the `WhitQuery`
and `WhitRestore` products of [Whit’s Swift package](../Package.swift) when
needed; generated Query models already import `WhitQuery` when available.

## macOS

A Mac app links a static library like an iOS app. `whit build host` builds a
dynamic library for tests on the development machine instead.

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
whit build macos --release
whit build macos --release --target aarch64-apple-darwin,x86_64-apple-darwin
```

The default target is Apple silicon. Two targets make one universal archive
under `lib/`. In a Run Script phase `whit build xcode` follows the selected
destination, so one Xcode target can build for iOS and macOS, as the
[Catalog project](../examples/catalog/mobile/ios/project.yml) does. That
phase passes on `MACOSX_DEPLOYMENT_TARGET`. Set it yourself when you build
from a shell, or C code in a dependency can require a newer macOS than your
app. `--xcframework` covers iOS only.

## Native build ownership and revision alignment

Use the native toolchain as the entry point for an app: Gradle/Android Studio
or Xcode. Whit Build owns Rust compilation, binding generation and native
artifacts; it does not invoke Gradle or Xcode to build the application. The
standalone CLI is also useful for host tests and distributing Rust artifacts.

To use the same unreleased Whit revision across languages, keep one pinned
checkout of Whit (for example a Git submodule at `vendor/whit`). Use ordinary
Cargo path dependencies from the component manifest, for example:

```toml
[dependencies]
whit-query = { path = "../vendor/whit/query/rust/whit-query" }
whit-query-uniffi = { path = "../vendor/whit/query/rust/whit-query-uniffi" }
```

Use that checkout for the [Gradle plugin and Kotlin adapter sources](gradle),
its `cliManifest`, and the local Swift package and Xcode build phase. With a
submodule the app repository pins Whit once, and `git submodule update --init` restores the
revision. Cargo still locks other Rust dependencies. This avoids discovering
Cargo's private checkout directories, copying adapter sources, or requiring a
second CLI version pin. The Gradle module or Xcode target declares adapter
sources or libraries and other native dependencies explicitly. The CLI does not manage
native package dependencies, signing, app build settings, or app-specific
checks.

For projects using Git dependencies rather than a shared checkout, install
or build the CLI and native adapters from the same revision explicitly. Whit
Build does not automatically select a CLI revision from `Cargo.lock`.

## Optional configuration

An ordinary UniFFI component needs no Whit metadata. Enable Query models
with `--query` or configure the component once in its Cargo manifest.

```toml
[package.metadata.whit]
query = true
# component = "inventory"  # Rust crate containing the Query declarations

[package.metadata.whit.android]
abis = ["arm64-v8a", "x86_64"]
min-sdk = 26

[package.metadata.whit.ios]
targets = ["aarch64-apple-ios-sim"]

[package.metadata.whit.macos]
targets = ["aarch64-apple-darwin", "x86_64-apple-darwin"]
```

CLI targets take precedence over these lists. In XCFramework mode a configured
target list must include a device and at least one simulator. Query generation
expects the default UniFFI package and type naming and one matching component.
Use `--no-query` for plain bindings or `--no-bindings` for a native library
without UniFFI. For an existing unstripped artifact, run
`whit query generate LIBRARY OUTPUT_DIRECTORY [--component CRATE]` to emit
only the Query models.

## Output contract

Use a **dedicated directory** for each concurrent build. By default each
package, platform and debug/release profile has a separate destination.
Different feature combinations in one profile share that destination unless
you pass separate `--out-dir` values.

Whit reads the compiled metadata of each requested target without loading
the library. A mismatch stops the build before replacing the last output.
Rebuild incompatible APIs into different directories. Generated files belong
to the CLI. Keep handwritten sources outside the directory. The hidden
`.whit-output.json` inventory identifies owned paths, and a sibling
`.<directory>.whit-lock` serializes access by rejecting concurrent writers.

Staging keeps compilation and generation failures out of IDE inputs.
Unchanged files retain their modification times. Stale generated files are
removed, and unknown files cause an error. Directory replacement uses two
renames with rollback. Consumers should wait for a successful command exit.
Reported sizes are library file sizes and deltas from the previous output.
They exclude the app, generated clients, packaging and download compression.
