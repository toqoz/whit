//! One mutable target, up to three edits (A, B, A), one delivery at a time.
//! Each branch starts from an independent store. The editor assigns
//! operation IDs even when the newest body equals an earlier body.
//!
//! The scenario knows no storage. It runs on every [`Fixture`]: a SQLite
//! file and rows in memory.
use std::cell::Cell;
use std::sync::Arc;
use whit_sync::memory::{Memory, MemoryTx};
use whit_sync::{
    Backend, Batch, Decision, Error, Key, Outbox, Prepare, Pull, Push, Revision, Store, SyncTx, Tx,
};

use Action::*;

type Request = (u8, String);
const NOTES: Outbox<i64, Request> = Outbox::new("notes");
const FEED: Pull = Pull::new("feed");

/// The application's single row next to the outbox.
#[derive(Clone, Debug, Default, PartialEq)]
struct Doc {
    edit: u8,
    body: String,
    receipt: u8,
}

/// The application data of the scenario in one kind of storage.
trait DocBackend: Backend<Error: std::fmt::Display> {
    fn doc(tx: &Self::Tx<'_>) -> Result<Doc, Self::Error>;
    fn put(tx: &Self::Tx<'_>, doc: &Doc) -> Result<(), Self::Error>;
}

/// A store that can be closed and opened again over the same data.
trait Fixture: Store<Backend: DocBackend, Error = Fault<Self>> + Sized {
    type Home;
    fn home() -> Self::Home;
    fn open(home: &Self::Home) -> Self;
}

type Fault<S> = <<S as Store>::Backend as Backend>::Error;

impl DocBackend for Memory<Doc> {
    fn doc(tx: &MemoryTx<Doc>) -> Result<Doc, Error> {
        Ok(tx.app().clone())
    }
    fn put(tx: &MemoryTx<Doc>, doc: &Doc) -> Result<(), Error> {
        *tx.app_mut()? = doc.clone();
        Ok(())
    }
}

/// Memory does not outlive its owner, so a reopened store shares it.
struct Shared(Arc<Memory<Doc>>);

impl Store for Shared {
    type Backend = Memory<Doc>;
    type Error = Error;
    fn read<T>(&self, f: impl FnOnce(&MemoryTx<Doc>) -> Result<T, Error>) -> Result<T, Error> {
        self.0.read(f)
    }
    fn write<T>(&self, f: impl FnOnce(&MemoryTx<Doc>) -> Result<T, Error>) -> Result<T, Error> {
        self.0.write(f)
    }
}

impl Fixture for Shared {
    type Home = Arc<Memory<Doc>>;
    fn home() -> Self::Home {
        Arc::default()
    }
    fn open(home: &Self::Home) -> Self {
        Self(home.clone())
    }
}

#[cfg(feature = "sqlite")]
mod sqlite {
    use super::{Doc, DocBackend, Fixture};
    use whit_sqlite::{Config, Database, Result, Session};
    use whit_sync::{SCHEMA, Sqlite};

    const DOC: &str = "CREATE TABLE doc(edit INTEGER, body TEXT, receipt INTEGER);
                       INSERT INTO doc VALUES(0, '', 0);";

    impl DocBackend for Sqlite {
        fn doc(tx: &Session<'_>) -> Result<Doc> {
            tx.one("SELECT edit, body, receipt FROM doc", [], |r| {
                Ok(Doc {
                    edit: r.get(0)?,
                    body: r.get(1)?,
                    receipt: r.get(2)?,
                })
            })
        }
        fn put(tx: &Session<'_>, doc: &Doc) -> Result<()> {
            tx.execute(
                "UPDATE doc SET edit=?1, body=?2, receipt=?3",
                (doc.edit, &doc.body, doc.receipt),
            )?;
            Ok(())
        }
    }

    impl Fixture for Database {
        type Home = tempfile::TempDir;
        fn home() -> Self::Home {
            tempfile::tempdir().unwrap()
        }
        fn open(home: &Self::Home) -> Self {
            let config = Config {
                readers: 1,
                ..Config::default()
            };
            Database::open(home.path().join("notes"), config, &[SCHEMA, DOC]).unwrap()
        }
    }
}

fn request(edit: u8) -> Request {
    (edit, ["", "A", "B", "A"][edit as usize].into())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Edit,
    Send,
    Ack,
    Reject,
    Retry,
    Rollback,
    LoseReplyAndReopen,
}

#[derive(Default)]
struct Notes {
    applied: Cell<Option<(Request, Revision)>>,
}

impl<B: DocBackend> Push<B, i64, Request> for Notes {
    type Error = B::Error;
    type Reply = Action;

    fn owner(&self) -> &str {
        "user"
    }

    fn prepare(&self, tx: &B::Tx<'_>, _: &i64) -> Result<Prepare<Request>, B::Error> {
        let doc = B::doc(tx)?;
        Ok(Prepare::Ready((doc.edit, doc.body)))
    }

    fn apply(
        &self,
        tx: &B::Tx<'_>,
        _: &i64,
        sent: &Request,
        reply: Self::Reply,
        revision: Revision,
    ) -> Result<Decision<B::Error>, B::Error> {
        assert!(
            self.applied
                .replace(Some((sent.clone(), revision)))
                .is_none()
        );
        if reply == Retry {
            return Ok(Decision::Retry);
        }
        // Apply a server echo only to a still-current edit. The receipt
        // and the queue change must both roll back if local storage fails.
        let mut doc = B::doc(tx)?;
        if revision == Revision::Current && reply != Reject {
            doc.body.clone_from(&sent.1);
        }
        doc.receipt = sent.0;
        B::put(tx, &doc)?;
        match reply {
            Ack => Ok(Decision::Done),
            Reject => Ok(Decision::Rejected),
            Rollback => Err(Error::Invalid("roll back receipt").into()),
            _ => unreachable!(),
        }
    }
}

// Obligations from inputs alone. A terminal result consumes the attempted
// edit, which need not be the latest edit. Retries do not change its ID.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct State {
    latest: u8,
    settled: u8,
    // A new row starts at revision one even when its key was used before.
    row_revision: u8,
    frozen: Option<u8>,
    sending: bool,
}

impl State {
    fn edit<S: Fixture>(&mut self, db: &S) -> Result<(), S::Error> {
        self.latest += 1;
        self.row_revision += 1;
        let (edit, body) = request(self.latest);
        NOTES.schedule_with(db, "user", |tx| {
            let mut doc = S::Backend::doc(tx)?;
            (doc.edit, doc.body) = (edit, body);
            S::Backend::put(tx, &doc)?;
            Ok(((), 1))
        })
    }

    fn actions(self) -> Vec<Action> {
        let mut actions = Vec::new();
        if self.latest < 3 {
            actions.push(Edit);
        }
        if self.sending {
            actions.extend([Ack, Reject, Retry, Rollback, LoseReplyAndReopen]);
        } else if self.latest != self.settled {
            actions.push(Send);
        }
        actions
    }
}

fn replay<S: Fixture>(path: &[Action]) -> Result<State, S::Error> {
    let home = S::home();
    let mut db = S::open(&home);
    FEED.commit(&db, 0, 7, |_| Ok(()))?;
    let mut state = State::default();
    let mut actions = path.iter().copied().peekable();
    while let Some(action) = actions.next() {
        if action == Edit {
            state.edit(&db)?;
            continue;
        }
        assert_eq!(action, Send);
        let mut batch = Batch::default();
        let notes = Notes::default();
        let mut scan = NOTES.deliveries(&db, &notes, &mut batch);
        let delivery = scan.next()?.expect("missing queued edit");
        let sent = *state.frozen.get_or_insert(state.latest);
        assert_eq!(delivery.request(), (&1, &request(sent)), "{path:?}");

        // Keep the actual borrowed delivery alive across edits during I/O.
        while actions.next_if_eq(&Edit).is_some() {
            state.edit(&db)?;
        }
        let Some(reply) = actions.next() else {
            state.sending = true;
            break;
        };
        if reply == LoseReplyAndReopen {
            drop(delivery);
            drop(scan);
            drop(db);
            db = S::open(&home);
            continue;
        }
        let expected = if sent == state.latest {
            Revision::Current
        } else {
            Revision::Superseded
        };
        let result = delivery.settle(reply);
        assert_eq!(
            notes.applied.take(),
            Some((request(sent), expected)),
            "{path:?}"
        );
        if reply == Rollback {
            assert_eq!(result.unwrap_err().to_string(), "roll back receipt");
        } else {
            result?;
            if reply != Retry {
                state.settled = sent;
                if sent == state.latest {
                    state.row_revision = 0;
                }
                state.frozen = None;
            }
        }
    }

    let doc = db.read(|tx| S::Backend::doc(tx))?;
    assert_eq!((doc.edit, doc.body), request(state.latest), "{path:?}");
    assert_eq!(doc.receipt, state.settled, "{path:?}");
    assert_eq!(FEED.position(&db)?, 7, "{path:?}");
    // The only row there can be, as (revision, frozen revision, payload).
    let rows = db.read(|tx: &Tx<'_, S>| {
        let queued = tx.page("notes", 0, i64::MAX, usize::MAX)?;
        let row = tx.find("notes", &Key::Integer(1))?;
        assert_eq!(queued.len(), usize::from(row.is_some()), "{path:?}");
        Ok(row.map(|row| {
            let (frozen, payload) = row
                .frozen
                .map(|frozen| (frozen.revision, String::from_utf8(frozen.payload).unwrap()))
                .unzip();
            (row.revision, frozen, payload)
        }))
    })?;
    let expected = (state.latest != state.settled).then(|| {
        let frozen = state
            .frozen
            .map(|edit| i64::from(state.row_revision - (state.latest - edit)));
        let payload = state
            .frozen
            .map(|edit| serde_json::to_string(&request(edit)).unwrap());
        (i64::from(state.row_revision), frozen, payload)
    });
    assert_eq!(rows, expected, "{path:?}");
    Ok(state)
}

fn a_reply_only_settles_its_frozen_edit<S: Fixture>() {
    let graph = whit_machine::explore(
        (Vec::new(), State::default()),
        64,
        |(_, state)| *state,
        |(path, state)| {
            state
                .actions()
                .into_iter()
                .map(|a| {
                    let mut next = path.clone();
                    next.push(a);
                    let observed = replay::<S>(&next).unwrap_or_else(|e| panic!("{next:?}: {e}"));
                    (a, (next, observed))
                })
                .collect()
        },
    );
    assert!(
        graph
            .edges()
            .any(|(s, a, _)| a == Ack && s.latest == 3 && s.frozen == Some(1))
    );
    assert!(
        graph
            .edges()
            .any(|(s, a, _)| a == LoseReplyAndReopen && s.latest == 2 && s.frozen == Some(1))
    );
    // A reply after removing and then reinserting this key.
    assert!(
        graph
            .edges()
            .any(|(s, a, _)| a == Ack && s.latest == 2 && s.row_revision == 1)
    );
    println!(
        "{} states, {} transitions",
        graph.len(),
        graph.edges().count()
    );
}

// Reopen, retry and a failed transaction lead to the same abstract state.
// Also exercise a full recovery without merging those histories.
fn replay_after_reopen_and_a_rolled_back_receipt<S: Fixture>() {
    let Ok(state) = replay::<S>(&[
        Edit,
        Send,
        Edit,
        LoseReplyAndReopen,
        Send,
        Rollback,
        Send,
        Ack,
        Send,
        Ack,
    ]) else {
        panic!("the recovery failed");
    };
    assert_eq!(state.settled, 2);
    assert!(state.frozen.is_none());
}

/// The same scenarios on one kind of storage.
macro_rules! on {
    ($backend:ident, $store:ty) => {
        mod $backend {
            #[test]
            fn a_reply_only_settles_its_frozen_edit() {
                super::a_reply_only_settles_its_frozen_edit::<$store>();
            }

            #[test]
            fn replay_after_reopen_and_a_rolled_back_receipt() {
                super::replay_after_reopen_and_a_rolled_back_receipt::<$store>();
            }
        }
    };
}

on!(in_memory, super::Shared);
#[cfg(feature = "sqlite")]
on!(in_sqlite, whit_sqlite::Database);
