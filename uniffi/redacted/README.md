# Keep unexpected errors local to Rust

UniFFI normally includes a panic message in the foreign exception. A Rust
panic hook runs before UniFFI catches the unwind. Silencing that hook
alone leaves the exception unchanged.

To opt out for a component, replace its direct `uniffi` dependency with
this alias. Keep using the standard macros and binding generator.

```toml
[dependencies]
uniffi = { package = "whit-uniffi-redacted", path = "../vendor/whit/uniffi/redacted" }
```

Synchronous exports also use the [bounded wait for panic delivery](../../tracing/native.md#when-swift-or-kotlin-can-terminate-after-an-unwind).
It works with a reporter from the same checkout. Async completion still
filters unexpected messages and has no delivery wait.

Redaction applies in **all profiles** to scaffolding generated in that component.
The adapter keeps UniFFI's `UnexpectedError` status but releases its message
buffer before returning to foreign code. Kotlin and Swift use their built-in
"Rust panic" fallback. This also covers unexpected argument conversion
errors. Success, declared errors and cancellation retain their original
meaning. A non-throwing Swift call using `try!` can still terminate.

- Configure [local panic reporting](../../tracing/native.md#local-panic-details)
  separately. You can keep details in the developer console while excluding
  them from native exceptions. A previous hook may print them too.
- Keep UniFFI's `ffi-trace` feature disabled across the dependency graph
  when output must stay private. It can print the message before filtering.
- This does not filter declared error data, logs, OS crash dumps or other
  components. Choose user-facing messages explicitly.

The dependency is pinned to UniFFI 0.33.0. On upgrades, review the paths
used by its macro expansions and the foreign fallback for an empty buffer.
[ABI tests](tests/exports.rs) exercise the generated synchronous functions
and asynchronous completion path.
