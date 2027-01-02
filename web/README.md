# Whit Web

Experimental TypeScript sources for observing a Rust model from a browser.
[The source contract](whit-web.ts) works without a view library or Wasm.
Adapters connect it to [Lit](whit-lit.ts) and [Solid 2](whit-solid.ts), and
neither depends on the other. Copy the contract and the adapter you need into
a TypeScript project targeting ES2022. These modules are not published npm
packages.

## Try the example

From the repository root, with Node.js 24, npm and Rust installed:

```sh
rustup target add wasm32-unknown-unknown
cd web
npm ci --ignore-scripts
npm run dev
```

The page shows one product in Lit and in Solid. Add a unit of tea in one view
and the other follows. Expand Details and only that view opens.

- [Rust](example/product.rs) owns quantity and pricing.
- [The product](example/product.ts) binds it by hand and publishes snapshots.
  It imports no view library.
- [The Lit view](example/lit.ts) and [the Solid view](example/solid.tsx) each
  own their disclosure. In both the total has no subscription of its own.

The example uses an in-memory Wasm instance. Reloading resets it.

Vite serves the example and the tests. The contract and the adapters do not
depend on it. Saving the Solid view updates it in place and keeps the
quantity, which lives in Rust. Saving the Lit view reloads the page. After a
change to the Rust file, run `npm run wasm` and reload.

## Implement a source

```ts
interface Source<T> {
  getSnapshot(): T
  subscribe(changed: () => void): () => void
}
```

A read returns the last complete local value synchronously, even with no
listeners. Keep its identity stable until the next publication. Publish
related values together, then notify. A listener can skip intermediate
snapshots. Use a separate channel for operations that must all be delivered.

Views know only this interface. To move to another view library, replace the
adapter and the views. The source and the Rust model stay as they are.
Keep the model alive outside the view when edits, history or pending saves
must survive removal of the view.

## Observe from Lit

Declare an observation in a Lit host field. Select an existing source
from a reactive property. The host must update when the property changes.
Read the snapshot once in render and pass plain values to child templates.

```ts
readonly item = observe(this, () => this.product)

override render() {
  const s = this.item.value
  return html`Tea × ${s.quantity} ${this.expanded ? total(s.subtotal) : nothing}`
}
```

The controller subscribes before render, switches subscriptions on host
updates and detaches on disconnect. Reconnecting reads the latest value.
Use a stable source for each instance. The selector must be pure and
return the same instance until its input changes. It must always return a
source, so create the host only once there is one.

A host whose `shouldUpdate` returns false keeps its earlier subscription until
it next updates or disconnects.

## Observe from Solid

Call `observe` once in a component. It returns an accessor, like a signal.

```tsx
const item = observe(() => props.product)

return <>
  Tea × {item().quantity}
  <Show when={expanded()}><Total cents={item().subtotal} /></Show>
</>
```

Call Solid's `render` in a file other than the view, as
[the example](example/main.tsx) does. With both in one file, saving it during
development removes the view from the page (`@solidjs/vite-plugin` 3.0.1).

The component runs once. A publication runs again only the expressions that
call `item()`. Put costly work derived from one field in a `createMemo`. The
subscription follows the source selected from props or signals and ends with
the component.

Key a list by a stable field and read each row through its accessor. By
default Solid compares rows by reference, so a changed row gets new elements
and loses focus and typed text.

```tsx
<For each={list().rows} keyed={row => row.id}>
  {row => <li>{row().title}</li>}
</For>
```

Solid applies publications together after the current handler. Until then
`item()` returns the previous snapshot. Call `props.product.getSnapshot()`
in a handler that needs the value it has just changed.

## Accept replies in order

If you already have a Source, use it directly. For a Rust instance that
returns complete snapshots both immediately and via notifications, use
the same sequence rule as [SnapshotObserver](../query/README.md#observing-an-editor).

```ts
const { source, accept } = snapshotSource(initial, s => s.sequence)
```

The owner passes each reply to `accept` and gives the view only `source`.
An exception thrown by a listener does not reach the caller of `accept`. The
browser reports it as an uncaught error, and the other listeners still run.

Use a strictly increasing bigint per instance, including changes to status
alone. Create a fresh source when switching instances. A notification
sequence does not establish which input was accepted or saved.

The owner also manages the upstream listener. Register it before taking
the initial snapshot, buffering replies until the source exists if needed.
The example has only synchronous calls. For asynchronous opening, show
a loading or error view until a model exists, or include those states in
the snapshot type. Read-only previews cannot authorize edits.

## Keep one core for every tab

A core owns an account's data: it reads for subscriptions, applies commands
and writes. [The core](whit-core.ts) takes a `MessagePort` for each tab and
does not know where it runs. [A tab](whit-core-tab.ts) sees a `Source` for
each query and a `Promise` for each command. [The messages](whit-core-protocol.ts)
between them are versioned.

This is the foundation only. The core keeps its rows [in memory](whit-core-memory.ts),
so they end with its worker. It does not sync, and the model behind it is
TypeScript for now. Both files are hand-written until Whit Build generates
them.

```ts
// core.ts, the worker's script
serve(place => startCore({ ...place, build: 3, storage: memoryStorage(), model }))

// in the page
const create = (name: string) => new SharedWorker(new URL('./core.ts', import.meta.url), { name, type: 'module' })
const tab = openTab({ account, host: sharedWorkerHost(account, create) })
const notes = tab.source({ list: '' }, undefined)   // a Source, for observe()
await tab.send({ append: { id, text } })            // resolves once the write is durable
```

### What a tab can rely on

- **One writer.** A core holds the account's Web Lock for as long as it
  lives and touches no data before it has the lock. On start it advances the
  generation stored with the data. Every write checks the generation in its
  own transaction and fails if a later core has started. A core that lost
  the lock and wakes up later cannot write.
- **Only the holder advances the generation.** A core reads the generation,
  asks the lock manager whether the lock is still its own, and then advances
  from the value it read. If it was robbed in between, the advance fails or
  the thief advances past it. A write by the core that holds the lock is
  therefore never refused as stale.
- **A command has one fate.** Each command has an `opId`. In the same
  transaction as the change, the core records that the `opId` was applied
  and with what result. A command it refuses it records as refused before
  it says so. For `retention`, 30 days by default, an `opId` that may have
  been applied is never applied again and never reported as not applied,
  and one that was refused is never applied, whichever tab sends it and
  however often. After that time the core forgets the `opId`, and the same
  one would be a new command. The core drops a record when it is that old,
  to the millisecond, also while it keeps running.
- **A result can go early, the fate stays.** A tab tells the core when a
  result arrived, and the core may then drop the result. It keeps that the
  command was applied. Another tab that sends the same `opId` later gets a
  rejection with `applied: true` in place of the result.
- **A command is sent again until it is answered.** If the core is replaced
  or no reply comes within `timeout`, the tab posts the command again with
  the same `opId`, then after twice as long, and so on. After four copies
  it only asks what became of the command, which applies nothing. Commands
  reach the core in the order of the `send` calls.
- **A command does not wait for ever.** At its `deadline`, 30 times
  `timeout` by default, the promise is rejected with `timeout`. Pass
  `{ deadline }` or `{ signal }` as the third argument of `send` for a
  shorter one or to cancel. Either way `applied` is undefined if a core may
  have the command, and the same `opId` can be sent again later.
- **One call of `send` is applied at most once, whatever the clocks do.**
  The tab stops sending a command again at its deadline, measured both by
  the time of day and by a clock that cannot be set. A tab that slept
  through its deadline gives the command up when it wakes and posts nothing.
  The deadline is at most half of `retention`: `openTab` and `startCore`
  throw otherwise, and a core refuses a tab with a longer deadline than its
  own. The core, for its part, does not apply a copy that arrives more than
  half the retention after the tab first sent the command. It only looks up
  what became of it. Calling `send` again after the retention is a new
  command, as above.
- **A rejection names its `opId`**, also one the tab made. While
  `error.applied` is undefined, send the command again with `error.opId`
  and say that the outcome is unknown, not that nothing was saved.
  [The test page](test/core/tab.ts) does so.
- **A rejection tells what is known.** [A command is](whit-core-op.ts)
  unsent, unknown, applied or refused. `error.applied` is false only for a
  refused one: it never left the tab, the core recorded the refusal, or the
  one core that was ever sent it did nothing with it. It
  is true when the command was applied and its result is gone. It is
  undefined while nobody can tell. Then send it again with the same `opId`.
- **An `opId` you choose may have been sent before.** `send(command)` makes
  a new one, which starts unsent. `send(command, opId)` starts unknown, since
  an earlier tab may have sent it. The tab answers an `opId` that resolved
  with the same result for its next 1,024 commands, and after that the core
  answers for it.
- **A query is read once for all tabs.** The core reads it again after a
  write to a table it declared, and sends the value only to tabs that have an
  older one. A value that did not change is not sent. A snapshot the command
  changed arrives before the command's reply.
- **A source survives its core.** Each snapshot carries the core's generation
  and a sequence. When another core takes over, the source keeps its last
  value until the new core's first snapshot replaces it.
- **Foreground.** The core is in the foreground while any tab is visible,
  and hears from tabs when the network goes and returns (`onEnvironment`).

### When something stops

| What happens | How it is noticed | What follows |
| --- | --- | --- |
| A tab closes | The tab's Web Lock frees | The core drops its subscriptions. It keeps the results of its commands |
| The core ends | The core's Web Lock frees | Each tab connects to a new core, subscribes again and sends unanswered commands again |
| The core holds its lock and does not answer | No reply within `timeout` when the page is shown again | The tab connects again. If that fails it starts a core under another name, which steals the lock and advances the generation |
| A tab is in the background | Not noticed | The core keeps its subscriptions, sends nothing new while it is hidden, and the latest values when it is shown. A slow tab is never disconnected |
| The holder stops answering while another core waits | The waiting core asks again when its tab is shown, and gets no answer to that question. An older claim that arrives late does not count | Its tab starts a core that steals the lock |
| A newer build starts | It announces itself to every core | An old core that holds the account finishes its write, tells its tabs (`outdated`) and releases the lock. One that waits gives up its place. An older build that starts later is told the same, also by the storage |
| The storage refuses a write | The transaction fails | The command is rejected and the tab keeps its input |
| A reply is lost, or the core cannot post it | No reply within `timeout` | The tab sends the command again and checks that the core answers. A core that cannot post a result says that it cannot say, and the tab keeps asking |
| No core answers at all, or every reply is lost | The command's `deadline` passes | Its promise is rejected with `timeout`. `applied` is false if it never left the tab and undefined otherwise |

In WebKit a SharedWorker starts again when the tab that created it closes.
The tabs see this as a core that ended.

`tab.status` is a `Source` of `connecting`, `active`, `elsewhere`, `outdated`,
`failed` or `closed`. Show `outdated` as a request to reload.

### Without SharedWorker

`workerHost` gives each tab a dedicated Worker with the same core. The first
tab holds the account. A second tab gets the status `elsewhere` and refuses
commands, including any it took before it knew, and it takes over when the
first closes. Show that the app is open in another tab.

If the first tab's worker ends while its tab stays open, a waiting tab takes
the account, and the first tab becomes the one that waits. A command it had
sent is rejected with `applied` undefined, and nothing moves it to the new
holder. Keep the input and the `opId`, and send them again from a tab that
holds the account: the command is applied once.

 With `standby: 'read'` on the core, the waiting tab also
reads the stored rows and follows the holder's writes, and `status.readOnly`
is true. The memory storage has nothing to read there, since each worker has
its own.

### Replace the storage

A [`Storage`](whit-core.ts) reports its generation, advances it from an
observed value, reads declared rows and writes them with the generation
check in one transaction: every row or none, also when the write fails
half way. Its callbacks are
synchronous, so a model declares the rows it needs before the transaction
starts and reading any other row fails. Tables whose names start with
`whit.` are the core's. A query or a command that names one, or reads or
writes one, is refused. `memoryStorage()` is the only one
here. [The tests](test/core/disk.ts) put a small IndexedDB disk behind the
same boundary, because a core that is replaced must find what the last one
wrote.

### Limits

Queries, commands, snapshots and results are JSON values: null, booleans,
finite numbers, strings, and arrays and plain objects of those. `NaN`,
`undefined` and a `Date` are not. [One schema](whit-core-protocol.ts)
describes every message, and each receiver passes what arrives through it:
every field is present and of its type, numbers are finite, and sizes are
within the limits. A message that does not fit is ignored. A command with a
body the core cannot take is answered as not handled.

| Limit | Default |
| --- | --- |
| A query or a command, in bytes of UTF-8 JSON text | 1 MiB |
| A snapshot or a result, in bytes of UTF-8 JSON text | 16 MiB |
| Subscriptions of one tab | 1,024 |
| Commands of one tab without a reply, and results a tab remembers | 1,024 |
| Settled commands named in one message | 256 |
| The text of an error | 1,024 characters |

Pass `limits` to `openTab` and `startCore` to change the first five, with
the same values on both. Each is a whole number above zero, and anything
else throws. `timeout`, `holderTimeout`, `deadline` and `retention` must be
finite numbers above zero, and `deadline` at most half of `retention`. A model can add `isQuery` and `isCommand` to
refuse JSON that is none of its own. One that throws refuses. Whit Build is
to generate those.

### Not covered yet

- A core that ends before it first answers a tab is noticed only after
  `timeout`.
- A worker script that never loads is retried every `timeout` without a limit.
- Text being composed and the time of an autosave are not part of the
  messages.
- The tests are scenarios and random schedules, [in one page](test/core/race.ts)
  and [with real tabs and workers](test/core.test.mjs). They sample the
  orders in which cores start, steal, hand over and end, tabs close, replies
  and writes fail or arrive late, records grow old, and commands are sent
  again from any tab. No model check covers all of them.
- The core reads every record to find the old ones. With IndexedDB that
  wants an index on the time and deletion in parts.
- In Chromium a dedicated Worker that is ended while it computes keeps its
  Web Locks until the computation returns. A waiting tab takes over only
  then, or when its own check finds the holder silent.

## Run the tests

From this directory after `npm ci --ignore-scripts`:

```sh
npx playwright-core install --only-shell chromium
npm test
```

Alternatively set `CHROMIUM` to a local Chromium executable and skip the
browser download. The tests start their own Vite server.

[The core tests](test/core.test.mjs) open several pages of [one test page](test/core/index.html)
in one browser profile. `WHIT_BROWSER=webkit` runs them in Playwright's WebKit,
after `npx playwright-core install webkit`. That build is not Safari.

To try the page by hand, run `npx vite` and open `/test/core/` in two tabs.
`?build=2` acts as a newer release and `?host=dedicated` as a browser without
SharedWorker. Web Locks need a secure context, so another device needs HTTPS.
