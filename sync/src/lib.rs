#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

mod awaited;
#[cfg(feature = "tracing")]
mod diagnostics;
mod driver;
mod engine;
pub mod memory;
mod pull;
mod scan;
#[cfg(feature = "sqlite")]
mod sqlite;
mod storage;
mod worker;
pub use awaited::AsyncDeliveries;
use driver::{Alarm, Failures, NotBefore};
pub use driver::{
    Backoff, Clock, Driver, Event, Failure, Job, JobKind, Next, PushReport, Report, StepFailure,
    SystemClock,
};
pub use engine::{AsyncEngine, AsyncHandle, AsyncHandler, Sleep};
pub use pull::Pull;
use scan::{Ask, Committed, Reserved, Scan};
#[cfg(feature = "sqlite")]
pub use sqlite::{OutboxScheduled, SCHEMA, Sqlite};
use storage::invalid;
pub use storage::{
    AsyncStore, Backend, Declare, Declared, Entry, Error, Frozen, Key, OutboxKey, Queued, Read,
    Store, StoredCheckpoint, SyncTx, Tx,
};
pub use worker::{Engine, Handle, Handler, Options, PullOutcome, RefreshOutcome, Worker};

/// Stable `(target, name)` pairs for selecting recovery events with Whit Tracing.
#[cfg(feature = "tracing")]
pub mod events {
    /// Once per batch that encounters one or more newer request formats.
    pub const UNSUPPORTED: (&str, &str) = ("whit_sync", "sync.unsupported");
    /// Once per committed move of an unreadable request into quarantine.
    pub const QUARANTINED: (&str, &str) = ("whit_sync", "sync.quarantined");
    /// Once per committed rejection of an unsent revision during preparation.
    pub const PREPARE_REJECTED: (&str, &str) = ("whit_sync", "sync.prepare_rejected");
    /// Once when a worker fails, after releasing waiters and before the handler.
    pub const WORKER_FAILED: (&str, &str) = ("whit_sync", "sync.worker_failed");
}

use serde::{Serialize, de::DeserializeOwned};
use std::{
    collections::{HashMap, HashSet},
    marker::PhantomData,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU8, Ordering},
    },
};
pub use web_time::Instant;

fn encode<R: Serialize, E: From<Error>>(value: &R) -> Result<Vec<u8>, E> {
    serde_json::to_vec(value).map_err(|_| Error::Invalid("cannot encode operation").into())
}

/// Whether the row still holds the request this delivery froze. A read
/// that fails says nothing about that, so its error is returned as it is.
fn held<T: SyncTx>(tx: &T, seq: i64, revision: i64, owner: &str) -> Result<bool, T::Error> {
    let frozen = tx.get(seq)?.filter(|row| row.owner == owner);
    let frozen = frozen.and_then(|row| row.frozen);
    Ok(frozen.is_some_and(|frozen| frozen.revision == revision))
}

/// One read transaction: the checkpoint of the request a delivery froze.
fn stored_checkpoint<T: SyncTx>(
    tx: &T,
    seq: i64,
    revision: i64,
    owner: &str,
) -> Result<StoredCheckpoint, T::Error> {
    if !held(tx, seq, revision, owner)? {
        return Err(Error::Invalid("delivery is no longer queued").into());
    }
    tx.checkpoint(seq)
}

fn decode_checkpoint<T: DeserializeOwned>(
    stored: StoredCheckpoint,
    version: i64,
) -> Result<Option<T>, Error> {
    match stored {
        (None, None) => Ok(None),
        (Some(actual), Some(bytes)) if actual == version && version > 0 => {
            serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|_| Error::Invalid("invalid delivery checkpoint"))
        }
        _ => Err(Error::Invalid("unsupported delivery checkpoint")),
    }
}

fn encode_checkpoint<T: Serialize>(version: i64, value: &T) -> Result<Vec<u8>, Error> {
    if version <= 0 {
        return Err(Error::Invalid("invalid checkpoint version"));
    }
    serde_json::to_vec(value).map_err(|_| Error::Invalid("cannot encode checkpoint"))
}

/// The start of a write transaction: replace the checkpoint of the
/// request a delivery froze.
fn store_checkpoint<T: SyncTx>(
    tx: &T,
    (seq, revision): (i64, i64),
    owner: &str,
    version: i64,
    bytes: &[u8],
) -> Result<(), T::Error> {
    // Progress in another format is never overwritten.
    let current = held(tx, seq, revision, owner)?;
    let (format, _) = tx.checkpoint(seq)?;
    if !current || format.is_some_and(|format| format != version) {
        return Err(Error::Invalid("stale or unsupported checkpoint").into());
    }
    tx.set_checkpoint(seq, Some((version, bytes)))
}

/// K names persisted rows through [`OutboxKey`]. R is a persisted wire
/// format. Version numbers are local to the queue, independent of schema versions.
pub struct Outbox<K, R> {
    name: &'static str,
    version: i64,
    decode: fn(i64, &[u8]) -> Option<R>,
    marker: PhantomData<fn(K) -> R>,
}

impl<K: OutboxKey, R: Serialize + DeserializeOwned> Outbox<K, R> {
    pub const fn new(name: &'static str) -> Self {
        Self {
            name,
            version: 1,
            decode: |version, bytes| match version {
                1 => serde_json::from_slice(bytes).ok(),
                _ => None,
            },
            marker: PhantomData,
        }
    }

    /// New writes use the current JSON representation. Decode old versions
    /// from the frozen bytes alone. None means corrupt *known* data.
    /// A newer version is never passed to the decoder, rewritten or parked.
    pub const fn with_format(self, version: i64, decode: fn(i64, &[u8]) -> Option<R>) -> Self {
        assert!(version > 0);
        Self {
            version,
            decode,
            ..self
        }
    }

    /// Coalesce unfinished changes. Never replace a request already on the wire.
    pub fn schedule<T: SyncTx>(&self, tx: &T, key: K, owner: &str) -> Result<(), T::Error> {
        #[cfg(feature = "tracing")]
        let _span = tracing::debug_span!(target: "whit_sync", "sync.schedule").entered();
        let target = key.to_key();
        match tx.find(self.name, &target)? {
            None => tx.insert(self.name, &target, owner, None)?,
            Some(row) if !row.immutable && row.owner == owner => {
                tx.set_revision(row.seq, row.revision + 1)?;
            }
            Some(_) => return Err(Error::Invalid("immutable operation or owner mismatch").into()),
        }
        tx.scheduled();
        Ok(())
    }

    /// Run a local write and schedule the key it returns in the same
    /// transaction. The closure returns its result and the key to sync.
    pub fn schedule_with<S: Store, T>(
        &self,
        store: &S,
        owner: &str,
        write: impl FnOnce(&Tx<'_, S>) -> Result<(T, K), S::Error>,
    ) -> Result<T, S::Error> {
        store.write(|tx| {
            let (value, key) = write(tx)?;
            self.schedule(tx, key, owner)?;
            Ok(value)
        })
    }

    /// Capture a command now. Duplicate operation IDs fail instead of overwriting work.
    pub fn enqueue<T: SyncTx>(
        &self,
        tx: &T,
        key: K,
        owner: &str,
        request: &R,
    ) -> Result<(), T::Error> {
        #[cfg(feature = "tracing")]
        let _span = tracing::debug_span!(target: "whit_sync", "sync.enqueue").entered();
        let payload: Vec<u8> = encode(request)?;
        let target = key.to_key();
        if tx.find(self.name, &target)?.is_some() {
            return Err(Error::Invalid("operation is already queued").into());
        }
        tx.insert(self.name, &target, owner, Some((self.version, &payload)))?;
        tx.scheduled();
        Ok(())
    }

    /// Run a local write and enqueue the request it returns under
    /// `operation` in the same transaction. The closure must produce a
    /// request, so a command cannot commit without its delivery.
    pub fn enqueue_with<S: Store, T>(
        &self,
        store: &S,
        owner: &str,
        operation: K,
        write: impl FnOnce(&Tx<'_, S>) -> Result<(T, R), S::Error>,
    ) -> Result<T, S::Error> {
        store.write(|tx| {
            let (value, request) = write(tx)?;
            self.enqueue(tx, operation, owner, &request)?;
            Ok(value)
        })
    }

    /// Cancellation is safe only while no remote effect is possible.
    pub fn cancel_pending<T: SyncTx>(&self, tx: &T, key: K) -> Result<bool, T::Error> {
        #[cfg(feature = "tracing")]
        let _span = tracing::debug_span!(target: "whit_sync", "sync.cancel_pending").entered();
        match tx.find(self.name, &key.to_key())? {
            Some(row) if row.frozen.is_none() => {
                tx.remove(row.seq)?;
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    #[cfg(test)]
    pub fn keys<T: SyncTx>(&self, tx: &T) -> Result<Vec<K>, T::Error> {
        let rows = tx.page(self.name, 0, i64::MAX, usize::MAX)?;
        Ok(rows
            .into_iter()
            .map(|row| K::from_key(row.target).expect("a key of this queue"))
            .collect())
    }

    /// One write transaction: find the request to send for `key`, freezing
    /// it first if it is new.
    fn reserve<B: Backend, P: Push<B, K, R>>(
        &self,
        tx: &B::Tx<'_>,
        key: &K,
        push: &P,
    ) -> Result<Reservation<R>, P::Error> {
        let target = key.to_key();
        let Some(row) = tx.find(self.name, &target)? else {
            return Ok(Reservation::Skipped);
        };
        if row.owner != push.owner() {
            return Err(invalid::<B, _>("operation belongs to a different owner"));
        }
        let (seq, revision) = (row.seq, row.revision);
        if let Some(frozen) = row.frozen {
            if frozen.version > self.version {
                return Ok(Reservation::Unsupported(seq, frozen.revision));
            }
            let Some(request) = (self.decode)(frozen.version, &frozen.payload) else {
                // Ownership and transaction errors still fail closed. Only an
                // individual wire-format error can move to quarantine.
                tx.quarantine(seq)?;
                push.quarantined(tx, key)?;
                return Ok(Reservation::Quarantined);
            };
            return Ok(Reservation::Ready(Attempt {
                seq,
                revision: frozen.revision,
                request,
            }));
        }
        // The callback may schedule another edit, even for this key. Only
        // consume or freeze the revision we handed to it.
        let request = match push.prepare(tx, key)? {
            Prepare::Ready(request) => request,
            outcome @ (Prepare::Skip | Prepare::Reject(_)) => {
                // A callback may have cancelled the schedule or superseded
                // it. Only a replacement needs another pass through the queue.
                let rescheduled = match tx.get(seq)? {
                    Some(now) if now.revision == revision => {
                        if now.frozen.is_some() {
                            return Err(invalid::<B, _>("outbox revision was not consumed"));
                        }
                        tx.remove(seq)?;
                        false
                    }
                    Some(_) => true,
                    None => tx.find(self.name, &target)?.is_some(),
                };
                return Ok(Reservation::Consumed {
                    rejection: match outcome {
                        Prepare::Reject(reason) => Some(reason),
                        _ => None,
                    },
                    rescheduled,
                });
            }
        };
        let frozen = Frozen {
            revision,
            version: self.version,
            payload: encode::<_, B::Error>(&request)?,
        };
        match tx.get(seq)? {
            Some(now) if now.frozen.is_none() => tx.set_frozen(seq, Some(&frozen))?,
            _ => return Ok(Reservation::Skipped),
        }
        Ok(Reservation::Ready(Attempt {
            seq,
            revision,
            request,
        }))
    }

    /// One write transaction: apply the reply and consume what it settles.
    fn settle<B: Backend, P: Push<B, K, R>>(
        &self,
        tx: &B::Tx<'_>,
        key: &K,
        attempt: &Attempt<R>,
        reply: P::Reply,
        push: &P,
    ) -> Result<Decision<P::Error>, P::Error> {
        let sent = |row: &Entry| {
            let frozen = row.frozen.as_ref();
            frozen.is_some_and(|frozen| frozen.revision == attempt.revision)
        };
        let Some(row) = tx.get(attempt.seq)?.filter(sent) else {
            return Err(invalid::<B, _>("delivery is no longer queued"));
        };
        let revision = if row.revision == attempt.revision {
            Revision::Current
        } else {
            Revision::Superseded
        };
        let decision = push.apply(tx, key, &attempt.request, reply, revision)?;
        match decision {
            Decision::Retry | Decision::Stop(_) => {}
            Decision::Done | Decision::Rejected if !row.immutable => {
                // An apply callback can itself schedule more work in this transaction.
                match tx.get(attempt.seq)? {
                    Some(now) if sent(&now) && now.revision == attempt.revision => {
                        tx.remove(attempt.seq)?;
                    }
                    // The newer edit starts over: no request, no progress.
                    Some(_) => {
                        tx.set_frozen(attempt.seq, None)?;
                        tx.set_checkpoint(attempt.seq, None)?;
                    }
                    None => {}
                }
            }
            _ => tx.remove(attempt.seq)?,
        }
        Ok(decision)
    }

    /// No transaction or storage session escapes next() or settle().
    /// The caller chooses how to send each request, including awaiting I/O.
    pub fn deliveries<'a, S: Store, P: Push<S::Backend, K, R, Error = S::Error>>(
        &'a self,
        store: &'a S,
        push: &'a P,
        batch: &'a mut Batch,
    ) -> Deliveries<'a, K, R, S, P> {
        Deliveries {
            queue: self,
            store,
            push,
            batch,
            scan: Scan::new(self.name),
        }
    }
}

/// Scan once per round so one busy key cannot starve the other keys.
/// A new round picks up edits scheduled during the previous round.
pub struct Deliveries<'a, K, R, S, P> {
    queue: &'a Outbox<K, R>,
    store: &'a S,
    push: &'a P,
    batch: &'a mut Batch,
    scan: Scan<K>,
}

impl<K, R, S, P> Deliveries<'_, K, R, S, P>
where
    K: OutboxKey,
    R: Serialize + DeserializeOwned,
    S: Store,
    P: Push<S::Backend, K, R, Error = S::Error>,
{
    /// The returned delivery borrows this scan until settled or dropped.
    #[expect(
        clippy::should_implement_trait,
        reason = "Iterator cannot lend its mutable borrow to each delivery"
    )]
    pub fn next(&mut self) -> Result<Option<Delivery<'_, Self, K, R>>, S::Error> {
        #[cfg(feature = "tracing")]
        let _phase = self.batch.span().entered();
        self.batch.back_off_unsettled();
        let name = self.queue.name;
        loop {
            match self.scan.ask(self.batch) {
                Ask::Done => return Ok(None),
                Ask::Boundary => {
                    let through = self.store.read(|tx| tx.last(name))?;
                    self.scan.bounded(through);
                }
                Ask::Page { after, through } => {
                    let rows = self
                        .store
                        .read(|tx| tx.page(name, after, through, scan::PAGE))?;
                    let more = self.scan.paged(self.batch, rows);
                    if !more.map_err(<S::Backend as Backend>::Error::from)? {
                        return Ok(None);
                    }
                }
                Ask::Reserve => {
                    let key = self.scan.reserving();
                    let outcome = self
                        .store
                        .write(|tx| self.queue.reserve(tx, key, self.push));
                    let outcome = match Committed::by(outcome) {
                        Ok(outcome) => outcome,
                        Err(error) => {
                            self.scan.refused();
                            return Err(error);
                        }
                    };
                    match self.scan.reserved(self.batch, outcome) {
                        Reserved::Deliver(key, attempt) => {
                            return Ok(Some(Delivery {
                                #[cfg(feature = "tracing")]
                                trace: diagnostics::Attempt::new(),
                                pending: self,
                                key,
                                attempt,
                            }));
                        }
                        Reserved::Rejected(reason) => {
                            // Diagnostics must not interrupt a committed scan.
                            let push = self.push;
                            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                push.on_prepare_rejected(reason);
                            }));
                        }
                        Reserved::Skipped => {}
                    }
                }
            }
        }
    }
}

/// A receipt is tied to the frozen request and its original store. Borrowing
/// the batch exclusively prevents the next delivery until this one is done.
/// Dropping it leaves the frozen payload in the store. If the step then fails,
/// that failure decides when it is sent again. If the run goes on, it is
/// retried after a backoff, as with [`Decision::Retry`].
#[must_use = "settle the reply or leave the request frozen for replay"]
pub struct Delivery<'a, D, K, R> {
    #[cfg(feature = "tracing")]
    trace: diagnostics::Attempt,
    pending: &'a mut D,
    key: K,
    attempt: Attempt<R>,
}

impl<D, K, R> Delivery<'_, D, K, R> {
    /// Parent a synchronous transport with in_scope or an async one with Instrument.
    #[cfg(feature = "tracing")]
    pub fn span(&self) -> tracing::Span {
        self.trace.span.clone()
    }

    /// The key can identify an immutable command. A coalesced target
    /// needs its own per-operation identity in the request.
    pub fn request(&self) -> (&K, &R) {
        (&self.key, &self.attempt.request)
    }
}

impl<K, R, S, P> Delivery<'_, Deliveries<'_, K, R, S, P>, K, R>
where
    K: OutboxKey,
    R: Serialize + DeserializeOwned,
    S: Store,
    P: Push<S::Backend, K, R, Error = S::Error>,
{
    /// Resume an app-defined, versioned checkpoint for this exact frozen
    /// request. An unknown or malformed checkpoint is an error, never a
    /// reason to restart the operation as if it had no remote effects.
    pub fn load_checkpoint<T: DeserializeOwned>(
        &self,
        version: i64,
    ) -> Result<Option<T>, S::Error> {
        #[cfg(feature = "tracing")]
        let _span = tracing::debug_span!(target: "whit_sync", parent: &self.trace.span, "sync.load_checkpoint").entered();
        let (seq, revision) = (self.attempt.seq, self.attempt.revision);
        let owner = self.pending.push.owner();
        let stored = self
            .pending
            .store
            .read(|tx| stored_checkpoint(tx, seq, revision, owner))?;
        Ok(decode_checkpoint(stored, version).map_err(<S::Backend as Backend>::Error::from)?)
    }

    /// Persist progress and any associated domain receipt atomically.
    /// No transaction is held across transport. A newer scheduled revision
    /// does not replace the checkpoint until this delivery is settled.
    pub fn checkpoint<T: Serialize>(
        &self,
        version: i64,
        value: &T,
        apply: impl FnOnce(&Tx<'_, S>) -> Result<(), S::Error>,
    ) -> Result<(), S::Error> {
        #[cfg(feature = "tracing")]
        let _span =
            tracing::debug_span!(target: "whit_sync", parent: &self.trace.span, "sync.checkpoint")
                .entered();
        let bytes =
            encode_checkpoint(version, value).map_err(<S::Backend as Backend>::Error::from)?;
        let id = (self.attempt.seq, self.attempt.revision);
        let owner = self.pending.push.owner();
        self.pending.store.write(|tx| {
            store_checkpoint(tx, id, owner, version, &bytes)?;
            apply(tx)
        })
    }

    pub fn settle(self, reply: P::Reply) -> Result<(), S::Error> {
        #[cfg(feature = "tracing")]
        let mut trace = self.trace;
        #[cfg(feature = "tracing")]
        let _entered = trace.span.clone().entered();
        let pending = self.pending;
        let decision = pending.store.write(|tx| {
            pending
                .queue
                .settle(tx, &self.key, &self.attempt, reply, pending.push)
        });
        #[cfg(feature = "tracing")]
        trace.settled(&decision);
        pending
            .batch
            .settled(pending.queue.name, &self.attempt, Committed::by(decision)?)
    }
}

enum Reservation<R> {
    Ready(Attempt<R>),
    Skipped,
    Consumed {
        rejection: Option<&'static str>,
        rescheduled: bool,
    },
    Quarantined,
    Unsupported(i64, i64),
}

struct Attempt<R> {
    seq: i64,
    revision: i64,
    request: R,
}

#[derive(Default)]
pub struct Batch {
    #[cfg(feature = "tracing")]
    phase: Option<tracing::Span>,
    blocked: HashSet<(i64, i64)>,
    /// The delivery handed out last, until its settlement commits. Its
    /// alarm is gone, so the run must not go on and forget it.
    unsettled: Option<(&'static str, (i64, i64))>,
    pub sent: u32,
    /// Unknown outcomes kept for a later run ([`Decision::Retry`]).
    pub retried: u32,
    /// Committed rejections during preparation ([`Prepare::Reject`]) or
    /// settlement ([`Decision::Rejected`]).
    pub rejected: u32,
    pub parked: u32,
    /// Undecodable requests moved to `sync_quarantine`.
    pub quarantined: u32,
    /// Frozen requests that need a newer decoder. They remain in the queue.
    pub unsupported: u32,
    scan_limit: Option<u32>,
    scans: HashMap<&'static str, u32>,
    exhausted: bool,
    /// The caller of an awaited scan gave it up before it had scanned its
    /// queue. Nothing in this run takes that back.
    unfinished: bool,
    clock: Option<Deadlines>,
}

/// Retry state that outlives a run, keyed by `(seq, frozen revision)`.
#[derive(Clone, Default)]
struct Retries(Arc<Mutex<HashMap<(i64, i64), Retry>>>);

/// Three separate things with separate lifetimes. `failures` lasts until
/// the delivery succeeds. `not_before` holds attempts back until the
/// backoff ends. `alarm` asks for one job and is gone once a job takes it.
#[cfg_attr(test, derive(Clone))]
struct Retry {
    queue: &'static str,
    failures: Failures,
    not_before: NotBefore,
    alarm: Alarm,
}

struct Deadlines {
    time: Arc<dyn Clock>,
    backoff: Backoff,
    retries: Retries,
}

impl Batch {
    /// A scan or concurrent wake was deferred by the budget, or the
    /// caller of an awaited scan gave up while it was under way. Schedule
    /// a fresh run after the driver finishes. This does not guarantee backlog.
    pub fn exhausted(&self) -> bool {
        self.exhausted || self.unfinished
    }

    /// The earliest alarm the runner holds for a failed delivery,
    /// including deliveries this run did not reach. An alarm belongs to
    /// one job: a push pass takes every alarm that is due when it starts,
    /// and an attempt takes its delivery's alarm. So this is in the past
    /// only for a delivery that became due after the job started. Only
    /// batches from a [`Runner`] track deadlines.
    pub fn next_retry(&self) -> Option<Instant> {
        let clock = self.clock.as_ref()?;
        let retries = clock.retries.0.lock().unwrap();
        retries.values().filter_map(|retry| retry.alarm.at()).min()
    }

    /// A delivery that failed earlier waits for its own backoff, so new
    /// work does not resend it.
    fn deferred(&mut self, seq: i64, revision: i64) -> bool {
        let Some(clock) = &self.clock else {
            return false;
        };
        let now = clock.time.now();
        matches!(
            clock.retries.0.lock().unwrap().get(&(seq, revision)),
            Some(retry) if !retry.not_before.allows(now)
        )
    }

    /// A settlement committed. Count it and keep or drop the delivery's
    /// retry state, the same for every kind of store.
    fn settled<R, E>(
        &mut self,
        queue: &'static str,
        attempt: &Attempt<R>,
        decision: Committed<Decision<E>>,
    ) -> Result<(), E> {
        let decision = decision.into_inner();
        self.unsettled = None;
        let id = (attempt.seq, attempt.revision);
        match decision {
            Decision::Retry => self.back_off(queue, id),
            // A session-wide failure. The host classifies it as a
            // `Failure`, which decides when the job runs again. The
            // delivery itself keeps its count and gets no deadline here.
            Decision::Stop(_) => {}
            _ => {
                self.blocked.remove(&id);
                self.forget(id);
            }
        }
        match decision {
            Decision::Done => self.sent += 1,
            Decision::Park => self.parked += 1,
            Decision::Retry => self.retried += 1,
            Decision::Rejected => self.rejected += 1,
            Decision::Stop(e) => return Err(e),
        }
        Ok(())
    }

    fn back_off(&mut self, queue: &'static str, id: (i64, i64)) {
        let Some(clock) = &self.clock else {
            return;
        };
        // Count from the settlement, not from the start of the run: an
        // earlier delivery in the same run can take a long time.
        let now = clock.time.now();
        let mut retries = clock.retries.0.lock().unwrap();
        let retry = retries.entry(id).or_insert_with(|| Retry {
            queue,
            failures: Failures::default(),
            not_before: NotBefore::now(now),
            alarm: Alarm::default(),
        });
        retry.not_before = retry.failures.record(&clock.backoff, now);
        retry.alarm = retry.not_before.alarm();
    }

    /// The run goes on past a delivery that was dropped, or whose settlement
    /// failed. Its outcome is unknown, as after [`Decision::Retry`]. If the
    /// step fails instead, the job's failure decides when it is sent again.
    fn back_off_unsettled(&mut self) {
        if let Some((queue, id)) = self.unsettled.take() {
            self.back_off(queue, id);
        }
    }

    fn forget(&mut self, id: (i64, i64)) {
        if let Some(clock) = &self.clock {
            clock.retries.0.lock().unwrap().remove(&id);
        }
    }

    fn take_alarm(&mut self, id: (i64, i64)) {
        if let Some(clock) = &self.clock
            && let Some(retry) = clock.retries.0.lock().unwrap().get_mut(&id)
        {
            retry.alarm.take();
        }
    }

    /// A push pass starts now. It scans every delivery whose backoff has
    /// ended, or ends early and the job's report asks for another job.
    /// Either way the alarms that are due have done their part, except
    /// for deliveries this run already attempted: it will not attempt
    /// them again, so their alarms are left for the next job.
    fn take_due_alarms(&mut self) {
        if let Some(clock) = &self.clock {
            let now = clock.time.now();
            for (id, retry) in clock.retries.0.lock().unwrap().iter_mut() {
                if !self.blocked.contains(id) {
                    retry.alarm.take_due(now);
                }
            }
        }
    }

    fn retries_of(&self, queue: &'static str) -> HashSet<(i64, i64)> {
        let Some(clock) = &self.clock else {
            return HashSet::new();
        };
        let retries = clock.retries.0.lock().unwrap();
        retries
            .iter()
            .filter(|(_, retry)| retry.queue == queue)
            .map(|(id, _)| *id)
            .collect()
    }

    fn begin_scan(&mut self, queue: &'static str) -> bool {
        let Some(limit) = self.scan_limit else {
            return true;
        };
        let used = self.scans.entry(queue).or_default();
        if *used >= limit {
            self.exhausted = true;
            return false;
        }
        *used += 1;
        true
    }

    fn all_spent(&self) -> bool {
        self.scan_limit.is_some_and(|limit| {
            limit == 0 || (!self.scans.is_empty() && self.scans.values().all(|used| *used >= limit))
        })
    }
}

/// Local decision for a scheduled revision that has never been sent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Prepare<R> {
    /// Freeze this request for delivery and replay.
    Ready(R),
    /// Consume this revision silently because no work remains.
    Skip,
    /// Persist a local failure in the same transaction and consume this
    /// revision. After commit the batch counts one rejection and scans on.
    /// Supply a fixed, non-sensitive diagnostic code. Never include user data.
    Reject(&'static str),
}

pub enum Decision<E> {
    Done,
    /// The app stored a conflict or otherwise took ownership of the latest intent.
    Park,
    /// Definite rejection. Persist failure in apply, consume just that
    /// revision and allow a newer scheduled edit to proceed.
    Rejected,
    /// Unknown outcome. Keep the exact request for a future run.
    Retry,
    /// Persist failure state before propagating a session-wide failure.
    /// The runner does not back off this delivery: the host classifies
    /// the error, for example as a [`Failure`], and that decides when the
    /// job runs again.
    Stop(E),
}

/// Whether a local change followed the snapshot being acknowledged.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Revision {
    Current,
    Superseded,
}

/// prepare and apply run inside write transactions. Both must be local.
/// The transport belongs to the caller and may repeat after interruption.
pub trait Push<B: Backend, K, R> {
    type Error: From<B::Error>;
    type Reply;
    fn owner(&self) -> &str;
    /// Runs atomically with moving an unreadable frozen request out of the active queue.
    fn quarantined(&self, _tx: &B::Tx<'_>, _key: &K) -> Result<(), Self::Error> {
        Ok(())
    }
    /// Called only before freezing. Use [`Prepare::Reject`] for a permanent
    /// failure specific to this revision. Returning an error rolls back
    /// the transaction and stops the scan.
    fn prepare(&self, tx: &B::Tx<'_>, key: &K) -> Result<Prepare<R>, Self::Error>;
    /// Receive the fixed reason once the rejection commits, outside the
    /// transaction. This diagnostic hook runs even without tracing.
    fn on_prepare_rejected(&self, _reason: &'static str) {}
    /// For Superseded, preserve newer edits while advancing remote metadata.
    fn apply(
        &self,
        tx: &B::Tx<'_>,
        key: &K,
        request: &R,
        reply: Self::Reply,
        revision: Revision,
    ) -> Result<Decision<Self::Error>, Self::Error>;
}

/// One per account. Besides coalescing runs, it remembers when each
/// delivery that returned [`Decision::Retry`] may be attempted again.
/// The deadlines live in memory: a new process retries at once.
pub struct Runner {
    state: AtomicU8,
    backoff: Backoff,
    retries: Retries,
    clock: Arc<dyn Clock>,
}

impl Default for Runner {
    fn default() -> Self {
        Self::new(Backoff::default())
    }
}

/// Coalesce concurrent wakes, including those arriving during the pull phase.
impl Runner {
    /// Space out retries of each failing delivery with `backoff`.
    pub fn new(backoff: Backoff) -> Self {
        Self::with_clock(backoff, Arc::new(SystemClock))
    }

    /// Read retry deadlines from `clock`, for example a simulated one in tests.
    pub fn with_clock(backoff: Backoff, clock: Arc<dyn Clock>) -> Self {
        Self {
            state: AtomicU8::new(IDLE),
            backoff,
            retries: Retries::default(),
            clock,
        }
    }

    /// An independent copy for model checks, reading `clock`.
    #[cfg(test)]
    pub(crate) fn fork(&self, clock: Arc<dyn Clock>) -> Self {
        let retries = self.retries.0.lock().unwrap().clone();
        Self {
            state: AtomicU8::new(self.state.load(Ordering::Acquire)),
            backoff: self.backoff,
            retries: Retries(Arc::new(Mutex::new(retries))),
            clock,
        }
    }

    /// Make every failing delivery due now, for example when the app
    /// returns to the foreground or regains connectivity. The failure
    /// counts start again.
    pub fn retry_now(&self) {
        self.retries.0.lock().unwrap().clear();
    }

    /// A concurrent start only requests another pass. The runner's clock
    /// decides which failed deliveries are due.
    pub fn start(&self) -> Run<'_> {
        // Retry if the owner finished between observing it and requesting
        // another pass. In that case this caller can acquire the idle runner.
        let mut state = self.state.load(Ordering::Acquire);
        let acquired = loop {
            let next = if state == IDLE { RUNNING } else { REQUESTED };
            match self
                .state
                .compare_exchange_weak(state, next, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(previous) => break previous == IDLE,
                Err(observed) => state = observed,
            }
        };
        let mut batch = Batch {
            clock: Some(Deadlines {
                time: self.clock.clone(),
                backoff: self.backoff,
                retries: self.retries.clone(),
            }),
            ..Batch::default()
        };
        if acquired {
            // Even if the job fails before its first pass.
            batch.take_due_alarms();
        }
        Run {
            #[cfg(feature = "tracing")]
            root: diagnostics::start(acquired),
            owner: acquired.then_some(&self.state),
            phase: Phase::Start,
            batch,
        }
    }
}
const IDLE: u8 = 0;
const RUNNING: u8 = 1;
const REQUESTED: u8 = 2;

/// Lives across the whole pass including any await points and optional pull.
/// A concurrent start only requests another pass and gets an empty run.
pub struct Run<'a> {
    #[cfg(feature = "tracing")]
    root: Option<tracing::Span>,
    owner: Option<&'a AtomicU8>,
    phase: Phase,
    pub batch: Batch,
}

enum Phase {
    Start,
    Pull,
    Drain,
}

/// One full sync pushes, pulls once, then drains wakes received in either phase.
pub enum Step<'a> {
    Push(&'a mut Batch),
    /// The pushes so far, for example to hold back a pull while a
    /// request in an unsupported format is still queued.
    Pull(&'a Batch),
}

impl Run<'_> {
    /// This run owns the account's sync (a concurrent start does not).
    pub fn owns(&self) -> bool {
        self.owner.is_some()
    }

    /// End this run early with a job failure and return its accumulated batch.
    /// Use instead of dropping an unfinished run when the failure is known.
    pub fn fail(mut self, failure: Failure) -> Batch {
        #[cfg(feature = "tracing")]
        self.close_trace(match failure {
            Failure::Interrupted => "interrupted",
            _ => "failed",
        });
        #[cfg(not(feature = "tracing"))]
        let _ = failure;
        std::mem::take(&mut self.batch)
    }

    /// Bound scans per queue across this entire run, including wake-driven passes.
    /// Set before the first pass. Check Batch::exhausted after draining.
    pub fn limit_scans(&mut self, limit: u32) {
        self.batch.scan_limit = Some(limit);
    }

    /// A recoverable pull error can be returned after draining the remaining steps.
    pub fn next_step(&mut self) -> Option<Step<'_>> {
        if matches!(self.phase, Phase::Pull) {
            self.batch.back_off_unsettled();
            self.phase = Phase::Drain;
            #[cfg(feature = "tracing")]
            {
                self.batch.phase = Some(
                    tracing::info_span!(target: "whit_sync", parent: self.root.as_ref().and_then(tracing::Span::id), "sync.pull"),
                );
            }
            return Some(Step::Pull(&self.batch));
        }
        self.next_push().map(Step::Push)
    }

    /// Push-only clients can drive the same wake protocol without a pull.
    pub fn next_push(&mut self) -> Option<&mut Batch> {
        let owner = self.owner?;
        self.batch.back_off_unsettled();
        #[cfg(feature = "tracing")]
        let initial = matches!(self.phase, Phase::Start);
        if matches!(self.phase, Phase::Start) {
            self.phase = Phase::Pull;
        } else {
            self.phase = Phase::Drain;
            if self.batch.all_spent() {
                // A racing start either requests this run before the swap
                // or acquires the idle runner afterwards.
                if owner.swap(IDLE, Ordering::AcqRel) == REQUESTED {
                    self.batch.exhausted = true;
                }
                self.owner = None;
                #[cfg(feature = "tracing")]
                self.finish_trace();
                return None;
            }
            // A concurrent wake either acquires IDLE or requests this pass.
            if owner
                .compare_exchange(RUNNING, IDLE, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                self.owner = None;
                #[cfg(feature = "tracing")]
                self.finish_trace();
                return None;
            }
            owner.store(RUNNING, Ordering::Release);
        }
        #[cfg(feature = "tracing")]
        {
            self.batch.phase = Some(
                tracing::info_span!(target: "whit_sync", parent: self.root.as_ref().and_then(tracing::Span::id),
                "sync.push", trigger = if initial { "start" } else { "wake" }),
            );
        }
        self.batch.take_due_alarms();
        Some(&mut self.batch)
    }
}

impl Drop for Run<'_> {
    fn drop(&mut self) {
        if let Some(owner) = self.owner {
            owner.store(IDLE, Ordering::Release);
            #[cfg(feature = "tracing")]
            self.close_trace("interrupted");
        }
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests;
