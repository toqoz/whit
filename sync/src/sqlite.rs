//! The rows in SQLite, through a Whit SQLite [`Session`].
use crate::{Backend, Entry, Error, Frozen, Key, Queued, Store, StoredCheckpoint, SyncTx};
use whit_sqlite::{
    Database, Result, Session,
    rusqlite::{
        self, Row, params,
        types::{FromSql, FromSqlError, FromSqlResult, ToSql, ToSqlOutput, ValueRef},
    },
};

/// Install once as an application migration, before the first sync.
pub const SCHEMA: &str = include_str!("../schema.sql");

/// Signalled by every successful [`Outbox::schedule`](crate::Outbox::schedule)
/// and [`Outbox::enqueue`](crate::Outbox::enqueue), including calls from
/// `Push::apply`. Preparing, checkpointing and settling deliveries do not
/// signal. Register a handler with
/// [`Database::on_signal`](whit_sqlite::Database::on_signal) to start a push
/// after the write commits.
pub struct OutboxScheduled;

/// Rows in a Whit SQLite database. `Push` callbacks receive a [`Session`].
pub struct Sqlite;

impl Backend for Sqlite {
    type Error = whit_sqlite::Error;
    type Tx<'a> = Session<'a>;
}

impl From<Error> for whit_sqlite::Error {
    fn from(error: Error) -> Self {
        match error {
            Error::Invalid(message) => Self::Invalid(message),
        }
    }
}

impl Store for Database {
    type Backend = Sqlite;
    type Error = whit_sqlite::Error;
    fn read<T>(&self, f: impl FnOnce(&Session<'_>) -> Result<T>) -> Result<T> {
        self.read(f)
    }
    fn write<T>(&self, f: impl FnOnce(&Session<'_>) -> Result<T>) -> Result<T> {
        self.write(|tx| f(tx))
    }
}

impl ToSql for Key {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        match self {
            Key::Integer(value) => value.to_sql(),
            Key::Text(value) => value.to_sql(),
        }
    }
}

impl FromSql for Key {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        match value {
            ValueRef::Integer(value) => Ok(Key::Integer(value)),
            ValueRef::Text(_) => value.as_str().map(|text| Key::Text(text.into())),
            _ => Err(FromSqlError::InvalidType),
        }
    }
}

/// An unreadable format number becomes 0, which no decoder accepts, so the
/// row goes to quarantine instead of failing every scan.
macro_rules! select_entry {
    ($filter:literal) => {
        concat!(
            "SELECT seq, owner, revision, immutable, frozen, CAST(payload AS BLOB),
            CASE WHEN typeof(payload_version)='integer' THEN payload_version ELSE 0 END
            FROM sync_outbox WHERE ",
            $filter
        )
    };
}

fn entry(row: &Row<'_>) -> rusqlite::Result<Entry> {
    let frozen = match (
        row.get::<_, Option<i64>>(4)?,
        row.get::<_, Option<Vec<u8>>>(5)?,
    ) {
        (Some(revision), Some(payload)) => Some(Frozen {
            revision,
            version: row.get(6)?,
            payload,
        }),
        _ => None,
    };
    Ok(Entry {
        seq: row.get(0)?,
        owner: row.get(1)?,
        revision: row.get(2)?,
        immutable: row.get(3)?,
        frozen,
    })
}

impl SyncTx for Session<'_> {
    type Error = whit_sqlite::Error;

    fn find(&self, queue: &str, target: &Key) -> Result<Option<Entry>> {
        self.optional(
            select_entry!("queue=?1 AND target=?2"),
            params![queue, target],
            entry,
        )
    }

    fn get(&self, seq: i64) -> Result<Option<Entry>> {
        self.optional(select_entry!("seq=?1"), [seq], entry)
    }

    fn insert(
        &self,
        queue: &str,
        target: &Key,
        owner: &str,
        command: Option<(i64, &[u8])>,
    ) -> Result<()> {
        match command {
            None => self.execute(
                "INSERT INTO sync_outbox(queue,target,owner) VALUES(?1,?2,?3)",
                params![queue, target, owner],
            )?,
            Some((version, payload)) => self.execute(
                "INSERT INTO sync_outbox(queue,target,owner,frozen,payload,immutable,payload_version)
                VALUES(?1,?2,?3,1,?4,1,?5)",
                params![queue, target, owner, text(payload), version],
            )?,
        };
        Ok(())
    }

    fn set_revision(&self, seq: i64, revision: i64) -> Result<()> {
        self.execute(
            "UPDATE sync_outbox SET revision=?2 WHERE seq=?1",
            params![seq, revision],
        )?;
        Ok(())
    }

    fn set_frozen(&self, seq: i64, frozen: Option<&Frozen>) -> Result<()> {
        match frozen {
            Some(frozen) => self.execute(
                "UPDATE sync_outbox SET frozen=?2, payload=?3, payload_version=?4 WHERE seq=?1",
                params![seq, frozen.revision, text(&frozen.payload), frozen.version],
            )?,
            // The format column is never null. The next freeze replaces it.
            None => self.execute(
                "UPDATE sync_outbox SET frozen=NULL, payload=NULL WHERE seq=?1",
                [seq],
            )?,
        };
        Ok(())
    }

    fn remove(&self, seq: i64) -> Result<()> {
        self.execute("DELETE FROM sync_outbox WHERE seq=?1", [seq])?;
        Ok(())
    }

    fn quarantine(&self, seq: i64) -> Result<()> {
        self.execute(
            "INSERT INTO sync_quarantine
            (seq,queue,target,owner,revision,frozen,payload,immutable,payload_version,checkpoint,checkpoint_version)
            SELECT seq,queue,target,owner,revision,frozen,CAST(payload AS BLOB),immutable,payload_version,checkpoint,checkpoint_version
            FROM sync_outbox WHERE seq=?1",
            [seq],
        )?;
        self.remove(seq)
    }

    fn last(&self, queue: &str) -> Result<i64> {
        self.one(
            "SELECT coalesce(max(seq),0) FROM sync_outbox WHERE queue=?1",
            [queue],
            |r| r.get(0),
        )
    }

    fn page(&self, queue: &str, after: i64, through: i64, limit: usize) -> Result<Vec<Queued>> {
        self.query(
            "SELECT seq,target,revision,frozen FROM sync_outbox
             WHERE queue=?1 AND seq>?2 AND seq<=?3 ORDER BY seq LIMIT ?4",
            params![
                queue,
                after,
                through,
                i64::try_from(limit).unwrap_or(i64::MAX)
            ],
            |r| {
                Ok(Queued {
                    seq: r.get(0)?,
                    target: r.get(1)?,
                    revision: r.get(2)?,
                    frozen: r.get(3)?,
                })
            },
        )
    }

    fn checkpoint(&self, seq: i64) -> Result<StoredCheckpoint> {
        Ok(self
            .optional(
                "SELECT checkpoint_version, CAST(checkpoint AS BLOB) FROM sync_outbox WHERE seq=?1",
                [seq],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?
            .unwrap_or_default())
    }

    fn set_checkpoint(&self, seq: i64, checkpoint: Option<(i64, &[u8])>) -> Result<()> {
        let (version, bytes) = checkpoint.unzip();
        self.execute(
            "UPDATE sync_outbox SET checkpoint=?2, checkpoint_version=?3 WHERE seq=?1",
            params![seq, bytes, version],
        )?;
        Ok(())
    }

    fn position(&self, stream: &str) -> Result<Option<i64>> {
        self.optional(
            "SELECT position FROM sync_cursor WHERE stream=?1",
            [stream],
            |r| r.get(0),
        )
    }

    fn set_position(&self, stream: &str, position: i64) -> Result<()> {
        self.execute(
            "INSERT INTO sync_cursor(stream,position) VALUES(?1,?2)
            ON CONFLICT(stream) DO UPDATE SET position=excluded.position",
            params![stream, position],
        )?;
        Ok(())
    }

    fn scheduled(&self) {
        self.signal::<OutboxScheduled>();
    }
}

/// Requests are JSON, and `sync_outbox.payload` has always held them as
/// text. Anything else is stored as the bytes it is.
fn text(payload: &[u8]) -> ToSqlOutput<'_> {
    match std::str::from_utf8(payload) {
        Ok(text) => ToSqlOutput::Borrowed(ValueRef::Text(text.as_bytes())),
        Err(_) => ToSqlOutput::Borrowed(ValueRef::Blob(payload)),
    }
}
