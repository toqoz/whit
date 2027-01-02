//! A delivery's checkpoint over a store whose reads can fail. The scenarios
//! know no storage and run on SQLite and on rows in memory.
use std::cell::Cell;
use std::marker::PhantomData;
use whit_sync::memory::{Memory, MemoryTx};
use whit_sync::{
    Backend, Batch, Decision, Entry, Error, Frozen, Key, Outbox, Prepare, Push, Queued, Revision,
    Store, StoredCheckpoint, SyncTx, Tx,
};

const NOTES: Outbox<String, String> = Outbox::new("notes");
const BROKEN: &str = "the disk is gone";

/// Another store's transaction, whose `get` fails while `broken` is set.
/// Everything else goes to the store unchanged.
struct FlakyTx<'a, T> {
    inner: &'a T,
    broken: &'a Cell<bool>,
}

impl<T: SyncTx> SyncTx for FlakyTx<'_, T> {
    type Error = T::Error;

    fn find(&self, queue: &str, target: &Key) -> Result<Option<Entry>, T::Error> {
        self.inner.find(queue, target)
    }
    fn get(&self, seq: i64) -> Result<Option<Entry>, T::Error> {
        if self.broken.get() {
            return Err(Error::Invalid(BROKEN).into());
        }
        self.inner.get(seq)
    }
    fn insert(
        &self,
        queue: &str,
        target: &Key,
        owner: &str,
        command: Option<(i64, &[u8])>,
    ) -> Result<(), T::Error> {
        self.inner.insert(queue, target, owner, command)
    }
    fn set_revision(&self, seq: i64, revision: i64) -> Result<(), T::Error> {
        self.inner.set_revision(seq, revision)
    }
    fn set_frozen(&self, seq: i64, frozen: Option<&Frozen>) -> Result<(), T::Error> {
        self.inner.set_frozen(seq, frozen)
    }
    fn remove(&self, seq: i64) -> Result<(), T::Error> {
        self.inner.remove(seq)
    }
    fn quarantine(&self, seq: i64) -> Result<(), T::Error> {
        self.inner.quarantine(seq)
    }
    fn last(&self, queue: &str) -> Result<i64, T::Error> {
        self.inner.last(queue)
    }
    fn page(
        &self,
        queue: &str,
        after: i64,
        through: i64,
        limit: usize,
    ) -> Result<Vec<Queued>, T::Error> {
        self.inner.page(queue, after, through, limit)
    }
    fn checkpoint(&self, seq: i64) -> Result<StoredCheckpoint, T::Error> {
        self.inner.checkpoint(seq)
    }
    fn set_checkpoint(&self, seq: i64, checkpoint: Option<(i64, &[u8])>) -> Result<(), T::Error> {
        self.inner.set_checkpoint(seq, checkpoint)
    }
    fn position(&self, stream: &str) -> Result<Option<i64>, T::Error> {
        self.inner.position(stream)
    }
    fn set_position(&self, stream: &str, position: i64) -> Result<(), T::Error> {
        self.inner.set_position(stream, position)
    }
    fn scheduled(&self) {
        self.inner.scheduled();
    }
}

/// The backend `B` behind [`FlakyTx`].
struct Flaky<B>(PhantomData<B>);

struct FlakyStore<S> {
    store: S,
    broken: Cell<bool>,
}

type Fault<S> = <<S as Store>::Backend as Backend>::Error;

trait Fixture: Store<Backend: Backend<Error: std::fmt::Display>, Error = Fault<Self>> + Sized {
    fn open(dir: &tempfile::TempDir) -> Self;
    fn break_reads(&self, broken: bool);
}

impl Backend for Flaky<Memory> {
    type Error = Error;
    type Tx<'a> = FlakyTx<'a, MemoryTx<()>>;
}

impl Store for FlakyStore<Memory> {
    type Backend = Flaky<Memory>;
    type Error = Error;
    fn read<T>(&self, f: impl FnOnce(&Tx<'_, Self>) -> Result<T, Error>) -> Result<T, Error> {
        let broken = &self.broken;
        self.store.read(|inner| f(&FlakyTx { inner, broken }))
    }
    fn write<T>(&self, f: impl FnOnce(&Tx<'_, Self>) -> Result<T, Error>) -> Result<T, Error> {
        let broken = &self.broken;
        self.store.write(|inner| f(&FlakyTx { inner, broken }))
    }
}

impl Fixture for FlakyStore<Memory> {
    fn open(_: &tempfile::TempDir) -> Self {
        Self {
            store: Memory::default(),
            broken: Cell::new(false),
        }
    }
    fn break_reads(&self, broken: bool) {
        self.broken.set(broken);
    }
}

#[cfg(feature = "sqlite")]
mod sqlite {
    use super::{Fixture, Flaky, FlakyStore, FlakyTx};
    use std::cell::Cell;
    use whit_sqlite::{Config, Database, Error, Session};
    use whit_sync::{Backend, SCHEMA, Sqlite, Store, Tx};

    impl Backend for Flaky<Sqlite> {
        type Error = Error;
        type Tx<'a> = FlakyTx<'a, Session<'a>>;
    }

    impl Store for FlakyStore<Database> {
        type Backend = Flaky<Sqlite>;
        type Error = Error;
        fn read<T>(&self, f: impl FnOnce(&Tx<'_, Self>) -> Result<T, Error>) -> Result<T, Error> {
            let broken = &self.broken;
            self.store.read(|inner| f(&FlakyTx { inner, broken }))
        }
        fn write<T>(&self, f: impl FnOnce(&Tx<'_, Self>) -> Result<T, Error>) -> Result<T, Error> {
            let broken = &self.broken;
            self.store.write(|inner| f(&FlakyTx { inner, broken }))
        }
    }

    impl Fixture for FlakyStore<Database> {
        fn open(dir: &tempfile::TempDir) -> Self {
            let path = dir.path().join("test.db");
            Self {
                store: Database::open(path, Config::default(), &[SCHEMA]).unwrap(),
                broken: Cell::new(false),
            }
        }
        fn break_reads(&self, broken: bool) {
            self.broken.set(broken);
        }
    }
}

struct Remote;

impl<B: Backend> Push<B, String, String> for Remote {
    type Error = B::Error;
    type Reply = ();
    fn owner(&self) -> &str {
        "user"
    }
    fn prepare(&self, _: &B::Tx<'_>, key: &String) -> Result<Prepare<String>, B::Error> {
        Ok(Prepare::Ready(key.clone()))
    }
    fn apply(
        &self,
        _: &B::Tx<'_>,
        _: &String,
        _: &String,
        (): (),
        _: Revision,
    ) -> Result<Decision<B::Error>, B::Error> {
        Ok(Decision::Done)
    }
}

fn message<T, E: std::fmt::Display>(result: Result<T, E>) -> String {
    match result {
        Ok(_) => "no error".into(),
        Err(error) => error.to_string(),
    }
}

fn schedule<S: Fixture>(db: &S) {
    let scheduled = db.write(|tx| NOTES.schedule(tx, "a".to_string(), "user"));
    assert_eq!(message(scheduled), "no error");
}

/// The row's frozen revision and its checkpoint as stored.
fn stored<S: Fixture>(db: &S) -> Option<(Option<i64>, StoredCheckpoint)> {
    let row = db.read(|tx| {
        let Some(row) = tx.find("notes", &Key::Text("a".into()))? else {
            return Ok(None);
        };
        let frozen = row.frozen.map(|frozen| frozen.revision);
        Ok(Some((frozen, tx.checkpoint(row.seq)?)))
    });
    row.unwrap_or_else(|_| panic!("the row cannot be read"))
}

/// A read that fails is not a stale delivery: the caller gets the store's
/// own error, and nothing is written.
fn a_failed_read_keeps_its_error<S: Fixture>() {
    let dir = tempfile::tempdir().unwrap();
    let db = S::open(&dir);
    schedule(&db);
    let mut batch = Batch::default();
    let mut pending = NOTES.deliveries(&db, &Remote, &mut batch);
    let Ok(Some(delivery)) = pending.next() else {
        panic!("the edit is queued");
    };
    assert_eq!(
        message(delivery.checkpoint(1, &"first", |_| Ok(()))),
        "no error"
    );

    db.break_reads(true);
    let saved = delivery.checkpoint(1, &"second", |_| panic!("applied after a failed read"));
    assert_eq!(message(saved), BROKEN);
    assert_eq!(message(delivery.load_checkpoint::<String>(1)), BROKEN);
    db.break_reads(false);

    // The earlier progress is still there, and the delivery still works.
    let loaded = delivery.load_checkpoint::<String>(1);
    assert_eq!(loaded.ok().flatten().as_deref(), Some("first"));
    db.break_reads(true);
    assert_eq!(message(delivery.settle(())), BROKEN);
    db.break_reads(false);
    assert_eq!(stored(&db).map(|row| row.0), Some(Some(1)));
}

/// A checkpoint belongs to one frozen request. The edit that follows it
/// starts without one, in whatever format.
fn a_newer_edit_starts_without_the_earlier_checkpoint<S: Fixture>() {
    let dir = tempfile::tempdir().unwrap();
    let db = S::open(&dir);
    schedule(&db);
    let mut batch = Batch::default();
    let mut pending = NOTES.deliveries(&db, &Remote, &mut batch);
    let Ok(Some(delivery)) = pending.next() else {
        panic!("the edit is queued");
    };
    let saved = delivery.checkpoint(1, &"uploaded", |_| Ok(()));
    assert_eq!(message(saved), "no error");

    // An edit during the delivery leaves the request and its progress.
    schedule(&db);
    let uploaded = (Some(1), Some(b"\"uploaded\"".to_vec()));
    assert_eq!(stored(&db), Some((Some(1), uploaded)));
    let loaded = delivery.load_checkpoint::<String>(1);
    assert_eq!(loaded.ok().flatten().as_deref(), Some("uploaded"));

    // The reply settles the first edit only. The row stays for the second.
    assert_eq!(message(delivery.settle(())), "no error");
    assert_eq!(stored(&db), Some((None, (None, None))));

    let Ok(Some(next)) = pending.next() else {
        panic!("the second edit is queued");
    };
    assert_eq!(message(next.load_checkpoint::<String>(1)), "no error");
    assert_eq!(next.load_checkpoint::<String>(1).ok().flatten(), None);
    // Nothing of the first format is left to refuse another one.
    assert_eq!(message(next.checkpoint(2, &7, |_| Ok(()))), "no error");
    assert_eq!(stored(&db), Some((Some(2), (Some(2), Some(b"7".to_vec())))));
    assert_eq!(message(next.settle(())), "no error");
    assert_eq!(stored(&db), None);
}

macro_rules! on {
    ($backend:ident, $store:ty) => {
        mod $backend {
            #[test]
            fn a_failed_read_keeps_its_error() {
                super::a_failed_read_keeps_its_error::<$store>();
            }

            #[test]
            fn a_newer_edit_starts_without_the_earlier_checkpoint() {
                super::a_newer_edit_starts_without_the_earlier_checkpoint::<$store>();
            }
        }
    };
}

on!(in_memory, super::FlakyStore<whit_sync::memory::Memory>);
#[cfg(feature = "sqlite")]
on!(in_sqlite, super::FlakyStore<whit_sqlite::Database>);
