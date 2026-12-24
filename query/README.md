# Whit Query

Views searching for the same text share a cached result or a single
in-flight read. Each view can keep showing its own previous results
while a new search runs.

[Define a Rust query](rust/README.md#a-rust-query-with-native-bindings) ·
[Use a generated model](rust/README.md#use-a-generated-model) ·
[Write through a command](rust/README.md#write-through-a-command) ·
[Share an editor between screens](#generate-the-model-for-each-platform) ·
[Paging](rust/README.md#bidirectional-paging) ·
[Run the Rust example](rust/README.md#try-it)

## Connect a query and a command

In the [product search example](../README.md#write-once-stay-in-sync),
the query reads `Products` and the rename command writes `Products`.
Give both the same `Arc<Catalog>` and connect them to one change bus per
session.

```rust
let bus = whit_query::changes::ChangeBus::default();
let searches = SearchStore::new(8, catalog.clone());
searches.connect(&bus);
let rename = RenameCommand::new(&bus, catalog);
```

Keep both handles on the session. Run the generated command from the
editor. After a successful rename, the driver reruns the open search in
the background. The new snapshot can arrive after the command returns.
Calling the original Rust function directly bypasses notification.

The [Catalog session](../examples/catalog/src/writes.rs) also uses item
IDs so that other products' detail views stay untouched. Run its test
from the repository root to check the search results before and after
renaming *Tea* to *Coffee*.

```sh
cargo test --locked --manifest-path examples/catalog/Cargo.toml item_write_refreshes_list_and_only_matching_details
```

## Refresh after a SQLite commit

The [SQLite adapter](rust/whit-query-sqlite/README.md) can learn which
tables a query reads or check your declarations against the SQL. The
[library example](rust/whit-query-sqlite/examples/library.rs) adds a book
and shows the new title in an existing search after the transaction commits.

```sh
cargo run --locked -p whit-query-sqlite --example library
```

## Host drivers

The [SwiftUI](../examples/catalog/swift/CatalogView.swift) and
[Compose](../examples/catalog/compose/CatalogList.kt) integrations are
experimental. Their APIs can change. The drivers deliver results through
Swift `AsyncStream` and Kotlin `Flow`.

Use one generated Queries instance per Rust store. Each instance owns a driver. Each driver drains observer tokens, reads complete values on background workers, and sleeps until the next deadline or an explicit wake. The generated methods wake the driver automatically. Stores connected to a session change bus wake automatically after a matching command commits. For changes outside the bus, invalidate the affected keys through the generated Queries instance. If Rust already queued the work, call wake directly.

Generated query drivers default to two concurrent readers per store. Set `parallelism` to 1 for a serial source. The Rust scheduler selects a ready key when a worker runs and admits only one read per key. Each call occupies one worker until completion. Connect stores to the same Rust ChangeBus to share a session-wide concurrency limit. Independent buses receive separate budgets.

The generated paging adapters conflate viewport events and call Rust off the UI thread. A range belongs to the displayed revision. Keep a stable item ID across refreshes. SwiftUI tracks the clipped leading row and adjusts its offset when idle. Compose uses the previous layout and requests its saved index and pixel offset before publishing the replacement. Neither adapter forces offset correction during a fling. Device layout checks are still required.

A generated list accepts `placeholder`, `debounceMs` and `keepPrevious`. Set shared defaults on the Rust query. The Kotlin `observeFilters` API follows a StateFlow without reopening the handle. The Swift model follows changes to its key. Use `isPreviousData` for a former query result and `isPlaceholderData` for a local preview. Neither is authoritative for editing.

## Swift

Use the Swift package or add all files in [swift](swift) to your target. The [example model](../examples/catalog/swift/Reactive.swift) creates a fresh observer for each task lifetime and applies complete values on the main actor. On SwiftUI platforms with Observation support, keep the model in view state and call it from a task.

```swift
TextField("Search", text: $model.key)
    .task { await model.run() }
```

Use a bindable model for the text field. Keep the subscription handle alive while consuming its stream. Terminating the stream detaches the observer. The stream buffers only the newest complete state.

## Kotlin

Add the sources in [Kotlin sources](kotlin/src/main/kotlin/whit/query) and kotlinx-coroutines-core to your target. The [example](../examples/catalog/kotlin/Reactive.kt) accepts a StateFlow of input text and returns a cold Flow. Share it in a view model if multiple views need the same observer.

```kotlin
val searches = SearchQueries(viewModelScope, store)
val results = searches.observe(input, debounceMs = 30u, keepPrevious = true)
    .stateIn(viewModelScope, SharingStarted.WhileSubscribed(), null)
```

The generated rememberQuery extension uses repeatOnLifecycle(STARTED) by default. For manual Flow collection, use collectAsStateWithLifecycle. Cancel collectors before closing the underlying store. Stop the driver when its owner is destroyed. Cancellation detaches the observer even when its last search is still running.

Run the [host checks](../examples/catalog) to exercise both drivers without a mobile SDK.

The caller owns the store. Scope the Queries instance to the view model or session, outside composition. A collector owns its observer handle, and its finally block unsubscribes and closes that handle. Stop collectors, call the generated stop method to join the worker, then close the store. Other views sharing a store continue to run if a single view stops.

## Buffered input

Keep the text field and its IME selection in the native view. An editor can
accept a field change in memory and defer its local write. Use one
[`whit_query::input::Autosave`](rust/whit-query/src/input.rs) per editor.
It tracks progress and deadlines. The editor owns the fields, timer and writer.

`Autosave::default()` waits for a pause in typing. To request a save even
during continuous input, use `Autosave::with_max_wait(Duration::from_secs(2))`.
The earlier of the last edit plus its delay and the first edit plus two
seconds sets the deadline. Starting a write or replacing the buffer resets
the window. Edits during I/O start their own window. A busy writer or command
can delay the actual write beyond the deadline.

- Under the fields lock, update the fields and call `edit(now, delay)`. Wake
  the writer if necessary. A zero delay requests immediate service. Typing
  cannot move an already due write back into the future.
- Serialize writes. After acquiring the writer, recheck admission under the
  fields lock. Call `begin_due(now)` for a timer or `begin()` for a flush.
  If it returns `Some(save)`, take a snapshot under this lock and release the
  fields lock before I/O. The save holds no lock and can move to a worker.
- Finish once with `save.saved()` or `save.failed(retry_at)`. A dropped save
  counts as `failed(None)`, including on unwind. The input stays pending for
  an explicit retry. The owner sets retry deadlines independently of
  `max_wait`. A newer edit supersedes a future retry and keeps its own
  deadline, even when an older save fails. Typing preserves the failure count.
- An accepted command can suspend the timer, use the same writer and call
  `replace()` when it commits a replacement or discard. Recheck `deadline()`
  when releasing the command, including cancellation before execution.

Memory only protects input for the lifetime of its owner. A successful local
transaction is the durability boundary. Use queries for stored values and
record any required outbox work in that transaction.

### Observing an editor

Use [Swift](swift/SnapshotObserver.swift) or
[Kotlin](kotlin/src/main/kotlin/whit/query/SnapshotObserver.kt)
`SnapshotObserver` for an editor that returns complete snapshots both directly
and through a listener. Create one observer per source, subscribe before the
initial read with `start`, and pass immediate replies to `accept`. The source
must give each newer snapshot a higher sequence. Callbacks may arrive on any
thread. Rendering runs on the main actor or the supplied UI scope and skips
stale and duplicate snapshots. Keep local text and selection on an echo.

```swift
let observer = SnapshotObserver<EditorState>(sequence: { $0.sequence }) {
    [weak self] state in self?.render(state)
}
observer.start(read: editor.state) { send in
    let id = editor.addListener(listener: Listener(send))
    return { editor.removeListener(id: id) }
}
observer.accept(editor.edit(text: text))
```

```kotlin
val observer = SnapshotObserver<EditorState>(uiScope, { it.sequence }, ::render)
observer.start(read = editor::state) { send ->
    val id = editor.addListener(Listener(send))
    return@start { editor.removeListener(id) }
}
observer.accept(editor.edit(text))
```

Here `Listener` forwards the application's callback to `send`. Keep the
observer on the model. Call `close()` before releasing the source. Swift also
unsubscribes on deinitialization. See the executable
[Swift](../examples/catalog/swift/Snapshots.swift) and
[Kotlin](../examples/catalog/kotlin/Snapshots.kt) examples.

### Sharing an instance between screens

`SharedPool` keeps one instance per key and releases it when its last user
leaves. Unlike a usual pool, every screen using a key gets the same instance,
and nothing stays behind for later. Give two screens on the same document one
model this way. The pool in [Swift](swift/SharedPool.swift) and
[Kotlin](kotlin/src/main/kotlin/whit/query/SharedPool.kt) follows the same
rules and counts users differently. Keep one pool per account and use it on
the UI thread.

- A key returns the existing instance while it is reusable. Otherwise it gets
  a new one, and screens on the old one keep it until they leave.
- An instance is released once, after its last screen leaves and work that
  outlives the screen finishes. Reopening it before then returns the same one.
- To keep an instance longer, for example with its undo history, the app takes
  a use of its own: a `Lease` from `acquire` in Kotlin, a strong reference in
  Swift.

```swift
let drafts = SharedPool<DraftID, DraftModel> { $0.reusable }

_draft = State(initialValue: account.drafts.using(id) { DraftModel(id) })
```

Swift holds instances weakly, because SwiftUI can run a view's `init` and
discard the result. Keep `DraftModel(id)` cheap and start its work in `.task`.
A running task that captures the model keeps it alive. Release resources in
`deinit`, which can run on any thread. There is no `close()`, because references cannot
be taken back. When the account ends, drop the pool and open later screens
through the next account's. A model still lives until every screen, save and app
reference drops it. If its work must stop at sign-out, stop it in the model or
the source below it.

```kotlin
val drafts = SharedPool<DraftId, DraftModel>({ it.reusable }) { it.close() }

val draft = rememberUsing(account.drafts, id) { DraftModel(id) } ?: return
DisposableEffect(draft) {
    draft.open()
    onDispose { draft.flush() }
}
```

Kotlin counts uses, so a save must count too. `flush` takes a hold before the
screen leaves:

```kotlin
fun flush() {
    val hold = drafts.hold(this) ?: return
    scope.launch(start = CoroutineStart.UNDISPATCHED) {
        hold.use { withContext(Dispatchers.IO) { save() } }
    }
}
```

Use a main-thread scope that outlives the screen. `UNDISPATCHED` matters: a
coroutine cancelled before it starts would never return the hold. When the
account ends, call `close()`.
It refuses new uses with null and ends every `Lease`, the app's included, so
each instance is released at once or, while a `hold` is open, when that closes.

[rememberUsing](kotlin/src/main/retain/whit/query/RememberUsing.kt) keeps the
instance while the Activity is recreated. It uses `retain`, so it needs
Compose 1.10 and `androidx.compose.runtime:runtime-retain`. It is not in the
JVM artifact. Add `kotlin/src/main/retain` to the Android source directories.
If Compose discards the first render after a recreation, the instance is
released once and the next render creates a new one.

See the executable [Swift](../examples/catalog/swift/Pool.swift),
[Kotlin](../examples/catalog/kotlin/Pool.kt) and
[Compose](kotlin/src/retain/kotlin/RetainCheck.kt) examples.

### Generate the model for each platform

An app usually wraps such an editor in a class of its own on each platform:
open it once, listen, hold the text being typed, save on leaving, run
operations. Mark the Rust object and Whit generates that class. The object
stays the owner of the state. The model is the window the screens share.

```rust
#[derive(uniffi::Object)]
pub struct DraftEditor {
    listeners: whit_query::live::Listeners<DraftState>,
    // fields, autosave
}

#[whit_query_uniffi::live_model(Draft)] // generates DraftModel
impl DraftEditor {
    pub fn state(&self) -> DraftState { /* a record with sequence: u64 */ }
    pub fn edit(&self, title: String, pinned: bool) -> DraftState { /* no I/O */ }
    pub fn flush(&self) -> Result<DraftState, SaveError> { /* save now */ }
    pub fn is_closed(&self) -> bool { /* deleted, for example */ }
    pub fn command(self: Arc<Self>) -> Arc<DraftCommand> { DraftCommand::new(self) }
}
```

The mark exports the block, so leave out `#[uniffi::export]`. Only `state` is
required. The model has the parts whose methods exist.

| In Rust | In `DraftModel` |
| --- | --- |
| `state` | `state`, null until opened. A state with a lower `sequence` than the one shown is dropped. |
| `edit` | One settable property per argument, here `title` and `pinned`. Each must be `String` or `bool` and a field of the state with the same name. `base_title` is not a property but [what `title` held before](#generate-the-model-for-each-platform). |
| `flush` | `flush`, which runs on a worker and finishes after the last screen leaves. |
| `is_closed` | `reusable` turns false, so the pool gives the next screen a new model. |
| `command` | `submit`, which captures its input at once and runs to the end after the screen leaves. |

Call `self.listeners.notify(&state)` after each change that a caller did not
get back as a reply, and after releasing your locks. Number the states under
the lock that protects them.

A text field binds to the property. Its own edits come back unchanged, so
selection and IME composition stay. Rust's reply replaces the text only when
it differs: another screen or a pull changed it, or `edit` refused the input
and returned the old text. Do not tidy the text in `edit`.

`edit` receives the whole text, so a field that has not shown another
screen's change yet would erase it. Take `base_title` beside `title` to get
what the field held before the edit. The model fills it in, and screens still
bind to `title`. If it equals the current text, nothing changed in between.

```rust
pub fn edit(&self, base_title: String, title: String, pinned: bool) -> DraftState {
    // ...
    if base_title == fields.title {
        fields.title = title;
    } // else keep the other change, or apply only what was typed to it
```

What to do about a difference belongs to the app. The catalog has
[both policies](../examples/catalog/src/edits.rs). Compare the text, not the
`sequence`, which can rise without a change to the text. After a merge the
field also holds text that no state ever had.

A property can only send what the model held. A field that draws later than
the model, such as a rich text view, calls `editTitle` with its own text from
before the edit: `draft.editTitle(new, from: old)`, in Kotlin
`draft.editTitle(new, from = old)`.

A field bound to the property is not fully covered. After a change from
outside reaches the model, the field shows the old text until the platform
redraws it. Input in that gap is sent with the new text as its base, so it
still replaces the change. The gap ends at the next redraw, also while a
Japanese conversion is open: SwiftUI and Compose then drop the unconfirmed
text and show the change. If losing the change matters, remember the text the
field was drawn from and pass it to `editTitle`, as the Catalog's
[SwiftUI](../examples/catalog/mobile/ios/NoteFieldDemo.swift) and
[Compose](../examples/catalog/mobile/android/src/main/java/dev/whit/catalog/NoteFieldDemo.kt)
fields do. Their tests type on real Japanese keyboards in a simulator and an
emulator.

```swift
let drafts = SharedPool<DraftID, DraftModel> { $0.reusable }

_draft = State(initialValue: account.drafts.using(id) { DraftModel { try core.draftEditor(id: id) } })
// ...
TextField("Title", text: $draft.title)
    .task { await draft.open() }
    .onDisappear { Task { do { try await draft.flush() } catch { account.report(error) } } }
```

```kotlin
val drafts = SharedPool<DraftId, DraftModel>({ it.reusable }) { it.close() }
fun newDraft(id: DraftId) = DraftModel(scope, drafts::hold) { core.draftEditor(id) }

val draft = rememberUsing(account.drafts, id) { account.newDraft(id) } ?: return
DisposableEffect(draft) {
    draft.open()
    onDispose { draft.flush(account::report) }
}
```

The app keeps what differs between apps: the pool and its key, when to flush,
what to do with a failure or an outcome, and anything derived from the state.
Add the last as an extension of `DraftModel`. `source` is the Rust object for
other calls. For stored values of its own, the app wraps the model and puts
the wrapper in the pool.

The Kotlin model uses Compose state, so it is in WhitCompose.kt. The state
must be a record of the component's crate. So must any record, enum, object
or custom type in the command's input. Kotlin needs their names, and follows a
`rename` of them. See the [Rust editor](../examples/catalog/src/notes.rs) and
its [Swift](../examples/catalog/swift/Notes.swift) and
[Compose](../examples/catalog/compose/LiveModelCheck.kt) checks.

## Recovery events

With the `tracing` feature enabled, `whit_query::events` exposes exact
`(target, name)` pairs for [Whit Tracing](../tracing/native.md#release-diagnostics).
`COMMAND_INDETERMINATE` fires once when a generated command catches an
unwind during admission or execution. `CALLBACK_FAILED` records a failed
native wake or model listener. `LISTENER_DETACHED` follows only if it was
still registered and was removed.

## Generated Compose lists

Pass the same stable key to the query and the list. Keep this key function stable for the lifetime of the query. Reconciliation runs on the driver's background dispatcher. A new row reuses an old object only when both its key and Kotlin equality match. Use immutable rows with equality covering everything rendered. Ordinary list queries can omit itemKey to skip reconciliation. Paging requires it. Supply a dedicated LazyListState and do not interleave headers with data rows.

```kotlin
val list = rememberLazyListState()
val page = feeds.rememberQuery(10_000u, list, itemKey = { it.toLong() })
LazyColumn(state = list) {
    items(page.data.orEmpty(), key = { it.toLong() }) { Text(it.toString()) }
}
```

The generated code targets AndroidX Lifecycle 2.9.2 (runtime and runtime-compose), kotlinx.coroutines 1.10.2 and the Compose compiler. The [headless test](../examples/catalog/compose/LifecycleCheck.kt) verifies read tracking, stop, restart and disposal.

## Declarative views

The Swift package at the repository root exposes WhitQuery. Import it in your app with WhitModels.swift. The generator supplies QuerySession and a typed observed factory. The sample check script compiles the adapter sources directly. In a package-based application, import WhitQuery alongside the generated binding module.

- [QueryView](swift/SwiftUI.swift) binds a QueryModel to the view task on iOS 17 or macOS 14 and newer. Create the model once in @State. Change its key to reuse the current subscription.
- [InfiniteQueryList](swift/SwiftUI.swift) uses scroll visibility changes on iOS 18 or macOS 15 and newer. Pass a unique stable ID key path. Earlier systems can use QueryView and report the visible range manually.
- [collectAsQueryState](kotlin/src/main/compose/whit/query/WhitQuery.kt) collects a stable Flow in composition. For lifecycle-aware collection, use presented() directly with collectAsStateWithLifecycle.
- [collectAsLazyItems](kotlin/src/main/compose/whit/query/WhitQuery.kt) takes the same LazyListState and key function used by LazyColumn. The list must contain only data rows. Its source identity must change when the backing store or filter changes.

Both adapters expose the latest value immediately. The loading indicator defaults to a 150 ms delay. A second loading emission within the same read does not restart the timer. Finish or cancel the subscription to clear it. The search example excludes the debounce interval from loading time.

See the working [SwiftUI view](../examples/catalog/swift/CatalogView.swift) and [Compose functions](../examples/catalog/compose/CatalogList.kt). The host tests do not measure pixel offsets. Stable identity lets the platform keep a visible row across replacement, subject to the native layout engine.

## Persisting list positions

For a bidirectional (seekable) query, opt in to positions with a nonzero
schema version in the Rust attribute:

```rust
#[whit_query_uniffi::infinite_query(Directory, cursor = row_key, position = 1)]
```

Enable the `position` feature of `whit-query` in the application crate
(`whit-query = { version = "…", features = ["position"] }`); the generated
code uses its bundled `serde_json`, so the application does not need its
own dependency. The filter must have a
lossless Serde representation and the ordered cursor must implement
Serde Serialize and Deserialize (derive these for custom record/enum
types). Include all filter and sort conditions in the filter type.
Rust serializes the leading row cursor and a structural filter identity
with the query name and version. Increase the version when cursor or
ordering semantics change. By default the query name is the Rust path
(`module_path!()` and the query type), so moving the query to another
module discards saved positions and the list opens at its initial anchor.
Give a stable name to keep positions across such refactors:

```rust
#[whit_query_uniffi::infinite_query(Directory, cursor = row_key, position = 1,
    position_name = "catalog.directory")]
```
 Incompatible, malformed or mismatched
positions are ignored; the ordinary initial anchor is used instead.
There is no requirement for Serde on queries that do not opt in, and
continuation-only forward pagination does not support this feature.

The generator provides a per-query position name and a Compose Saver.
The shared native value holds the Rust-validated token, a platform-local
offset and a display-layout identifier. Use a separate field per list in
a visit. These APIs work with arbitrary application-owned state; neither
Query nor Restore depends on the other.

SwiftUI (apply the normal visit scope and create the model with the
restored filter before its first task runs):

```swift
@RestorableState("search") private var search = ""
@RestorableState("directory-position") private var position: DirectoryPosition? = nil

// Pass the restored search to the generated observed factory.
// Keep that model in @State and update its key as the search changes.
InfiniteQueryList(model, id: \.id, restoring: $position) { row in
    Text(row.name)
}
```

Compose (inside the visit's saveable state provider, when using Restore):

```kotlin
var search by rememberSaveable { mutableStateOf("") }
val position = rememberSaveable(stateSaver = DirectoryPositionSaver) {
    mutableStateOf<DirectoryPosition?>(null)
}
// The old window's list index is not a meaningful restore position.
val list = remember { LazyListState() }
val page = directory.rememberQuery(search, list, itemKey = { it.id.toLong() },
    restoring = position)
LazyColumn(state = list) {
    items(page.data.orEmpty(), key = { it.id.toLong() }) { Text(it.name) }
}
```

The adapters apply the initial cursor once per observer (including a new
observer after a lifecycle restart). They capture a settled user scroll
and attempt to capture a current position when a scene deactivates or an
activity pauses. Loading, placeholder and previous-query windows cannot
produce a checkpoint. Automatic anchor corrections do not themselves
save a new position. An interrupted scroll or unavailable current window
can leave the last saved position intact. Compose tracks drag/fling
interactions, not arbitrary programmatic scrolling. If the saved anchor
is deleted or the layout changed (text size and density; on SwiftUI
also the list width, e.g. rotation or Split View), start at the resolved
row without applying its old offset. Native layout can further clamp
the requested offset.

**Persistence is opt-in, not encrypted.** The cursor token contains the
serialized filter and cursor. It is an identity check, not a secret hash;
do not persist these values or the search field if they contain sensitive
information. Use account-specific visits/owners and separate sources as
usual. Never use a cursor token as authorization.

The [mobile catalog](../examples/catalog/mobile) combines position and
search restoration on both platforms.

## Build the JVM artifact

Use Gradle 8.14.3 and JDK 17 or 21. Run `gradle -p query/kotlin build` from the repository root to create the binary and sources jars under query/kotlin/build/libs. For a local consumer, `gradle -p query/kotlin publishToMavenLocal` installs dev.whit.query:whit-query:0.1.0-SNAPSHOT. The host supplies Compose runtime and foundation. The build compiles against JetBrains Compose Desktop 1.8.2 and does not bundle a UI toolkit. For Android builds that need to compile against a particular Compose BOM, include the `kotlin/src/main/kotlin` and `kotlin/src/main/compose` source directories in the Android module instead.

## UniFFI settings

The generated files never spell your own types, except in
[live models](#generate-the-model-for-each-platform). Swift reads them from
associated types of protocols that UniFFI's declarations satisfy, such as
`SearchStore.WhitKey`. Kotlin infers them from UniFFI's declarations when
you call the factory function, so `SearchQueries(scope, store)` returns
`SearchQueries<String, Row, SearchFailure>`. Write those type arguments
where you name the class in a parameter or property. As a result, any
`uniffi.toml` setting for your own types works as UniFFI applies it: renames,
custom types and their imports, packages of other crates.

Whit reads only the component's `uniffi.toml`, and only the sections for
the languages it generates. The types Whit's macros generate (`…Store`,
`…Command`, `…Invocation`, their snapshots, payloads and outcomes, and `WhitTrace`) must
stay in the bindings. Those whose names the files write must also keep the
names the macros give them; the others, such as Swift's `SearchPhase`, may
be renamed. The object marked with `live_model`, its methods the model uses
and the state's `sequence` and input fields must keep their names too.

| Setting | Effect on the generated files |
| --- | --- |
| Kotlin `package_name` | Used for the generated files. |
| Swift `omit_argument_labels` | Calls and conformances omit labels to match. |
| `rename`, `exclude`, `custom_types` of your own types or of members the files do not use | Followed by inference. Nothing is printed. |
| `exclude` of a Whit type, `rename` of a Whit type whose name the files write, or either for a member, Swift argument label or enum field the files use | Refused (see below). |
| Other UniFFI 0.33 keys | None. Compile the Swift files into the module of the Swift bindings. |

| When | Query build (`--query`, `whit query generate`) | Tracing helpers only |
| --- | --- | --- |
| No `uniffi.toml`, or settings that leave Whit's types alone | Nothing | Nothing |
| A `rename` or `exclude` key names a Whit type or something the files use | Error naming the entry and the item | Warning. That language's helpers are skipped |
| One of your types takes a top-level name the files declare, such as `SearchQueries`, or a name Swift reaches without a module name, such as `QueryDriver` | Error naming both. Rename your type in Rust or with `rename` | Warning. That language's helpers are skipped |
| An unknown key in the section of a generated language | Error. Remove it, or update Whit for a newer UniFFI | Warning. That language's helpers are skipped |
| A value of the wrong type, such as `omit_argument_labels = "yes"`, which UniFFI also rejects | Error | Warning. That language's helpers are skipped |
| A section for another language, such as `[bindings.python]` | Nothing | Nothing |

Your types may take any other name, such as `Flow`, `SideEffect`,
`Duration` or `Dispatch`. The files name everything from outside their
package or module unambiguously: Kotlin imports each name it uses (an
explicit import wins over the package's own types, and the query handle is
imported under another name), and Swift qualifies names from the standard
library and system modules with their module, such as `Swift.Duration` or
`Foundation.DispatchQueue`. Names nested in the generated classes, such as
Swift's `SearchQueries.Store` or Kotlin's type parameters, never hide your
types.

Swift still reaches a few names without a module name: the modules it
qualifies with, the runtime types a query uses (`QueryDriver`,
`ObservedQuery` and the like), and `TaskLocal`, which the `@TaskLocal` macro
expands to. Whit checks the names listed in the generated files and the
runtime sources they use. A pager refers to `QueryPosition` only when it
saves positions. In that case, naming the pager `Query` would generate
`typealias QueryPosition = QueryPosition`, so Whit rejects that name.
An app with only commands may name a type `Subscription`.

The Swift runtime follows the same rules as the generated files, whether you
import the WhitQuery package or compile its sources into the module of the
bindings. In the latter case the runtime's own top-level types also share
that module, and the compiler reports a type of yours with the same name as
a redeclaration. In Swift, the types of every crate in the library count,
since they share the module.

Unknown keys are refused because UniFFI ignores keys it does not know, so a
setting from a newer UniFFI could change the API without Whit noticing.
