//! Where the rows are kept. Whit Sync decides what to read and write; a
//! backend only stores it. Nothing here knows SQLite or IndexedDB.

/// A refusal decided by Whit Sync itself, such as a stale pull range or an
/// owner mismatch. A backend's own failures keep the backend's error type,
/// which must be able to carry this one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Invalid(&'static str),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for Error {}

/// The stored form of an outbox key: an integer or a string, so that every
/// backend can index it. A backend whose numbers cannot hold every `i64`,
/// such as IndexedDB, chooses its own lossless encoding.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Key {
    Integer(i64),
    Text(String),
}

/// A type an [`Outbox`](crate::Outbox) can use as its key. The conversion
/// must be stable and lossless: it names persisted rows.
pub trait OutboxKey: Sized {
    fn to_key(&self) -> Key;
    /// `None` for a stored key of another kind.
    fn from_key(key: Key) -> Option<Self>;
}

impl OutboxKey for i64 {
    fn to_key(&self) -> Key {
        Key::Integer(*self)
    }
    fn from_key(key: Key) -> Option<Self> {
        match key {
            Key::Integer(value) => Some(value),
            Key::Text(_) => None,
        }
    }
}

impl OutboxKey for String {
    fn to_key(&self) -> Key {
        Key::Text(self.clone())
    }
    fn from_key(key: Key) -> Option<Self> {
        match key {
            Key::Text(value) => Some(value),
            Key::Integer(_) => None,
        }
    }
}

impl OutboxKey for Key {
    fn to_key(&self) -> Key {
        self.clone()
    }
    fn from_key(key: Key) -> Option<Self> {
        Some(key)
    }
}

/// The request a row is committed to sending, exactly as it was encoded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frozen {
    /// The row's revision when the request was frozen, from 1 to the
    /// row's current revision.
    pub revision: i64,
    /// The queue's payload format. Zero if the stored value is unreadable.
    pub version: i64,
    pub payload: Vec<u8>,
}

/// One outbox row, without its checkpoint. A row is either waiting to be
/// prepared or frozen with its payload, never half of each.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Assigned by the backend, increasing, and never used again.
    pub seq: i64,
    pub owner: String,
    /// Starts at 1 and counts the edits scheduled for this row.
    pub revision: i64,
    /// A command captured by `enqueue`. It is frozen from the start.
    pub immutable: bool,
    pub frozen: Option<Frozen>,
}

/// A row's checkpoint as stored: its format and its bytes. Both are `None`
/// without a checkpoint.
pub type StoredCheckpoint = (Option<i64>, Option<Vec<u8>>);

/// What a scan reads of each row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Queued {
    pub seq: i64,
    pub target: Key,
    pub revision: i64,
    /// The frozen revision, if any.
    pub frozen: Option<i64>,
}

/// The rows and cursors of one transaction. Every method only reads or
/// stores what it is given: which rows change, and when, is decided by
/// Whit Sync. Writes become visible to later reads of the same
/// transaction, and a failed transaction keeps none of them.
pub trait SyncTx {
    type Error: From<Error>;

    /// The row of `target` in `queue`. At most one exists.
    fn find(&self, queue: &str, target: &Key) -> Result<Option<Entry>, Self::Error>;
    fn get(&self, seq: i64) -> Result<Option<Entry>, Self::Error>;
    /// Add a row at revision 1 with a new `seq`. With a `command`, a
    /// payload format and its bytes, the row is immutable and frozen at
    /// revision 1. The caller has checked that `target` has no row.
    fn insert(
        &self,
        queue: &str,
        target: &Key,
        owner: &str,
        command: Option<(i64, &[u8])>,
    ) -> Result<(), Self::Error>;
    fn set_revision(&self, seq: i64, revision: i64) -> Result<(), Self::Error>;
    /// Replace the frozen request of a row, or clear it with `None`.
    fn set_frozen(&self, seq: i64, frozen: Option<&Frozen>) -> Result<(), Self::Error>;
    fn remove(&self, seq: i64) -> Result<(), Self::Error>;
    /// Move a row, with its payload and checkpoint exactly as stored, out
    /// of the queue to where the application can recover it.
    fn quarantine(&self, seq: i64) -> Result<(), Self::Error>;
    /// The largest `seq` in `queue`, or 0 if it is empty.
    fn last(&self, queue: &str) -> Result<i64, Self::Error>;
    /// Up to `limit` rows of `queue` with `after < seq <= through`, in
    /// order of `seq`.
    fn page(
        &self,
        queue: &str,
        after: i64,
        through: i64,
        limit: usize,
    ) -> Result<Vec<Queued>, Self::Error>;

    /// A row's checkpoint, or none for a row that does not exist.
    fn checkpoint(&self, seq: i64) -> Result<StoredCheckpoint, Self::Error>;
    /// Replace a row's checkpoint, a format and its bytes, or clear it.
    fn set_checkpoint(&self, seq: i64, checkpoint: Option<(i64, &[u8])>)
    -> Result<(), Self::Error>;

    /// The committed position of `stream`, or `None` before its first commit.
    fn position(&self, stream: &str) -> Result<Option<i64>, Self::Error>;
    fn set_position(&self, stream: &str, position: i64) -> Result<(), Self::Error>;

    /// New work was registered. Once this transaction commits, the backend
    /// tells the host, which starts a push. A rollback tells nobody.
    fn scheduled(&self);
}

/// A kind of storage, named by its transaction type. [`Push`](crate::Push)
/// callbacks receive that type, so they read and write application data
/// with the backend's own API.
pub trait Backend {
    /// What the storage reports. It also carries Whit Sync's refusals.
    type Error: From<Error>;
    type Tx<'a>: SyncTx<Error = Self::Error>;
}

/// The host provides the same transaction boundary used by its ordinary
/// commands. A failed closure must leave no write behind.
pub trait Store {
    type Backend: Backend;
    type Error: From<<Self::Backend as Backend>::Error>;
    fn read<T>(
        &self,
        f: impl FnOnce(&Tx<'_, Self>) -> Result<T, <Self::Backend as Backend>::Error>,
    ) -> Result<T, Self::Error>;
    fn write<T>(
        &self,
        f: impl FnOnce(&Tx<'_, Self>) -> Result<T, Self::Error>,
    ) -> Result<T, Self::Error>;
}

/// The transaction type of a [`Store`].
pub type Tx<'a, S> = <<S as Store>::Backend as Backend>::Tx<'a>;

/// One read of Whit Sync's rows that a transaction is going to make. A
/// store whose reads are awaited loads these before the callback runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Read {
    /// The row of a key in a queue, present or not. `schedule`, `enqueue`
    /// and `cancel_pending` read it, and a row found this way can be read
    /// and changed by its `seq` in the same transaction.
    Target { queue: String, target: Key },
    /// A row by its `seq`, with its checkpoint.
    Row(i64),
    /// The largest `seq` of a queue.
    Last { queue: String },
    /// One page of a scan.
    Page {
        queue: String,
        after: i64,
        through: i64,
        limit: usize,
    },
    /// The position of a stream.
    Position { stream: String },
}

/// Everything a callback reads, said before its transaction opens: rows
/// of Whit Sync, and application data in the store's own terms.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Declared<N> {
    pub rows: Vec<Read>,
    pub app: N,
}

impl<N> Declared<N> {
    /// Application data alone.
    pub fn app(app: N) -> Self {
        Self {
            rows: Vec::new(),
            app,
        }
    }

    /// Also a row of Whit Sync, for example the key that the callback
    /// schedules in another queue.
    pub fn and(mut self, read: Read) -> Self {
        self.rows.push(read);
        self
    }
}

/// A store that commits later, such as IndexedDB. No transaction can stay
/// open across an unrelated wait there, so the callback stays synchronous
/// and the store loads what it reads first.
///
/// A callback that reads anything else gets an error, and the whole
/// transaction is undone even if the callback goes on.
pub trait AsyncStore {
    type Backend: Backend;
    type Error: From<<Self::Backend as Backend>::Error>;
    /// The application data a callback reads, in this store's terms.
    type Needs;

    fn read<T>(
        &self,
        rows: Vec<Read>,
        f: impl FnOnce(&AsyncTx<'_, Self>) -> Result<T, <Self::Backend as Backend>::Error>,
    ) -> impl Future<Output = Result<T, Self::Error>>;

    /// Resolves once the write is durable, or with the reason it is not.
    fn write<T>(
        &self,
        needs: Declared<Self::Needs>,
        f: impl FnOnce(&AsyncTx<'_, Self>) -> Result<T, Self::Error>,
    ) -> impl Future<Output = Result<T, Self::Error>>;
}

/// The transaction type of an [`AsyncStore`].
pub type AsyncTx<'a, S> = <<S as AsyncStore>::Backend as Backend>::Tx<'a>;

/// What the callbacks of a [`Push`](crate::Push) read, for a store that
/// must know before they run. Whit Sync adds the row being delivered.
pub trait Declare<K, R, Reply> {
    type Needs;
    /// For `prepare`, and for `quarantined` if the stored request turns
    /// out to be unreadable.
    fn prepare_needs(&self, key: &K) -> Declared<Self::Needs>;
    /// For `apply`. The reply is known by now, so what it names can be
    /// declared: a row that a successful create has to look up, for example.
    fn apply_needs(&self, key: &K, request: &R, reply: &Reply) -> Declared<Self::Needs>;
}

/// A refusal of Whit Sync in the error type of a host on backend `B`.
pub(crate) fn invalid<B: Backend, E: From<B::Error>>(message: &'static str) -> E {
    B::Error::from(Error::Invalid(message)).into()
}
