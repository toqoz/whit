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

## Run the tests

From this directory after `npm ci --ignore-scripts`:

```sh
npx playwright-core install --only-shell chromium
npm test
```

Alternatively set `CHROMIUM` to a local Chromium executable and skip the
browser download. The tests start their own Vite server.
