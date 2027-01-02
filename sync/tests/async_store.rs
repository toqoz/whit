//! A store whose transactions are awaited: callbacks stay synchronous and
//! say what they read before their transaction opens.
use std::cell::Cell;
use whit_sync::memory::{AsyncMemory, DeclaredTx};
use whit_sync::{
    AsyncStore, Batch, Decision, Declare, Declared, Error, Key, Outbox, Prepare, Pull, Push,
    Revision, Store, SyncTx,
};

const NOTES: Outbox<i64, String> = Outbox::new("notes");
const FEED: Pull = Pull::new("feed");
const UNDECLARED: Error = Error::Invalid("undeclared read");

type Db = AsyncMemory<String>;
type Tx<'a> = DeclaredTx<'a, String>;

fn block_on<T>(future: impl Future<Output = T>) -> T {
    let mut future = std::pin::pin!(future);
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    loop {
        if let std::task::Poll::Ready(value) = future.as_mut().poll(&mut context) {
            return value;
        }
    }
}

fn note(id: i64) -> String {
    format!("note/{id}")
}

fn remote(key: &str) -> String {
    format!("remote/{key}")
}

#[derive(Clone, Debug, PartialEq)]
enum Reply {
    /// The server created the note under this key.
    Created(String),
    Refused,
}

/// A note is the value "note/<id>". "remote/<key>" names the note that
/// owns a server key. A create must not take a key another note owns,
/// and which key that is, only the reply says.
struct Notes {
    /// Leave the key's owner out of what `apply` declares.
    forget_owner: Cell<bool>,
}

impl Push<Db, i64, String> for Notes {
    type Error = Error;
    type Reply = Reply;

    fn owner(&self) -> &str {
        "user"
    }

    fn prepare(&self, tx: &Tx<'_>, id: &i64) -> Result<Prepare<String>, Error> {
        Ok(match tx.value(&note(*id))? {
            Some(body) => Prepare::Ready(body),
            None => Prepare::Skip,
        })
    }

    fn apply(
        &self,
        tx: &Tx<'_>,
        id: &i64,
        _: &String,
        reply: Reply,
        _: Revision,
    ) -> Result<Decision<Error>, Error> {
        let Reply::Created(key) = reply else {
            tx.set_value(&note(*id), Some("refused".into()))?;
            return Ok(Decision::Rejected);
        };
        if tx.value(&remote(&key))?.is_some() {
            tx.set_value(&note(*id), Some("conflict".into()))?;
            return Ok(Decision::Park);
        }
        tx.set_value(&remote(&key), Some(id.to_string()))?;
        tx.set_value(&note(*id), Some(format!("synced as {key}")))?;
        Ok(Decision::Done)
    }
}

impl Declare<i64, String, Reply> for Notes {
    type Needs = Vec<String>;

    fn prepare_needs(&self, id: &i64) -> Declared<Vec<String>> {
        Declared::app(vec![note(*id)])
    }

    fn apply_needs(&self, id: &i64, _: &String, reply: &Reply) -> Declared<Vec<String>> {
        match reply {
            Reply::Created(key) if !self.forget_owner.get() => {
                Declared::app(vec![note(*id), remote(key)])
            }
            _ => Declared::app(vec![note(*id)]),
        }
    }
}

fn write_note(db: &Db, id: i64, body: &str) -> Result<(), Error> {
    let needs = Declared::app(vec![note(id)]).and(NOTES.row(&id));
    block_on(db.write(needs, |tx| {
        tx.set_value(&note(id), Some(body.into()))?;
        NOTES.schedule(tx, id, "user")
    }))
}

fn value(db: &Db, name: &str) -> Option<String> {
    db.memory()
        .read(|tx| Ok(tx.app().get(name).cloned()))
        .unwrap()
}

/// The row of a note as (revision, frozen revision).
fn row(db: &Db, id: i64) -> Option<(i64, Option<i64>)> {
    let read = db.memory().read(|tx| tx.find("notes", &Key::Integer(id)));
    read.unwrap()
        .map(|row| (row.revision, row.frozen.map(|frozen| frozen.revision)))
}

#[test]
fn apply_declares_the_row_that_its_reply_names() {
    let db = Db::default();
    write_note(&db, 1, "first").unwrap();
    write_note(&db, 2, "second").unwrap();
    let notes = Notes {
        forget_owner: Cell::new(false),
    };
    let mut batch = Batch::default();
    let sent = block_on(async {
        let mut sent = Vec::new();
        let mut pending = NOTES.deliveries_async(&db, &notes, &mut batch);
        while let Some(delivery) = pending.next().await? {
            sent.push(delivery.request().1.clone());
            // Both creates come back with the same key.
            delivery.settle(Reply::Created("K7".into())).await?;
        }
        Ok::<_, Error>(sent)
    })
    .unwrap();
    assert_eq!(sent, ["first", "second"]);
    assert_eq!((batch.sent, batch.parked), (1, 1));
    assert_eq!(value(&db, "remote/K7").as_deref(), Some("1"));
    assert_eq!(value(&db, "note/1").as_deref(), Some("synced as K7"));
    assert_eq!(value(&db, "note/2").as_deref(), Some("conflict"));
    assert_eq!((row(&db, 1), row(&db, 2)), (None, None));
}

#[test]
fn an_undeclared_read_fails_the_reply_and_keeps_the_request() {
    let db = Db::default();
    write_note(&db, 1, "first").unwrap();
    let notes = Notes {
        forget_owner: Cell::new(true),
    };
    let mut batch = Batch::default();
    let settled = block_on(async {
        let mut pending = NOTES.deliveries_async(&db, &notes, &mut batch);
        let delivery = pending.next().await?.expect("the note is queued");
        delivery.settle(Reply::Created("K7".into())).await
    });
    assert_eq!(settled, Err(UNDECLARED));
    // Nothing of the reply was kept, and the request is still frozen.
    assert_eq!(value(&db, "note/1").as_deref(), Some("first"));
    assert_eq!(value(&db, "remote/K7"), None);
    assert_eq!(row(&db, 1), Some((1, Some(1))));
    assert_eq!((batch.sent, batch.retried), (0, 0));

    // With the declaration, a later run sends the same request again.
    notes.forget_owner.set(false);
    let mut batch = Batch::default();
    let sent = block_on(async {
        let mut pending = NOTES.deliveries_async(&db, &notes, &mut batch);
        let delivery = pending.next().await?.expect("the request is replayed");
        let sent = delivery.request().1.clone();
        delivery.settle(Reply::Created("K7".into())).await?;
        assert!(pending.next().await?.is_none());
        Ok::<_, Error>(sent)
    });
    assert_eq!(sent.as_deref(), Ok("first"));
    assert_eq!(value(&db, "note/1").as_deref(), Some("synced as K7"));
    assert_eq!(row(&db, 1), None);
}

#[test]
fn a_callback_cannot_go_on_after_an_undeclared_read() {
    let db = Db::default();
    write_note(&db, 1, "first").unwrap();

    // The callback ignores the refusal and returns a success.
    let needs = Declared::app(vec![note(1)]);
    let ignored = block_on(db.write(needs, |tx| {
        tx.set_value(&note(1), Some("changed".into()))?;
        assert_eq!(tx.value("note/2"), Err(UNDECLARED));
        Ok(())
    }));
    assert_eq!(ignored, Err(UNDECLARED));
    assert_eq!(value(&db, "note/1").as_deref(), Some("first"));

    // A row of Whit Sync is declared like any other read.
    let needs = Declared::app(vec![note(2)]);
    let scheduled = block_on(db.write(needs, |tx| {
        tx.set_value(&note(2), Some("second".into()))?;
        NOTES.schedule(tx, 2, "user")
    }));
    assert_eq!(scheduled, Err(UNDECLARED));
    assert_eq!((value(&db, "note/2"), row(&db, 2)), (None, None));
    assert_eq!(write_note(&db, 2, "second"), Ok(()));
    assert_eq!(row(&db, 2), Some((1, None)));

    // A read transaction shows only the rows it named.
    let other = block_on(db.read(vec![NOTES.row(&1)], |tx| tx.find("notes", &Key::Integer(2))));
    assert_eq!(other, Err(UNDECLARED));
    let found = block_on(db.read(vec![NOTES.row(&1)], |tx| {
        let row = tx.find("notes", &Key::Integer(1))?.expect("the first note");
        // A row that a declared read found can be read by its number.
        tx.get(row.seq)
    }));
    assert!(matches!(found, Ok(Some(_))));
}

#[test]
fn a_checkpoint_and_a_pull_declare_what_they_apply() {
    let db = Db::default();
    write_note(&db, 1, "first").unwrap();
    let notes = Notes {
        forget_owner: Cell::new(false),
    };
    let mut batch = Batch::default();
    block_on(async {
        let mut pending = NOTES.deliveries_async(&db, &notes, &mut batch);
        let delivery = pending.next().await?.expect("the note is queued");
        assert_eq!(delivery.load_checkpoint::<String>(1).await?, None);

        let undeclared = delivery.checkpoint(1, &"half", Declared::default(), |tx| {
            tx.set_value("progress", Some("half".into()))
        });
        assert_eq!(undeclared.await, Err(UNDECLARED));
        assert_eq!(delivery.load_checkpoint::<String>(1).await?, None);

        let needs = Declared::app(vec!["progress".to_string()]);
        let saved = delivery.checkpoint(1, &"half", needs, |tx| {
            tx.set_value("progress", Some("half".into()))
        });
        saved.await?;
        let loaded = delivery.load_checkpoint::<String>(1).await?;
        assert_eq!(loaded.as_deref(), Some("half"));
        assert!(delivery.load_checkpoint::<String>(2).await.is_err());
        delivery.settle(Reply::Refused).await
    })
    .unwrap();
    assert_eq!(value(&db, "progress").as_deref(), Some("half"));
    assert_eq!(value(&db, "note/1").as_deref(), Some("refused"));
    assert_eq!(batch.rejected, 1);

    block_on(async {
        assert!(!FEED.completed_async(&db).await?);
        let needs = Declared::app(vec![note(9)]);
        let imported = FEED.commit_async(&db, 0, 4, needs.clone(), |tx| {
            tx.set_value(&note(9), Some("pulled".into()))
        });
        imported.await?;
        assert_eq!(FEED.position_async(&db).await?, 4);
        assert!(FEED.completed_async(&db).await?);
        let late = FEED.commit_async(&db, 0, 6, needs, |_| -> Result<(), Error> {
            panic!("a late page was applied")
        });
        assert_eq!(late.await, Err(Error::Invalid("stale pull range")));
        assert_eq!(FEED.position_async(&db).await, Ok(4));
        Ok::<_, Error>(())
    })
    .unwrap();
    assert_eq!(value(&db, "note/9").as_deref(), Some("pulled"));
}
