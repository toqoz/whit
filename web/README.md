# Whit Web

Experimental TypeScript sources for observing a Rust model from a browser.
[The source contract](whit-web.ts) works without Lit or Wasm.
[The Lit adapter](whit-lit.ts) imports only types. Copy the files you need
into a TypeScript project targeting ES2022. These modules are not published
npm packages.

## Try the example

From the repository root, with Node.js 24, npm and Rust installed:

```sh
rustup target add wasm32-unknown-unknown
cd web
npm ci
npm run build
python3 -m http.server --bind 127.0.0.1
```

Open [the product](http://127.0.0.1:8000/example/). Expand Details and add
a unit of tea. [Rust](example/product.rs) owns quantity and pricing.
[The view](example/product.ts) owns the disclosure. The total is a template
function with no subscription of its own. The example uses an in-memory
Wasm instance and hand-written bindings. Reloading resets it.

## Connect a source once per host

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
return the same instance until its input changes. Keep the model alive outside the view when edits,
history or pending saves must survive removal of the element.

## Accept replies in order

If you already have a Source, use it directly. For a Rust instance that
returns complete snapshots both immediately and via notifications, use
the same sequence rule as [SnapshotObserver](../query/README.md#observing-an-editor).

```ts
const { source, accept } = snapshotSource(initial, s => s.sequence)
```

The owner passes each reply to `accept` and gives the view only `source`.
Use a strictly increasing bigint per instance, including changes to status
alone. Create a fresh source when switching instances. A notification
sequence does not establish which input was accepted or saved.

The owner also manages the upstream listener. Register it before taking
the initial snapshot, buffering replies until the source exists if needed.
The example has only synchronous calls. For asynchronous opening, show
a loading or error view until a model exists, or include those states in
the snapshot type. Read-only previews cannot authorize edits.

## Run the tests

From this directory after `npm ci`:

```sh
npx playwright-core install --only-shell chromium
npm test
```

Alternatively set `CHROMIUM` to a local Chromium executable and skip the
browser download. The browser test serves the example from local files
through Playwright. It needs no running HTTP server.
