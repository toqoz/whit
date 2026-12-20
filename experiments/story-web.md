# Using the Stories viewer to test Whit Web

Use **saved comparisons** as the first browser feature. Pin a pair of
iOS and Android variants with their appearance settings, add a short
review note, and find it again by typing a filter. Open a pinned
comparison to reconnect live previews, or read notes without booting a
device. Store stable story IDs and settings so a pin can be reopened
when the emulator and session have been replaced.

Keep pointer events and streamed native pixels on the existing direct
path. Permit a preview to start and respond before the database opens.
These are two separately measurable interactions. A fast canvas says
nothing about the first query, and a long SQLite startup should never
delay a touch.

This is a feasibility test for [#22](https://github.com/toqoz/whit/issues/22).
It adds no production dependency or shipped viewer feature. The isolated
probe runs against a fresh browser profile with two loopback servers,
without any access to the iOS or Android devices.

## What ran

[Chrome 159 on hosted Ubuntu](https://github.com/toqoz/whit/actions/runs/50694480137)
ran the same [Rust subscription](story-web/query.rs) in a dedicated worker
with two targets on Rust 1.100.1. Both link the repository's unchanged
whit-query. Rust owns the Store and the SQL for selecting, pinning and
unpinning. The worker runs the SQL against upstream SQLite Wasm. After
each autocommit write, Rust explicitly invalidates the query, takes the
next job, completes it and reads a new snapshot. The page receives the
count using postMessage.

| Check | Observed |
| --- | --- |
| Bare wasm32-unknown-unknown | The clock-only export and the subscription both trapped at runtime. A successful compilation was insufficient. |
| wasm32-wasip1 with a [browser WASI shim](https://github.com/bjorn3/browser_wasi_shim) | The same observer started at 0 and returned the expected alternating 1 and 0 after every pin and unpin. |
| New path on the same origin | The committed review was present. |
| Same host, different port | No review was visible. Switching back restored access. |
| Second tab while the first owned the same SAH pool | Opening the second pool failed with NoModificationAllowedError. |
| Worker terminated after UPDATE inside an uncommitted transaction | The next worker read the previous committed note. This is one interruption point, not a crash-durability proof. |
| Unmodified whit-sqlite | cargo check for bare Wasm passed using rusqlite 0.43 and sqlite-wasm-rs 0.6.3. The live SQLite connection in this test belonged to JS. |

These two imports support fixed SQL with no bound parameters and a
single scalar result. This leaves the native transaction tracker,
changes across tabs and TypeScript UI delivery unverified.
The [native store](../sqlite/src/database.rs) requires WAL and
a pool of reader connections. [SQLite's browser VFS documentation](https://sqlite.org/wasm/doc/trunk/persistence.md)
describes different locking requirements. The first integration should
test one owner and one connection, and check whether the same Rust
queries and writes can work with that execution model.

## Cost and storage lifetime

The selected path had the following module sizes. The test sums each
unique file once with gzip level 9. It excludes the alternative bare
diagnostic binary, HTML, browser automation and live image traffic.

| Files | Raw bytes | Gzip bytes |
| --- | ---: | ---: |
| Upstream SQLite 3.55.0 Wasm and JS | 1,594,114 | 605,086 |
| Rust query module and WASI shim | 133,852 | 46,681 |
| Worker | 2,672 | 1,164 |
| Total | 1,730,638 | 652,931 |

The [test server](story-web/probe.mjs) serves the modules uncompressed
on loopback with caching disabled. It computes gzip sizes only after
all measurements. An [earlier probe](https://github.com/toqoz/whit/actions/runs/50693033144)
ran gzip during requests, so its timings are excluded.

| Interval | Observed time |
| --- | ---: |
| Worker construction in the page to first received count on an empty store | 407.7 ms |
| Within that run, SQLite initialization, OPFS setup, open and schema | 328.4 ms |
| Within that run, subsequent Rust module load and subscription | 6.5 ms |
| New worker to received count, reopening the existing store four times | 73.2–76.0 ms |
| Write, invalidate, query and snapshot inside the open worker, p50 / p95 | 6.2 / 7.1 ms |
| Page request through the same work to page message, p50 / p95 | 6.3 / 7.3 ms |

This is one first launch and 51 consecutive autocommit writes in one
Chrome 159.0.8154.58 session on Ubuntu x86-64. Each request waits for
the previous response. Percentiles use nearest rank. The table has at
most one row. The page timer includes worker module imports while the
internal timer begins after static imports. Neither measures UI paint.
Defer this worker until the preview is responsive and measure again
with the actual catalog before choosing a startup budget.

[The preview bridge](ios-device/bridge/main.rs) binds to a random port
and uses a random session path. OPFS is [scoped to the origin](https://developer.mozilla.org/en-US/docs/Web/API/File_System_API/Origin_private_file_system),
which [includes the port](https://developer.mozilla.org/en-US/docs/Web/Security/Defenses/Same-origin_policy).
A session path is not an isolation boundary for storage. For a local
viewer keep the existing random URL and let the CLI own project data
if browser persistence is unnecessary. For the browser integration,
use a trusted stable origin, separate workspace identities, and keep the
short-lived device capability out of storage. Never silently switch to
another port and present an empty store as the original one.

The [worker](story-web/storage.mjs) uses opfs-sahpool, which permits this
test without cross-origin isolation. For a second tab, first serialize
ownership or route requests to the existing owner. This failure is
specific to opening the same SAH pool independently. A read-only display
does not require a second writer or a second device.

## Reproduce and extend

The [workflow](../.github/workflows/story-web.yml) pins the browser driver,
WASI shim and SQLite package. Run its two shell steps from the repo root
on Linux with stable Rust, Node 22+, Chrome and a fresh RUNNER_TEMP.
The web.json artifact contains the module breakdown and observed reads.
No personal data or existing user database is needed.

For a product trial, let the native fixtures define the component
catalog and make review metadata independently editable offline. Test a
large searchable collection, edits while disconnected, a second tab,
storage denial and an explicit HTTP export after commit. Measure first
useful preview, first local result, commit to React paint and main-thread
stalls separately. Compare those against the current viewer, including
Safari. Browser WASI was useful here as a control for the clock problem.
Its inclusion in this probe is not a distribution decision.
