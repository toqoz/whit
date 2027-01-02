//! Deliveries over a store whose transactions are awaited. The decisions
//! are the ones of the synchronous path: the same [`Scan`], the same
//! `reserve` and `settle`, and the same bookkeeping in the [`Batch`].
//! Only the waiting differs.
#[cfg(feature = "tracing")]
use super::diagnostics;
use super::storage::AsyncTx;
use super::{
    Ask, AsyncStore, Attempt, Backend, Batch, Committed, Declare, Declared, Delivery, Outbox,
    OutboxKey, Pull, Push, Read, Reserved, Scan, SyncTx, decode_checkpoint, encode_checkpoint,
    invalid, scan, store_checkpoint, stored_checkpoint,
};
use serde::{Serialize, de::DeserializeOwned};

type Fault<S> = <<S as AsyncStore>::Backend as Backend>::Error;

impl<K: OutboxKey, R: Serialize + DeserializeOwned> Outbox<K, R> {
    /// The row of `key`, to declare before a callback schedules, enqueues
    /// or cancels it.
    pub fn row(&self, key: &K) -> Read {
        Read::Target {
            queue: self.name.into(),
            target: key.to_key(),
        }
    }

    /// As [`Outbox::deliveries`], over a store whose transactions are
    /// awaited. No transaction is open while the caller sends a request.
    pub fn deliveries_async<'a, S, P>(
        &'a self,
        store: &'a S,
        push: &'a P,
        batch: &'a mut Batch,
    ) -> AsyncDeliveries<'a, K, R, S, P>
    where
        S: AsyncStore,
        P: Push<S::Backend, K, R, Error = S::Error> + Declare<K, R, P::Reply, Needs = S::Needs>,
    {
        AsyncDeliveries {
            queue: self,
            store,
            push,
            batch,
            scan: Scan::new(self.name),
            seeking: false,
        }
    }
}

/// The scan of [`Deliveries`](crate::Deliveries), awaiting its store.
pub struct AsyncDeliveries<'a, K, R, S, P> {
    queue: &'a Outbox<K, R>,
    store: &'a S,
    push: &'a P,
    batch: &'a mut Batch,
    scan: Scan<K>,
    /// A call of `next` is looking for a request. It stays true if the
    /// caller drops that call while it waits.
    seeking: bool,
}

/// A scan changes the batch only with what its store has committed and
/// answered. A call of `next` that is dropped before an answer knows
/// nothing of that kind, so nothing of it is counted: not what a callback
/// computed, and not what the store may have saved all the same. The next
/// scan reads the store again. All a dropped scan tells the batch is that
/// its queue was not scanned to the end.
impl<K, R, S, P> Drop for AsyncDeliveries<'_, K, R, S, P> {
    fn drop(&mut self) {
        if self.seeking {
            // The run has to say so, whatever any other scan of it does.
            self.batch.unfinished = true;
        }
    }
}

impl<K, R, S, P> AsyncDeliveries<'_, K, R, S, P>
where
    K: OutboxKey,
    R: Serialize + DeserializeOwned,
    S: AsyncStore,
    P: Push<S::Backend, K, R, Error = S::Error> + Declare<K, R, P::Reply, Needs = S::Needs>,
{
    /// The returned delivery borrows this scan until settled or dropped.
    ///
    /// The caller can drop this future while it waits, and call `next`
    /// again. The scan then asks its store again for what it was waiting
    /// for, and a request that the store froze meanwhile is sent as it
    /// was frozen. If the scan itself is dropped instead, the run reports
    /// [`Batch::exhausted`], so that the driver starts another.
    ///
    /// A reservation whose answer the caller dropped is not counted,
    /// although the store may have saved it. [`Batch::rejected`] and
    /// [`Batch::quarantined`] can then be lower than what was saved, and
    /// `Push::on_prepare_rejected` is not called for it.
    pub async fn next(&mut self) -> Result<Option<Delivery<'_, Self, K, R>>, S::Error> {
        // A span is entered for each synchronous part only, never across
        // a wait.
        #[cfg(feature = "tracing")]
        let phase = self.batch.span();
        self.batch.back_off_unsettled();
        self.seeking = true;
        let found = self.find().await;
        self.seeking = false;
        let Some((key, attempt)) = found? else {
            return Ok(None);
        };
        #[cfg(feature = "tracing")]
        let _entered = phase.enter();
        Ok(Some(Delivery {
            #[cfg(feature = "tracing")]
            trace: diagnostics::Attempt::new(),
            pending: self,
            key,
            attempt,
        }))
    }

    /// The next request to send, frozen in the store. Every change to the
    /// batch follows an answer of the store, in one piece before the next
    /// wait.
    async fn find(&mut self) -> Result<Option<(K, Attempt<R>)>, S::Error> {
        #[cfg(feature = "tracing")]
        let phase = self.batch.span();
        let name = self.queue.name;
        loop {
            match self.scan.ask(self.batch) {
                Ask::Done => return Ok(None),
                Ask::Boundary => {
                    let rows = vec![Read::Last { queue: name.into() }];
                    let through = self.store.read(rows, |tx| tx.last(name)).await?;
                    self.scan.bounded(through);
                }
                Ask::Page { after, through } => {
                    let page = Read::Page {
                        queue: name.into(),
                        after,
                        through,
                        limit: scan::PAGE,
                    };
                    let read = |tx: &AsyncTx<'_, S>| tx.page(name, after, through, scan::PAGE);
                    let rows = self.store.read(vec![page], read).await?;
                    let more = self.scan.paged(self.batch, rows);
                    if !more.map_err(Fault::<S>::from)? {
                        return Ok(None);
                    }
                }
                Ask::Reserve => {
                    let key = self.scan.reserving();
                    let needs = self.push.prepare_needs(key).and(self.queue.row(key));
                    let reserve = |tx: &AsyncTx<'_, S>| self.queue.reserve(tx, key, self.push);
                    // If the caller gives up here, the scan keeps the row
                    // and asks the store for it again.
                    let answer = self.store.write(needs, reserve).await;
                    let outcome = match Committed::by(answer) {
                        Ok(outcome) => outcome,
                        Err(error) => {
                            self.scan.refused();
                            return Err(error);
                        }
                    };
                    #[cfg(feature = "tracing")]
                    let _entered = phase.enter();
                    match self.scan.reserved(self.batch, outcome) {
                        Reserved::Deliver(key, attempt) => return Ok(Some((key, attempt))),
                        // A panic here is not caught: the host rebuilds
                        // its core, and the next one replays the queue.
                        Reserved::Rejected(reason) => self.push.on_prepare_rejected(reason),
                        Reserved::Skipped => {}
                    }
                }
            }
        }
    }
}

impl<K, R, S, P> Delivery<'_, AsyncDeliveries<'_, K, R, S, P>, K, R>
where
    K: OutboxKey,
    R: Serialize + DeserializeOwned,
    S: AsyncStore,
    P: Push<S::Backend, K, R, Error = S::Error> + Declare<K, R, P::Reply, Needs = S::Needs>,
{
    /// As [`Delivery::load_checkpoint`] of the synchronous path.
    pub async fn load_checkpoint<T: DeserializeOwned>(
        &self,
        version: i64,
    ) -> Result<Option<T>, S::Error> {
        let (seq, revision) = (self.attempt.seq, self.attempt.revision);
        let owner = self.pending.push.owner();
        let read = |tx: &AsyncTx<'_, S>| stored_checkpoint(tx, seq, revision, owner);
        let stored = self.pending.store.read(vec![Read::Row(seq)], read).await?;
        Ok(decode_checkpoint(stored, version).map_err(Fault::<S>::from)?)
    }

    /// As [`Delivery::checkpoint`] of the synchronous path. `needs` says
    /// what `apply` reads.
    pub async fn checkpoint<T: Serialize>(
        &self,
        version: i64,
        value: &T,
        needs: Declared<S::Needs>,
        apply: impl FnOnce(&AsyncTx<'_, S>) -> Result<(), S::Error>,
    ) -> Result<(), S::Error> {
        let bytes = encode_checkpoint(version, value).map_err(Fault::<S>::from)?;
        let id = (self.attempt.seq, self.attempt.revision);
        let owner = self.pending.push.owner();
        let write = |tx: &AsyncTx<'_, S>| {
            store_checkpoint(tx, id, owner, version, &bytes)?;
            apply(tx)
        };
        self.pending
            .store
            .write(needs.and(Read::Row(id.0)), write)
            .await
    }

    /// Resolves once the reply and its acknowledgement are durable.
    pub async fn settle(self, reply: P::Reply) -> Result<(), S::Error> {
        #[cfg(feature = "tracing")]
        let mut trace = self.trace;
        let pending = self.pending;
        let needs = pending
            .push
            .apply_needs(&self.key, &self.attempt.request, &reply)
            .and(Read::Row(self.attempt.seq))
            .and(pending.queue.row(&self.key));
        let settle = |tx: &AsyncTx<'_, S>| {
            pending
                .queue
                .settle(tx, &self.key, &self.attempt, reply, pending.push)
        };
        let decision = pending.store.write(needs, settle).await;
        #[cfg(feature = "tracing")]
        trace.settled(&decision);
        pending
            .batch
            .settled(pending.queue.name, &self.attempt, Committed::by(decision)?)
    }
}

impl Pull {
    /// As [`Pull::position`], over a store whose transactions are awaited.
    pub async fn position_async<S: AsyncStore>(&self, store: &S) -> Result<i64, S::Error> {
        let read = |tx: &AsyncTx<'_, S>| Ok(tx.position(self.stream())?.unwrap_or(0));
        store.read(vec![self.row()], read).await
    }

    /// As [`Pull::completed`], over a store whose transactions are awaited.
    pub async fn completed_async<S: AsyncStore>(&self, store: &S) -> Result<bool, S::Error> {
        let read = |tx: &AsyncTx<'_, S>| Ok(tx.position(self.stream())?.is_some());
        store.read(vec![self.row()], read).await
    }

    /// As [`Pull::commit`], over a store whose transactions are awaited.
    /// `needs` says what `apply` reads.
    pub async fn commit_async<S: AsyncStore, T>(
        &self,
        store: &S,
        from: i64,
        to: i64,
        needs: Declared<S::Needs>,
        apply: impl FnOnce(&AsyncTx<'_, S>) -> Result<T, S::Error>,
    ) -> Result<T, S::Error> {
        let write = |tx: &AsyncTx<'_, S>| {
            if to < from || tx.position(self.stream())?.unwrap_or(0) != from {
                return Err(invalid::<S::Backend, _>("stale pull range"));
            }
            let result = apply(tx)?;
            tx.set_position(self.stream(), to)?;
            Ok(result)
        };
        store.write(needs.and(self.row()), write).await
    }

    fn row(&self) -> Read {
        Read::Position {
            stream: self.stream().into(),
        }
    }
}
