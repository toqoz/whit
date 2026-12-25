# Whit

**Native everywhere.**

Build local-first apps with a shared Rust core, SwiftUI on iOS and
macOS, and Jetpack Compose on Android.

## Write once. Stay in sync.

Rename *Tea* to *Coffee* in the editor. An open search for `Cof` now
shows *Coffee*, without a refresh call in Swift or Kotlin.

```rust
use whit_query_uniffi::{command, query};

#[query(Search, reads = [Products])]
fn search(db: &Catalog, prefix: String) -> Result<Vec<Product>, Error> {
    db.search(prefix)
}

#[command(writes = [Products])]
fn rename(db: &Catalog, input: Rename) -> Result<(), Error> {
    db.rename(input)
}
```

[Connect the query and command](query/README.md#connect-a-query-and-a-command)
in one session. When the command succeeds, Whit reruns active queries
that read `Products`.

## The toolkit

| Feature | What it does |
| --- | --- |
| [**Query**](query/README.md) | Turn Rust functions into observable SwiftUI and Compose models. |
| [**SQLite**](sqlite/README.md) | Track which tables your SQL reads and changes. |
| [**Sync**](sync/README.md) | Save an edit and queue it for delivery in one transaction. |
| [**Restore**](restore/README.md) | Choose which screens and fields survive app recreation. No Rust required. |
| [**Tracing**](tracing/README.md) | Follow a tap from the native UI through Rust to SQL. |
| [**Canvas**](canvas/README.md) | Place native views between drawing commands. Experimental. |
| [**Stories**](stories/README.md) | Compare and use SwiftUI and Compose components side by side in a browser. |
| [**Web**](web/README.md) | Observe local snapshots in TypeScript, with optional Lit and Solid adapters (experimental). |
| [**Build**](cli/README.md) | Build a Rust library and generate matching Swift or Kotlin bindings. |

## Get started

[First build](cli/README.md#first-build) ·
[iOS, macOS and Android samples](examples/catalog/mobile/README.md) ·
[Development](DEVELOPMENT.md)

## License

Choose the [MIT License](LICENSE-MIT) or the [Apache License, Version 2.0](LICENSE-APACHE).
Third-party dependencies retain their own licenses.
