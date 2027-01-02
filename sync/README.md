# Whit Sync

Commit a local edit and its outgoing work together. Send the request after
the transaction ends. Commit the reply and acknowledgement together.
The application supplies its transport, retry policy and conflict rules.

The rows live in a [Whit SQLite](../sqlite) database by default. The
decisions do not depend on that: [another store](#keeping-the-rows-elsewhere)
can hold them.

## A durable command

Install `SCHEMA` once in the application's migration history. Use one
database per account and share one `Runner` across its workers. Queue and
stream names are persistent identifiers. The owner is a consistency check.
Mixing accounts in one database is unsupported. An owner mismatch aborts
the scan before sending the request. Reopening the same queue will encounter
the same row until the host selects the correct database or repairs its data.
A key is an `i64` or a `String`. Choose an encoding that stays stable.

```rust
# #[cfg(feature = "sqlite")] mod example {
use whit_sqlite::{Config, Database, Error, Session};
use whit_sync::{Decision, Outbox, Prepare, Push, Revision, Runner, SCHEMA, Sqlite};

const SUBMIT: Outbox<String, String> = Outbox::new("submit");

struct Client;

impl Push<Sqlite, String, String> for Client {
    type Reply = bool;
    type Error = Error;

    fn owner(&self) -> &str { "account" }

    fn prepare(&self, _: &Session<'_>, _: &String) -> Result<Prepare<String>, Error> {
        // Immutable commands already contain a request.
        unreachable!()
    }

    fn apply(&self, tx: &Session<'_>, key: &String, _: &String, accepted: bool,
             _: Revision) -> Result<Decision<Error>, Error> {
        if !accepted { return Ok(Decision::Retry); }
        tx.execute("UPDATE jobs SET sent=1 WHERE id=?1", [key])?;
        Ok(Decision::Done)
    }
}

// Replace this stub with your transport.
fn send(_id: &str, _body: &str) -> bool { true }
# pub fn main() -> Result<(), Box<dyn std::error::Error>> {
let dir = tempfile::tempdir()?;
let db = Database::open(dir.path().join("jobs.db"), Config::default(), &[
    SCHEMA, "CREATE TABLE jobs(id TEXT PRIMARY KEY, sent INTEGER DEFAULT 0)",
])?;
let runner = Runner::default();
// The job and its delivery commit together, or not at all.
SUBMIT.enqueue_with(&db, "account", "job-1".into(), |tx| {
    tx.execute("INSERT INTO jobs(id) VALUES(?1)", ["job-1"])?;
    Ok(((), "print".to_string()))
})?;
let mut run = runner.start();
run.limit_scans(8);
while let Some(batch) = run.next_push() {
    let mut pending = SUBMIT.deliveries(&db, &Client, batch);
    while let Some(delivery) = pending.next()? {
        let (id, body) = delivery.request();
        let reply = send(id, body);
        delivery.settle(reply)?;
    }
}
if run.batch.exhausted() {
    // Schedule another run with a fresh budget.
}
assert_eq!(run.batch.sent, 1);
# Ok(())
# }
# }
# fn main() { #[cfg(feature = "sqlite")] example::main().unwrap(); }
```

Replace the sample transport with a synchronous or asynchronous call.
An interrupted request can reach the server more than once. Use an
idempotent operation or a stable server-side deduplication key.

## State updates and recovery

- `schedule_with` and `enqueue_with` run a local write and register its
  delivery in one transaction. The closure returns its result together
  with the key to schedule or the request to enqueue. Use `schedule`,
  `enqueue` and `cancel_pending` directly inside a write transaction when
  one operation needs several of them or a condition between them.
  Funnel every write to a synced table through these paths, since no
  trigger schedules a missed write.
- Use `schedule` for mutable state. Repeated edits coalesce until
  `Push::prepare` returns `Prepare::Ready(request)`. Whit freezes the
  request for replay. A later edit survives acknowledgement of that
  request. Check `Revision::Superseded` before applying remote data.
- Return `Prepare::Skip` when no work remains. For an invalid unsent edit,
  record its failure in the transaction and return `Prepare::Reject("edit.invalid")`
  with a fixed, non-sensitive code.
  Both consume only the revision being prepared and continue the scan
  without a transport call. Only a committed rejection increments
  `batch.rejected`. Return `Err` to roll back and stop the scan, for
  example if a database write fails. Frozen requests bypass preparation.
- Use `enqueue` for independent commands with unique IDs. Never store
  credentials in the request. Payloads and checkpoints persist in the store.
- `Retry` preserves the frozen request. `Rejected` consumes the attempted
  revision. `Park` transfers responsibility for the entire target to the
  application. `Stop` commits local failure handling and propagates an error.
  The runner gives that delivery no backoff of its own: the `Failure` the
  host maps the error to decides when the job, and with it the delivery,
  runs again.
- A delivery dropped without `settle`, or whose `settle` fails, stays
  frozen. If the step returns a `Failure`, that decides when it is sent
  again. If the run goes on instead, the outcome is unknown and the runner
  retries it after a backoff, as with `Retry`. It is not counted in
  `batch.retried`.
- `Delivery::checkpoint` saves progress and related local changes atomically.
  Checkpoint versions are independent of payload and schema versions.
- `with_format` configures a decoder for known JSON versions. A newer
  version stays pending. Undecodable known data moves to `sync_quarantine`
  with the raw bytes. Use `Push::quarantined` to flag the affected target.
  Retain a recovery path for these rows.

## Driving a session

Call `start` on startup and when work is available. Concurrent starts
request another pass. Idle work,
retries and further runs after budget exhaustion or interruption are
scheduled by the host, usually through `Driver` (below).

`limit_scans(n)` gives **each named queue** up to n scans per run. Drain
every queue in each push step, even when an earlier queue used its budget.
A scan includes all pages through its initial high-water mark. Reopening
a queue or receiving a wake does not reset its allowance.

Check `run.batch.exhausted()` after the driver finishes. It is true if a
scan was denied or the budget prevented servicing a pending wake. Schedule
a fresh run in that case. A deferred rescan can turn out to be empty.
Simply using the final scan does not by itself set the flag. A zero limit
prevents all scans, so avoid automatically retrying with a zero budget.
Without a limit, edits that keep arriving during sends extend the push
step, and a pull waits until they stop.

Use `next_step` for push, one pull and any requested follow-up pushes.
Fetch from `Pull::position` outside the transaction. Pass the starting and
ending positions to `Pull::commit` with the import closure. A stale start
or backwards range fails before import. A committed empty range at zero
is distinguishable with `completed`.

Custom `Store` implementations must roll back all writes on closure failure.
Keep transport outside `prepare`, `apply` and all transaction callbacks.

## Keeping the rows elsewhere

Whit Sync decides which rows to read and write. A backend only stores them.
The two meet in three traits.

| Trait | Role |
| --- | --- |
| `SyncTx` | One transaction's view of the outbox rows and pull positions, and the notice that new work was registered. Each method reads or stores what it is given and decides nothing. |
| `Backend` | A kind of storage, named by its transaction type and its error. `Push<B, K, R>` callbacks receive `B::Tx`, so they read and write application data with the backend's own API. |
| `Store` | The host's transaction boundary over one backend: `read` and `write`. It can be the database itself or a wrapper that maps errors to the application's type. |

`Sqlite` is the backend of Whit SQLite. Its transaction is a `Session`, and
`Database` is a `Store` over it. It comes with the `sqlite` feature, which
is on by default, as do `SCHEMA` and `OutboxScheduled`. Turn the feature
off to build without SQLite, for example for `wasm32-unknown-unknown`:

```toml
whit-sync = { path = "../whit/sync", default-features = false }
```

`memory::Memory<A>` keeps the rows in memory next to application data of
type `A`, and commits both together. It copies its whole state for each
transaction, which suits tests and small data. Call `on_scheduled` for
the notice that SQLite delivers as `OutboxScheduled`.

```rust
use whit_sync::memory::{Memory, MemoryTx};
use whit_sync::{Batch, Decision, Error, Outbox, Prepare, Push, Revision};

const NOTES: Outbox<i64, String> = Outbox::new("notes");

struct Client;

// The application data is the list of notes the server accepted.
impl Push<Memory<Vec<i64>>, i64, String> for Client {
    type Reply = bool;
    type Error = Error;

    fn owner(&self) -> &str { "account" }

    fn prepare(&self, _: &MemoryTx<Vec<i64>>, id: &i64) -> Result<Prepare<String>, Error> {
        Ok(Prepare::Ready(format!("note {id}")))
    }

    fn apply(&self, tx: &MemoryTx<Vec<i64>>, id: &i64, _: &String, accepted: bool,
             _: Revision) -> Result<Decision<Error>, Error> {
        if !accepted { return Ok(Decision::Retry); }
        tx.app_mut()?.push(*id);
        Ok(Decision::Done)
    }
}

# fn main() -> Result<(), Error> {
let store = Memory::default();
NOTES.schedule_with(&store, "account", |_| Ok(((), 7)))?;
let mut batch = Batch::default();
let mut pending = NOTES.deliveries(&store, &Client, &mut batch);
while let Some(delivery) = pending.next()? {
    delivery.settle(true)?;
}
assert_eq!(batch.sent, 1);
# Ok(())
# }
```

A refusal that Whit Sync decides itself, such as a stale pull range or an
owner mismatch, is a `whit_sync::Error`. A backend's error type must be
able to carry it. With SQLite it arrives as `whit_sqlite::Error::Invalid`
with the same message.

A backend must keep these promises, which
[the tests](tests/backend.rs) check for SQLite and `Memory`:

- A write sees its own changes, and a failed write keeps none of them,
  including application data.
- A row's `seq` increases and is never used again, even after the last
  row is removed. The runner names its retries by `seq`.
- A queue holds at most one row for a key.
- The notice of new work is delivered once per committed write, after the
  store is free again, and never for a rollback.

The [replay](tests/outbox_replay.rs) and [retry](tests/retries.rs) tests
and the [Runner model](src/driver/model/runner.rs) run on both stores and
require the same result from each.

## Starting a push after commit

Every successful `schedule` and `enqueue` tells the store that new work
was registered, including calls from `Push::apply`. With SQLite that is
the `OutboxScheduled` signal of [whit-sqlite](../sqlite).
Preparing, checkpointing and acknowledging deliveries also write to
`sync_outbox` but do not signal, and neither does `cancel_pending`. The
handler runs once per committed transaction, after the writer is released.
A rollback signals nothing.

```rust
# #[cfg(feature = "sqlite")] mod example {
# use whit_sqlite::{Config, Database};
# pub fn main() -> whit_sqlite::Result<()> {
# let dir = tempfile::tempdir().unwrap();
let db = Database::open(dir.path().join("app.db"), Config::default(), &[whit_sync::SCHEMA])?
    .on_signal::<whit_sync::OutboxScheduled>(|| {
        // Wake the sync worker, for example by sending it an event.
    });
# Ok(())
# }
# }
# fn main() { #[cfg(feature = "sqlite")] example::main().unwrap(); }
```

Writes from other processes do not reach this handler. Rescan on launch
and foreground, and from the platform's own cross-process notification.

## Running sync on a thread

`Engine` is the standard way to run an account's sync. It owns the
`Runner` and the `Driver`, starts jobs, builds their reports, keeps the
backoffs and the scan budget, and runs everything on one thread. The
application writes only the push and pull steps, plus its transport,
error classification and conflict rules. Nothing else can start the
engine's runner. A refresh requests both steps even when a push is running.

Create the engine before the database, so commit signals reach it from
the first write. The first job pushes to recover work left by an earlier
process. When credentials arrive later, set `Options::start_paused` to
`true`. Queue a refresh before `resume()` to recover and pull in one job.

```rust
# #[cfg(feature = "sqlite")] mod example {
use std::sync::Arc;
use whit_sqlite::{Config, Database, Error, Session};
use whit_sync::{
    Batch, Decision, Engine, Failure, Handler, JobKind, Outbox, OutboxScheduled,
    Prepare, PullOutcome, Push, Report, Revision, SCHEMA, Sqlite,
};

const NOTES: Outbox<String, String> = Outbox::new("notes");
# struct Client;
# impl Push<Sqlite, String, String> for Client {
#     type Reply = bool;
#     type Error = Error;
#     fn owner(&self) -> &str { "account" }
#     fn prepare(&self, _: &Session<'_>, key: &String) -> Result<Prepare<String>, Error> { Ok(Prepare::Ready(key.clone())) }
#     fn apply(&self, _: &Session<'_>, _: &String, _: &String, ok: bool, _: Revision) -> Result<Decision<Error>, Error> {
#         Ok(if ok { Decision::Done } else { Decision::Retry })
#     }
# }
# fn send(_: &str, _: &str) -> bool { true }

# pub fn main() -> Result<(), Box<dyn std::error::Error>> {
# let dir = tempfile::tempdir()?;
let engine = Engine::default();
let db = Arc::new(
    Database::open(dir.path().join("app.db"), Config::default(), &[SCHEMA])?
        .on_signal::<OutboxScheduled>(engine.waker()),
);
struct Notes(Arc<Database>);
impl Handler for Notes {
    fn started(&mut self, kind: JobKind) {
        // Publish progress for this job.
    }

    fn push(&mut self, batch: &mut Batch) -> Result<(), Failure> {
        let mut pending = NOTES.deliveries(&*self.0, &Client, batch);
        while let Some(delivery) = pending.next().map_err(|_| Failure::Transient)? {
            let (key, body) = delivery.request();
            let reply = send(key, body);
            delivery.settle(reply).map_err(|_| Failure::Transient)?;
        }
        Ok(())
    }

    fn pull(&mut self, batch: &Batch) -> Result<PullOutcome, Failure> {
        if batch.unsupported > 0 {
            return Ok(PullOutcome::Deferred);
        }
        // Fetch outside the transaction, then import with Pull::commit.
        Ok(PullOutcome::Committed)
    }

    fn finished(&mut self, report: Report, batch: &Batch) {
        // Publish the result, including batch.sent and report.failure.
    }
}
let worker = engine.spawn(Notes(db.clone()))?;

db.write(|tx| NOTES.schedule(tx, "note-1".into(), "account"))?; // pushes by itself
worker.refresh();    // pull-to-refresh
worker.pause();      // background restrictions
worker.resume();     // foreground or reconnect: retry failures now
worker.authorized(); // after replacing credentials
worker.stop();       // sign-out: before closing the database
# Ok(())
# }
# }
# fn main() { #[cfg(feature = "sqlite")] example::main().unwrap(); }
```

The optional `started` and `finished` hooks bracket **one job**. They run
on the worker thread outside the engine lock, so a hook can call the
handle. The handler can keep a download count or a session token across
steps without sharing it with other threads. `finished` sees the final
batch after the driver records the result, including errors. A deferred
pull reports `pulled == false` and waits for another refresh.

Refreshes received before a job starts share that sync. Refreshes during
it request one follow-up sync. For a pull-to-refresh control, call
`worker.refresh_and_wait()` off the UI thread. It waits through the
applicable `finished` hook, including a failed attempt. It returns
`RefreshOutcome::Completed` after publication (including an ordinary sync
failure), `Deferred` without waiting for a pause or credential block to clear,
or `Stopped` / `Failed` if the worker cannot service the request.

A panic in `finished` happens after the driver has processed the job.
The worker records its terminal failure before releasing both current and
queued waiters, then calls `Handler::worker_failed`. Use `worker.is_failed()`
when rebuilding the UI or changing credentials. The failure persists until
the application creates a new worker.

An explicit refresh bypasses an outage deadline for one attempt. If that
attempt fails again, automatic retries still honor the exponential backoff.
Subsequent retries have their own start and finish.

Return a `Failure` from a step to end the job early. The engine records
which phase failed, so a failed pull does not hold back pushes: a
`Transient` pull is retried by a later sync while new work still pushes.
`Outage` holds back all work, `Unauthorized` waits for `authorized`. A
failed delivery returns `Decision::Retry` from `apply` instead, and only
that delivery waits. The error of a `Decision::Stop` comes back from
`settle`: map it to the `Failure` that fits, such as `Unauthorized` for
refused credentials, because that alone decides when the delivery is
sent again. A panicking step counts as `Transient` for its
phase, and the pushes before it still count. `Options` sets the backoff,
the scan budget (`Option<NonZeroU32>`, 8 by default) and the clock.

`Handle` (from `engine.handle()` or `worker.handle()`) offers `wake`,
`refresh` and `authorized` to other threads. Each call only records the
request and never waits for a running job. Call `wake` from a
cross-process notification when another process writes the database.

`stop`, including by drop, waits for the running step to return and runs
no further step, so a refresh that was pushing does not go on to pull. Whit does not interrupt the transport, so cancel it from the
application when stopping must be quick. A delivery that was not settled
stays frozen and is replayed by the next worker. Stop the worker before closing its
database. Dropping the worker from inside a step, for example by
releasing the last reference to an account on the sync thread, stops it
after that step without waiting for itself.

Applications with their own async runtime can drive `Driver` and
`Runner` directly, as in [Driving sync yourself](#driving-sync-yourself).
Then that code is the only owner of the runner: do not also start it
elsewhere.

## Running sync without threads

A Web worker has no thread to block, and its store commits later: a
transaction of IndexedDB ends as soon as the code waits for anything else.
For such a host, `AsyncStore` awaits each transaction and `AsyncEngine`
awaits each step. The decisions are the same code as on a thread.

### Say what a callback reads

`prepare` and `apply` stay synchronous. The store loads what they read
before it calls them, so they must say what that is. `Declare` does it
for a `Push`:

- `prepare_needs(key)` covers `prepare`, and `quarantined` for a request
  that turns out to be unreadable.
- `apply_needs(key, request, reply)` covers `apply`. The reply is known
  by then, so a row that only the reply names can be declared, such as
  the owner of the key that a create returned.

Both return a `Declared`: application data in the store's own terms
(`AsyncStore::Needs`), and rows of Whit Sync as `Read` values. Whit Sync
adds the row it delivers. Add `Outbox::row(key)` for each key a callback
schedules, enqueues or cancels itself.

A callback that reads anything else gets an error, and the store undoes
the whole transaction even if the callback goes on. The delivery stays
frozen. What a callback reads cannot depend on another row it reads in
the same transaction.

`memory::AsyncMemory<V>` is such a store in memory, for tests. Its
application data is a map from names to values, and a callback declares
the names.

```rust
use whit_sync::memory::{AsyncMemory, DeclaredTx};
use whit_sync::{
    AsyncStore, Batch, Decision, Declare, Declared, Error, Outbox, Prepare, Push, Revision,
};

const NOTES: Outbox<i64, String> = Outbox::new("notes");

struct Client;

impl Push<AsyncMemory, i64, String> for Client {
    type Reply = Option<String>;
    type Error = Error;

    fn owner(&self) -> &str { "account" }

    fn prepare(&self, tx: &DeclaredTx<'_, String>, id: &i64) -> Result<Prepare<String>, Error> {
        Ok(match tx.value(&format!("note/{id}"))? {
            Some(body) => Prepare::Ready(body),
            None => Prepare::Skip,
        })
    }

    // The server answers a create with the key it chose.
    fn apply(&self, tx: &DeclaredTx<'_, String>, id: &i64, _: &String, created: Option<String>,
             _: Revision) -> Result<Decision<Error>, Error> {
        let Some(key) = created else { return Ok(Decision::Retry) };
        if tx.value(&format!("remote/{key}"))?.is_some() {
            return Ok(Decision::Park); // Another note already has this key.
        }
        tx.set_value(&format!("remote/{key}"), Some(id.to_string()))?;
        Ok(Decision::Done)
    }
}

impl Declare<i64, String, Option<String>> for Client {
    type Needs = Vec<String>;

    fn prepare_needs(&self, id: &i64) -> Declared<Vec<String>> {
        Declared::app(vec![format!("note/{id}")])
    }

    fn apply_needs(&self, _: &i64, _: &String, created: &Option<String>) -> Declared<Vec<String>> {
        Declared::app(created.iter().map(|key| format!("remote/{key}")).collect())
    }
}

async fn push(store: &AsyncMemory, batch: &mut Batch) -> Result<(), Error> {
    // An edit and its delivery, in one awaited write.
    let needs = Declared::app(vec!["note/7".to_string()]).and(NOTES.row(&7));
    store.write(needs, |tx| {
        tx.set_value("note/7", Some("hello".into()))?;
        NOTES.schedule(tx, 7, "account")
    }).await?;

    let mut pending = NOTES.deliveries_async(store, &Client, batch);
    while let Some(delivery) = pending.next().await? {
        // Await the transport here. No transaction is open.
        delivery.settle(Some("K7".into())).await?;
    }
    Ok(())
}
# fn main() {
# let (store, mut batch) = (AsyncMemory::default(), Batch::default());
# {
# let mut run = std::pin::pin!(push(&store, &mut batch));
# let mut context = std::task::Context::from_waker(std::task::Waker::noop());
# while std::future::Future::poll(run.as_mut(), &mut context).is_pending() {}
# }
# assert_eq!(batch.sent, 1);
# }
```

`Delivery::checkpoint` takes the needs of its closure. `Pull` has
`position_async`, `completed_async` and `commit_async`.

### Run the engine

`AsyncEngine` owns the `Runner` and the `Driver` as `Engine` does, with
the same `Options`. `run` is a future for the host's executor.
`AsyncHandler` has the steps of `Handler`, awaited.

```rust
use whit_sync::memory::AsyncMemory;
use whit_sync::{
    AsyncEngine, AsyncHandler, Batch, Failure, Instant, PullOutcome, Sleep,
};

struct Notes;
impl AsyncHandler for Notes {
    async fn push(&mut self, batch: &mut Batch) -> Result<(), Failure> {
        // Drain the outboxes with `deliveries_async`, as above.
        Ok(())
    }
    async fn pull(&mut self, batch: &Batch) -> Result<PullOutcome, Failure> {
        // Fetch, then import with `Pull::commit_async`.
        Ok(PullOutcome::Committed)
    }
}

// On the Web, resolve from `setTimeout`.
struct Timer;
impl Sleep for Timer {
    async fn until(&self, deadline: Instant) {
        # let _ = deadline;
        # std::future::pending::<()>().await
    }
}

# async fn core() {
let engine = AsyncEngine::default();
let handle = engine.handle();
// The engine hears of each committed write from the first one on.
let store = AsyncMemory::<String>::default().on_scheduled(engine.waker());
# let _ = store;
handle.refresh(); // a pull-to-refresh of some tab
handle.pause();   // no tab is visible
handle.resume();  // visible or online again: retry failures now
engine.run(Timer, Notes).await; // until handle.stop()
# }
```

- **Waiting.** The driver answers with a job or a time. The engine waits
  for that time through `Sleep`, and stops waiting when a request
  arrives. The future of `Sleep` only has to resolve at the deadline or
  later.
- **Time.** `Instant` is `whit_sync::Instant`. It is the standard
  library's type, except on `wasm32-unknown-unknown`, where the standard
  clock panics and [web-time](https://docs.rs/web-time) reads the
  browser's. Replace `Options::clock` to use another source.
- **One engine.** The runner's exclusion and the deadlines of failed
  deliveries and jobs live in memory, in the one engine of an account.
  Keeping a second engine off the same store is the host's task.
- **A new engine.** Its first job pushes. That sends every request an
  earlier engine left frozen, exactly as it was frozen, and at once:
  the deadlines of the earlier engine are gone with it. This is what a
  new process does on a thread. A store that outlives its engine still
  tells the old one of new work, which ignores it. Give the store the
  new engine's waker, with `notify` on the stores in `memory`.
- **Panics.** The engine catches none, since such a host often cannot
  unwind. After a panic, build a new engine on the same store.
- **Stopping.** `stop` lets the running step finish and starts no other.
  `is_syncing` stays true until that step has finished and its job is
  reported, and the future of `run` then ends. Dropping that future
  abandons the step where it waits. Either way the handles report no
  job from then on and ignore requests.
- **Giving up a wait.** A host can drop any future of this path where
  it waits, for example for a timeout.
  - A dropped `next`: call `next` again. The scan asks its store again
    for what it was waiting for. A request that the store froze for the
    dropped call is sent as it was frozen.
  - A scan dropped before it has scanned its queue, which is an
    `AsyncDeliveries` dropped after a dropped `next`: the run reports
    `Batch::exhausted`, whatever its other scans do, so the driver
    starts another job.
  - A dropped `settle` or `checkpoint` may or may not have been saved.
    The request stays frozen and is sent again after a backoff, as an
    unsettled delivery is.
  - A request is never frozen twice.

  Whit Sync counts and announces only what a store has committed and
  answered. A call that is dropped before the answer has no such answer,
  and nothing is guessed from the rows afterwards. So if the store did
  save a rejection or a quarantine for a dropped `next`, that one is not
  in `batch.rejected` or `batch.quarantined`, and `on_prepare_rejected`
  is not called for it. The counts are never too high. This is safe for
  what depends on them:

  - The driver reads the counts only as "the run made progress". A run
    that looks as if it made none, and was cut short, backs off before
    the next job instead of starting it at once. Requests are sent
    later, never lost and never in a loop.
  - `on_prepare_rejected` and the `sync.prepare_rejected` event are for
    diagnostics. Keep the state the application needs in the
    transaction of `prepare`, as the rules above ask: that is saved or
    undone together with the rejection, whoever hears of it.

The same inputs give the same requests in the same order, and leave the
same rows, with an awaited store as with a synchronous one. The
[replay](tests/outbox_replay.rs) and [retry](tests/retries.rs) tests and
the [Runner model](src/driver/model/runner.rs) check that.

## Driving sync yourself

For a custom runtime, `Driver` decides when to push, when to sync and
how long to wait. It is a deterministic state machine: give it events
and the current time, then
ask `poll` for the next job. It never spawns threads, sleeps, reads the
clock or touches the network. The host's executor owns all of that, so
progress can be tested with a simulated clock, as in
[the driver tests](tests/driver.rs).

| Event | Effect |
| --- | --- |
| `Scheduled` | Push now. A push already running is followed by another. |
| `Wake` | Same as `Scheduled`, for writes from another process. Call it from the platform's own notification. Whit does not poll. |
| `Resumed` | Launch, foreground or regained connectivity. Push now and clear job and outage backoffs. Also call `Runner::retry_now`. |
| `Refresh` | Push, pull once, then push anything scheduled meanwhile. Bypass an outage deadline for this explicit attempt without resetting the failure count. |
| `Completed(job, report)` | Ends that job. Reports for any other job are ignored. |
| `Authorized` | New credentials. Resumes after `Failure::Unauthorized`. |

New work and earlier failures are tracked separately, so new work never
waits behind a failure and never resends one early.

| Failure | Retry | New work |
| --- | --- | --- |
| `Decision::Retry` for one delivery | That delivery, after its own backoff in the `Runner`, counted from the reply. | Pushes at once and skips it. |
| A delivery left unsettled while the run goes on | As `Decision::Retry`. | As `Decision::Retry`. |
| `Decision::Stop` | As the `Failure` the host maps its error to. The delivery gets no backoff of its own. | As that `Failure`. |
| `Failure::Transient` for a push or sync | That job kind, after its backoff. A failed pull is retried by a sync only, and not before the backoff of a failed push ends, since a sync pushes first. | Pushes at once. |
| `Failure::Outage` | Everything, after the backoff or `Resumed`. A request sent before the last `Resumed` retries once at once instead. | Waits too. |
| `Failure::Unauthorized` | After `Authorized`. A job that started with older credentials does not stop the driver. | Waits too. |
| `Failure::Interrupted` | At once, without a penalty. An outage backoff still in force holds it back, and keeps its failure count. | Pushes at once, unless an outage holds it back. |

A job cut short by `Outage`, `Unauthorized` or `Interrupted` says nothing
about whether its push or pull would succeed. It neither adds to nor clears
the earlier failure counts and retry deadlines of its push and sync. Only
a finished phase, or `Resumed`, clears them.

A report keeps the push and pull outcomes apart. The push outcome
(`PushReport`) decides whether to continue, whatever the pull did, and
`StepFailure` names the phase that ended the job.

The `Runner` keeps three things for each failed delivery, with separate
lifetimes: the count of consecutive failures, which lasts until the
delivery succeeds; the earliest time it may be sent again, which holds
attempts back until its backoff ends; and an alarm, which starts one job
and is then gone. Only a delivery the run can still attempt uses up its
alarm: a push pass takes every due alarm when it starts, except those of
deliveries this run already attempted, and an attempt takes the alarm of
its delivery. So a deadline that has passed cannot start job after job
when its delivery was removed by a pull, its acknowledgement rolled back,
or its job failed before the scan, and a delivery that failed earlier in
the same run keeps its alarm for the next job. A full scan of a queue
forgets the retries of rows that are gone, so a long-lived runner does
not accumulate them.
`Batch::next_retry` reports the earliest alarm still held, including one
that came due during a slow pull, and the driver replaces its copy with
that value.

A sync job that reports neither `pulled` nor a failure skipped its pull
on purpose, for example with `Step::Pull(batch) if batch.unsupported > 0`
while a request in a newer format is queued. The driver does not rerun
it, and drops any earlier pull retry with its failure count: the pull
waits for the next `Refresh`. New work still pushes.

A budget-limited run that made progress continues at once. Spending the
budget without progress backs off, but does not hold back a pull retry:
a sync still reaches its pull after such a push. `Rejected`, `Park` and
quarantine are final. `Backoff::new` rejects a zero initial delay and
limits above a day.

```rust
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Instant;
use whit_sync::{Driver, Event, Next, Report, Runner};

# fn push(_: &Runner, _: Instant) -> Report { Report::default() }
# fn sync(_: &Runner, _: Instant) -> Report { Report::default() }
// `push` drains the outboxes with `runner.start()` and `next_push`,
// `sync` uses `next_step` to push, pull and drain, as above. Both return
// `Report::from_batch(&run.batch)`, marked `.pulled()` after a pull and
// `.failed(StepFailure::Push(..))` or `StepFailure::Pull(..)` if a phase
// ended early. Call `run.fail(failure.failure())` to end an unfinished
// run with that failure and recover its batch.
fn work(runner: &Runner, events: Receiver<Event>) {
    let mut driver = Driver::default();
    let mut deliver = |driver: &mut Driver, event: Event| {
        if event == Event::Resumed {
            runner.retry_now();
        }
        driver.on_event(event, Instant::now());
    };
    deliver(&mut driver, Event::Resumed);
    loop {
        // Events that arrived during the last job come first.
        while let Ok(event) = events.try_recv() {
            deliver(&mut driver, event);
        }
        let now = Instant::now();
        let event = match driver.poll(now) {
            Next::Push(job) => Event::Completed(job, push(runner, now)),
            Next::Sync(job) => Event::Completed(job, sync(runner, now)),
            // Wake for the deadline or for a new event, whichever is first.
            Next::WaitUntil(at) => match events.recv_timeout(at - now) {
                Ok(event) => event,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return,
            },
            Next::Idle => match events.recv() {
                Ok(event) => event,
                Err(_) => return,
            },
        };
        deliver(&mut driver, event);
    }
}
# let (tx, rx) = std::sync::mpsc::channel();
# drop(tx);
# work(&Runner::default(), rx);
```

Always report completion, including on cancellation: the driver treats
the job as running until then. `is_syncing` exposes that memory-only
state to the UI. Pending deliveries and conflicts belong in the database.
Per-delivery deadlines also live in memory, so a new process retries at once.
`Runner::with_clock` replaces the time source for those deadlines, for
example with simulated time in tests.

`Run::next_step` passes the batch so far to `Step::Pull`, so a pull can
wait while a request in an unsupported format is still queued.

## Trace a sync run

Enable the `tracing` feature on `whit-sync`. Install [Whit Tracing](../tracing)
once or enable the `whit_sync` target on your subscriber. The crate has no
runtime dependency on a subscriber or exporter.

`Run::span()`, `Batch::span()` and `Delivery::span()` exist only with
`whit-sync/tracing` enabled. If your application supports both builds,
forward the feature in its Cargo.toml and gate the instrumentation at
the call site, as in the async example below.

```toml
[features]
tracing = ["whit-sync/tracing", "dep:tracing"]
```

| Signal | Meaning |
| --- | --- |
| `sync.run` | Lifetime of the owning run. Reports sent, retried, rejected, parked, quarantined and unsupported totals. |
| `sync.coalesced` | Another caller requested work while a run was active. |
| `sync.push` | Initial pass or wake-driven pass. |
| `sync.delivery` | Time from reservation to settlement or abandonment, including transport wait. |
| `sync.pull` | Time between yielding the pull step and advancing the driver. |
| `sync.pull.commit` | Cursor validation, application import and cursor update in one transaction. |
| `sync.unsupported` | Once per batch that finds a newer format. The row stays queued, so another batch can report it again. |
| `sync.quarantined` | Once per unreadable request after the move to quarantine commits. |
| `sync.prepare_rejected` | Once per unsent revision rejected by the app, after commit. Includes the static `reason` code. |
| `sync.worker_failed` | Once per abnormal worker termination, after releasing waiters and before calling `Handler::worker_failed`. |

For a name-only subscriber, select `UNSUPPORTED`, `QUARANTINED`, `PREPARE_REJECTED` and
`WORKER_FAILED` from `whit_sync::events`. Each constant is an exact
`(target, name)` pair available with the `tracing` feature. For counts,
read `batch.unsupported`, `batch.quarantined` and `batch.rejected` in
`Handler::finished`. The rejected total also includes `Decision::Rejected` from settlement.
A name-only subscriber never sees event fields. Use `Push::on_prepare_rejected`
to receive the fixed code after commit, including builds without tracing.
Ordinary job errors and deliberate shutdown never emit `WORKER_FAILED`.

A run ends with `drained`, `scan_limit`, `interrupted` or `failed`.
`scan_limit` matches `Batch::exhausted()` on normal completion.
An unfinished run dropped without a reason, or ended with
`Failure::Interrupted`, is `interrupted`. Other failures passed to
`Run::fail` end it as `failed`; the engine does this automatically.
These describe the run, not remote success. For example, a drained run
can have failed requests awaiting a future retry. Delivery outcomes
distinguish `sent`, `retry`, `parked`, `rejected`, `stopped`,
`abandoned`, `failed` and `panicked`. DEBUG also shows scheduling, enqueue,
cancellation and checkpoint calls. A surrounding transaction can roll back.

### Attach application I/O

Whit holds span handles across suspension points. No thread-local guard
is kept while the caller owns a delivery. Enter its span for a synchronous
call or use Rust tracing's `Instrument` for a future.

```rust
# async fn send<S, P>(db: &S, push: &P, batch: &mut whit_sync::Batch) -> Result<(), S::Error>
# where S: whit_sync::Store, P: whit_sync::Push<S::Backend, String, String, Error = S::Error, Reply = bool> {
# async fn transmit(_key: &str, _body: &str) -> bool { true }
#[cfg(feature = "tracing")]
use tracing::Instrument;

let queue = whit_sync::Outbox::<String, String>::new("submit");
let mut work = queue.deliveries(db, push, batch);
while let Some(delivery) = work.next()? {
    let (key, request) = delivery.request();
    let call = transmit(key, request);
    #[cfg(feature = "tracing")]
    let call = call.instrument(delivery.span());
    let reply = call.await;
    delivery.settle(reply)?;
}
# Ok(())
# }
```

For synchronous I/O use `delivery.span().in_scope(|| client.send(key, request))`.
During `Step::Pull`, wrap the fetch and `Pull::commit` with `run.span()`.
This puts [HTTP attempts](../tracing/inspection.md) under the correct
delivery or pull. A standalone cursor commit inherits its caller's span.
The [integration test](tests/telemetry.rs) exercises a retry, interruption
and replay with a local subscriber.

Queue names, streams, account identifiers, keys, requests, checkpoints
and replies are excluded. No tracing identifiers are persisted. A later
run that replays a request starts its own trace.
