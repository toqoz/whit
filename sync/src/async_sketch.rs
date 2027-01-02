//! Not the Web engine. A small copy of the `AsyncStore` the design asks
//! for, to check that it can be added later without changing the
//! decisions: the same `Scan`, `reserve`, `settle` and `Batch` bookkeeping
//! drive a store whose transactions are awaited, and send the same
//! requests in the same order as the synchronous `Deliveries`.
use super::*;
use crate::memory::{Memory, MemoryTx};
use std::cell::RefCell;
use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

type Fault<S> = <<S as AsyncStore>::Backend as Backend>::Error;
type AsyncTx<'a, S> = <<S as AsyncStore>::Backend as Backend>::Tx<'a>;

/// A store that commits later, such as IndexedDB. The callback stays
/// synchronous, so the rows it reads are declared before it runs.
trait AsyncStore {
    type Backend: Backend;
    type Error: From<Fault<Self>>;
    type Needs;
    async fn read<T>(
        &self,
        f: impl FnOnce(&AsyncTx<'_, Self>) -> Result<T, Fault<Self>>,
    ) -> Result<T, Self::Error>;
    async fn write<T>(
        &self,
        needs: Self::Needs,
        f: impl FnOnce(&AsyncTx<'_, Self>) -> Result<T, Self::Error>,
    ) -> Result<T, Self::Error>;
}

/// The rows a `Push` reads. `apply` may depend on the request and its reply.
trait Declare<K, R, Reply, Needs> {
    fn prepare(&self, key: &K) -> Needs;
    fn apply(&self, key: &K, request: &R, reply: &Reply) -> Needs;
}

struct AsyncDeliveries<'a, K, R, S, P> {
    queue: &'a Outbox<K, R>,
    store: &'a S,
    push: &'a P,
    batch: &'a mut Batch,
    scan: Scan<K>,
}

impl<K, R, S, P> AsyncDeliveries<'_, K, R, S, P>
where
    K: OutboxKey,
    R: Serialize + DeserializeOwned,
    S: AsyncStore,
    P: Push<S::Backend, K, R, Error = S::Error> + Declare<K, R, P::Reply, S::Needs>,
{
    async fn next(&mut self) -> Result<Option<(K, Attempt<R>)>, S::Error> {
        self.batch.back_off_unsettled();
        let name = self.queue.name;
        loop {
            match self.scan.ask(self.batch) {
                Ask::Done => return Ok(None),
                Ask::Boundary => {
                    let through = self.store.read(|tx| tx.last(name)).await?;
                    self.scan.bounded(through);
                }
                Ask::Page { after, through } => {
                    let page = |tx: &AsyncTx<'_, S>| tx.page(name, after, through, scan::PAGE);
                    let rows = self.store.read(page).await?;
                    let more = self.scan.paged(self.batch, rows);
                    if !more.map_err(Fault::<S>::from)? {
                        return Ok(None);
                    }
                }
                Ask::Reserve { id, key } => {
                    let needs = Declare::prepare(self.push, &key);
                    let reserve = |tx: &AsyncTx<'_, S>| self.queue.reserve(tx, &key, self.push);
                    let outcome = self.store.write(needs, reserve).await?;
                    match self.scan.reserved(self.batch, id, outcome) {
                        Reserved::Deliver(attempt) => return Ok(Some((key, attempt))),
                        Reserved::Rejected(reason) => self.push.on_prepare_rejected(reason),
                        Reserved::Skipped => {}
                    }
                }
            }
        }
    }

    async fn settle(
        &mut self,
        key: &K,
        attempt: &Attempt<R>,
        reply: P::Reply,
    ) -> Result<(), S::Error> {
        let needs = Declare::apply(self.push, key, &attempt.request, &reply);
        let settle = |tx: &AsyncTx<'_, S>| self.queue.settle(tx, key, attempt, reply, self.push);
        let decision = self.store.write(needs, settle).await?;
        self.batch.settled(self.queue.name, attempt, decision)
    }
}

/// Pending once, so every transaction really is awaited.
async fn later() {
    let mut waited = false;
    std::future::poll_fn(|_| {
        if std::mem::replace(&mut waited, true) {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    })
    .await;
}

fn block_on<T>(future: impl Future<Output = T>) -> T {
    let mut future = pin!(future);
    let mut context = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(value) = future.as_mut().poll(&mut context) {
            return value;
        }
    }
}

/// Rows in memory behind awaited transactions. It records what each
/// write declared.
struct Slow {
    memory: Memory<Vec<String>>,
    declared: RefCell<Vec<String>>,
}

impl AsyncStore for Slow {
    type Backend = Memory<Vec<String>>;
    type Error = Error;
    type Needs = String;

    async fn read<T>(
        &self,
        f: impl FnOnce(&MemoryTx<Vec<String>>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        later().await;
        self.memory.read(f)
    }

    async fn write<T>(
        &self,
        needs: String,
        f: impl FnOnce(&MemoryTx<Vec<String>>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        later().await;
        self.declared.borrow_mut().push(needs);
        let result = self.memory.write(f);
        later().await;
        result
    }
}

const NOTES: Outbox<String, String> = Outbox::new("notes");

#[derive(Clone, Copy, PartialEq)]
enum Reply {
    Done,
    Retry,
    Rejected,
    /// Applying the reply schedules the key again.
    Again,
}

/// Receipts go to the application data, in the same write as the row.
struct Remote;

impl Push<Memory<Vec<String>>, String, String> for Remote {
    type Error = Error;
    type Reply = Reply;
    fn owner(&self) -> &str {
        "user"
    }
    fn prepare(&self, _: &MemoryTx<Vec<String>>, key: &String) -> Result<Prepare<String>, Error> {
        Ok(match key.as_str() {
            "skip" => Prepare::Skip,
            "reject" => Prepare::Reject("edit.invalid"),
            _ => Prepare::Ready(format!("body of {key}")),
        })
    }
    fn apply(
        &self,
        tx: &MemoryTx<Vec<String>>,
        key: &String,
        _: &String,
        reply: Reply,
        _: Revision,
    ) -> Result<Decision<Error>, Error> {
        tx.app_mut()?.push(key.clone());
        Ok(match reply {
            Reply::Done => Decision::Done,
            Reply::Retry => Decision::Retry,
            Reply::Rejected => Decision::Rejected,
            Reply::Again => {
                NOTES.schedule(tx, key.clone(), "user")?;
                Decision::Done
            }
        })
    }
}

impl Declare<String, String, Reply, String> for Remote {
    fn prepare(&self, key: &String) -> String {
        format!("prepare {key}")
    }
    fn apply(&self, key: &String, request: &String, reply: &Reply) -> String {
        let again = if *reply == Reply::Again { " again" } else { "" };
        format!("apply {key} ({request}){again}")
    }
}

fn seeded() -> Memory<Vec<String>> {
    let memory = Memory::default();
    memory
        .write(|tx| {
            for key in ["a", "skip", "b", "reject", "c", "d"] {
                NOTES.schedule(tx, key.to_string(), "user")?;
            }
            NOTES.enqueue(tx, "command".to_string(), "user", &"go".to_string())
        })
        .unwrap();
    memory
}

fn reply(key: &str, attempt: usize) -> Reply {
    match (key, attempt) {
        ("b", _) => Reply::Retry,
        ("c", 0) => Reply::Again,
        ("d", _) => Reply::Rejected,
        _ => Reply::Done,
    }
}

type Outcome = (Vec<String>, [u32; 4], Vec<String>, Vec<String>);

/// What was sent, the batch's counts, the rows left and the receipts.
fn outcome(sent: Vec<String>, batch: &Batch, memory: &Memory<Vec<String>>) -> Outcome {
    let counts = [batch.sent, batch.retried, batch.rejected, batch.parked];
    let (left, receipts) = memory
        .read(|tx| Ok((NOTES.keys(tx)?, tx.app().clone())))
        .unwrap();
    (sent, counts, left, receipts)
}

#[test]
fn an_awaited_store_sends_what_a_synchronous_one_sends() {
    let memory = seeded();
    let mut batch = Batch::default();
    let mut sent = Vec::new();
    let mut pending = NOTES.deliveries(&memory, &Remote, &mut batch);
    while let Some(delivery) = pending.next().unwrap() {
        let key = delivery.request().0.clone();
        let attempt = sent.iter().filter(|k| **k == key).count();
        sent.push(key.clone());
        delivery.settle(reply(&key, attempt)).unwrap();
    }
    let synchronous = outcome(sent, &batch, &memory);

    let slow = Slow {
        memory: seeded(),
        declared: RefCell::default(),
    };
    let mut batch = Batch::default();
    let sent = block_on(async {
        let mut sent = Vec::new();
        let mut pending = AsyncDeliveries {
            queue: &NOTES,
            store: &slow,
            push: &Remote,
            batch: &mut batch,
            scan: Scan::new(NOTES.name),
        };
        while let Some((key, attempt)) = pending.next().await? {
            let earlier = sent.iter().filter(|k| **k == key).count();
            sent.push(key.clone());
            // The transport is awaited outside every transaction.
            later().await;
            pending.settle(&key, &attempt, reply(&key, earlier)).await?;
        }
        Ok::<_, Error>(sent)
    })
    .unwrap();
    let awaited = outcome(sent, &batch, &slow.memory);

    assert_eq!(awaited, synchronous);
    let (sent, counts, left, receipts) = awaited;
    assert_eq!(sent, ["a", "b", "c", "d", "command", "c"]);
    assert_eq!(counts, [4, 1, 2, 0]);
    assert_eq!(left, ["b"]);
    assert_eq!(receipts, sent);
    // What a write reads is known before it opens, also for a reply.
    let declared = slow.declared.borrow();
    assert_eq!(declared[0], "prepare a");
    assert!(declared.contains(&"apply c (body of c) again".to_string()));
}
