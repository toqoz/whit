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

To exercise the Swift and Kotlin clients ten times each, install the
[Catalog dependencies](examples/catalog/README.md#run-the-contract-checks)
and run the checks with both hosts enabled.

```sh
HOST_CHECKS=both CHECK_RUNS=10 bash check.sh
```

## Packages

- **Rust** — Use path dependencies on [whit-query](query/rust/whit-query)
  and [whit-query-uniffi](query/rust/whit-query-uniffi). [Whit Build](cli/README.md)
  uses [whit-query-bindgen](query/rust/whit-query-bindgen) to generate models.
- **Swift** — Add the [root package](Package.swift) and select WhitQuery,
  WhitRestore or both. Run `swift test` to check restoration.
- **Kotlin** — Run `gradle -p query/kotlin build` for the [JVM library](query/README.md#build-the-jvm-artifact).
  The host supplies a compatible Compose runtime and foundation. Run
  `gradle -p restore/kotlin check jar` for [standalone restoration](restore/kotlin/README.md).

## Measure paging

```sh
cargo bench -p whit-query --bench window
```

The benchmark compares a manual bounded read loop with `Pager` over 10,000
visible-row changes. Both use the same in-memory source, cursor, output type
and margin. The harness checks source reads, total rows and a checksum
before timing. It alternates execution order, discards ten warmups and
reports 100 samples per path.

This measures CPU work in Rust only. Use the [mobile checklist](examples/catalog/mobile/README.md#device-checklist)
to measure input latency, native allocations, FFI copies, rendering and
frame times in an app.
