//! The rows in memory, next to application data of type `A`. Nothing is
//! persisted. Every transaction works on a copy of the whole state, so
//! this fits tests and small data, not a large store.
use crate::{Backend, Entry, Error, Frozen, Key, Queued, Store, StoredCheckpoint, SyncTx};
use std::cell::{Cell, Ref, RefCell, RefMut};
use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

/// A row of the queue or of the quarantine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stored {
    pub queue: String,
    pub target: Key,
    pub entry: Entry,
    /// The checkpoint's format and bytes.
    pub checkpoint: Option<(i64, Vec<u8>)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Rows {
    /// The last `seq` handed out. A removed row does not free its number.
    pub(crate) last_seq: i64,
    pub(crate) outbox: BTreeMap<i64, Stored>,
    quarantine: Vec<Stored>,
    cursors: BTreeMap<String, i64>,
}

/// One account's rows and application data. A write commits both or neither.
pub struct Memory<A = ()> {
    state: Mutex<(A, Rows)>,
    /// Held for a whole write, so writes run one at a time.
    writer: Mutex<()>,
    scheduled: Option<Box<dyn Fn() + Send + Sync>>,
}

impl<A: Default> Default for Memory<A> {
    fn default() -> Self {
        Self::new(A::default())
    }
}

impl<A> Memory<A> {
    pub fn new(app: A) -> Self {
        Self {
            state: Mutex::new((app, Rows::default())),
            writer: Mutex::new(()),
            scheduled: None,
        }
    }

    /// Call `handler` after each committed write that registered new work,
    /// once the store is free again. A rollback calls nothing.
    pub fn on_scheduled(mut self, handler: impl Fn() + Send + Sync + 'static) -> Self {
        self.scheduled = Some(Box::new(handler));
        self
    }

    #[cfg(test)]
    pub(crate) fn rows(&self) -> Rows {
        self.state.lock().unwrap().1.clone()
    }

    #[cfg(test)]
    pub(crate) fn set_rows(&self, rows: Rows) {
        self.state.lock().unwrap().1 = rows;
    }
}

impl<A: Clone> Memory<A> {
    fn begin(&self, writable: bool) -> MemoryTx<A> {
        // A panicking closure never reaches the commit, so the state
        // behind a poisoned lock is still the last committed one.
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        MemoryTx {
            app: RefCell::new(state.0.clone()),
            rows: RefCell::new(state.1.clone()),
            writable,
            scheduled: Cell::new(false),
        }
    }
}

impl<A: Clone> Backend for Memory<A> {
    type Error = Error;
    type Tx<'a> = MemoryTx<A>;
}

impl<A: Clone> Store for Memory<A> {
    type Backend = Self;
    type Error = Error;

    fn read<T>(&self, f: impl FnOnce(&MemoryTx<A>) -> Result<T, Error>) -> Result<T, Error> {
        f(&self.begin(false))
    }

    fn write<T>(&self, f: impl FnOnce(&MemoryTx<A>) -> Result<T, Error>) -> Result<T, Error> {
        let writer = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = self.begin(true);
        let value = f(&tx)?;
        let scheduled = tx.scheduled.get();
        *self.state.lock().unwrap_or_else(PoisonError::into_inner) =
            (tx.app.into_inner(), tx.rows.into_inner());
        drop(writer);
        if scheduled && let Some(handler) = &self.scheduled {
            handler();
        }
        Ok(value)
    }
}

/// A transaction's own copy of the state. Only a successful write keeps it.
pub struct MemoryTx<A> {
    app: RefCell<A>,
    rows: RefCell<Rows>,
    writable: bool,
    scheduled: Cell<bool>,
}

impl<A> MemoryTx<A> {
    /// The application data as of this transaction.
    pub fn app(&self) -> Ref<'_, A> {
        self.app.borrow()
    }

    /// Change the application data. Refused in a read.
    pub fn app_mut(&self) -> Result<RefMut<'_, A>, Error> {
        self.writing()?;
        Ok(self.app.borrow_mut())
    }

    /// The rows moved out of the queue because their request is unreadable.
    pub fn quarantined(&self) -> Vec<Stored> {
        self.rows.borrow().quarantine.clone()
    }

    fn writing(&self) -> Result<(), Error> {
        if self.writable {
            Ok(())
        } else {
            Err(Error::Invalid("write in a read transaction"))
        }
    }

    fn change(&self, seq: i64, change: impl FnOnce(&mut Stored)) -> Result<(), Error> {
        self.writing()?;
        if let Some(row) = self.rows.borrow_mut().outbox.get_mut(&seq) {
            change(row);
        }
        Ok(())
    }
}

impl<A> SyncTx for MemoryTx<A> {
    type Error = Error;

    fn find(&self, queue: &str, target: &Key) -> Result<Option<Entry>, Error> {
        let rows = self.rows.borrow();
        let mut found = rows
            .outbox
            .values()
            .filter(|row| row.queue == queue && row.target == *target);
        Ok(found.next().map(|row| row.entry.clone()))
    }

    fn get(&self, seq: i64) -> Result<Option<Entry>, Error> {
        Ok(self
            .rows
            .borrow()
            .outbox
            .get(&seq)
            .map(|row| row.entry.clone()))
    }

    fn insert(
        &self,
        queue: &str,
        target: &Key,
        owner: &str,
        command: Option<(i64, &[u8])>,
    ) -> Result<(), Error> {
        self.writing()?;
        if self.find(queue, target)?.is_some() {
            return Err(Error::Invalid("the target already has a row"));
        }
        let mut rows = self.rows.borrow_mut();
        rows.last_seq += 1;
        let seq = rows.last_seq;
        let entry = Entry {
            seq,
            owner: owner.into(),
            revision: 1,
            immutable: command.is_some(),
            frozen: command.map(|(version, payload)| Frozen {
                revision: 1,
                version,
                payload: payload.into(),
            }),
        };
        rows.outbox.insert(
            seq,
            Stored {
                queue: queue.into(),
                target: target.clone(),
                entry,
                checkpoint: None,
            },
        );
        Ok(())
    }

    fn set_revision(&self, seq: i64, revision: i64) -> Result<(), Error> {
        self.change(seq, |row| row.entry.revision = revision)
    }

    fn set_frozen(&self, seq: i64, frozen: Option<&Frozen>) -> Result<(), Error> {
        self.change(seq, |row| row.entry.frozen = frozen.cloned())
    }

    fn remove(&self, seq: i64) -> Result<(), Error> {
        self.writing()?;
        self.rows.borrow_mut().outbox.remove(&seq);
        Ok(())
    }

    fn quarantine(&self, seq: i64) -> Result<(), Error> {
        self.writing()?;
        let mut rows = self.rows.borrow_mut();
        if let Some(row) = rows.outbox.remove(&seq) {
            rows.quarantine.push(row);
        }
        Ok(())
    }

    fn last(&self, queue: &str) -> Result<i64, Error> {
        let rows = self.rows.borrow();
        let mut seqs = rows.outbox.iter().rev();
        Ok(seqs
            .find(|(_, row)| row.queue == queue)
            .map_or(0, |(seq, _)| *seq))
    }

    fn page(
        &self,
        queue: &str,
        after: i64,
        through: i64,
        limit: usize,
    ) -> Result<Vec<Queued>, Error> {
        if after >= through {
            return Ok(Vec::new());
        }
        Ok(self
            .rows
            .borrow()
            .outbox
            .range(after.saturating_add(1)..=through)
            .filter(|(_, row)| row.queue == queue)
            .take(limit)
            .map(|(seq, row)| Queued {
                seq: *seq,
                target: row.target.clone(),
                revision: row.entry.revision,
                frozen: row.entry.frozen.as_ref().map(|frozen| frozen.revision),
            })
            .collect())
    }

    fn checkpoint(&self, seq: i64) -> Result<StoredCheckpoint, Error> {
        let rows = self.rows.borrow();
        let row = rows.outbox.get(&seq);
        Ok(row.and_then(|row| row.checkpoint.clone()).unzip())
    }

    fn set_checkpoint(&self, seq: i64, checkpoint: Option<(i64, &[u8])>) -> Result<(), Error> {
        self.change(seq, |row| {
            row.checkpoint = checkpoint.map(|(version, bytes)| (version, bytes.into()));
        })
    }

    fn position(&self, stream: &str) -> Result<Option<i64>, Error> {
        Ok(self.rows.borrow().cursors.get(stream).copied())
    }

    fn set_position(&self, stream: &str, position: i64) -> Result<(), Error> {
        self.writing()?;
        if position < 0 {
            return Err(Error::Invalid("negative stream position"));
        }
        self.rows
            .borrow_mut()
            .cursors
            .insert(stream.into(), position);
        Ok(())
    }

    fn scheduled(&self) {
        self.scheduled.set(true);
    }
}
