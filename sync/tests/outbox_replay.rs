//! One mutable target, up to three edits (A, B, A), one delivery at a time.
//! Each branch starts from an independent SQLite file. The editor assigns
//! operation IDs even when the newest body equals an earlier body.
use std::cell::Cell;
use whit_sqlite::{Config, Database, Error, Result, Session};
use whit_sync::{Batch, Decision, Outbox, Prepare, Pull, Push, Revision, SCHEMA};

use Action::*;

type Request = (u8, String);
const NOTES: Outbox<i64, Request> = Outbox::new("notes");
const FEED: Pull = Pull::new("feed");
const DOC: &str = "CREATE TABLE doc(edit INTEGER, body TEXT, receipt INTEGER);
                   INSERT INTO doc VALUES(0, '', 0);";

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

impl Push<i64, Request> for Notes {
    type Error = Error;
    type Reply = Action;

    fn owner(&self) -> &str {
        "user"
    }

    fn prepare(&self, tx: &Session<'_>, _: &i64) -> Result<Prepare<Request>> {
        tx.one("SELECT edit, body FROM doc", [], |row| {
            Ok(Prepare::Ready((row.get(0)?, row.get(1)?)))
        })
    }

    fn apply(
        &self,
        tx: &Session<'_>,
        _: &i64,
        sent: &Request,
        reply: Self::Reply,
        revision: Revision,
    ) -> Result<Decision<Error>> {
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
        if revision == Revision::Current && reply != Reject {
            tx.execute("UPDATE doc SET body=?1", [&sent.1])?;
        }
        tx.execute("UPDATE doc SET receipt=?1", [sent.0])?;
        match reply {
            Ack => Ok(Decision::Done),
            Reject => Ok(Decision::Rejected),
            Rollback => Err(Error::Invalid("roll back receipt")),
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
    fn edit(&mut self, db: &Database) -> Result<()> {
        self.latest += 1;
        self.row_revision += 1;
        let (id, body) = request(self.latest);
        NOTES.schedule_with(db, "user", |tx| {
            tx.execute("UPDATE doc SET edit=?1, body=?2", (id, body))?;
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

fn replay(path: &[Action]) -> Result<State> {
    let dir = tempfile::tempdir().unwrap();
    let open = || {
        Database::open(
            dir.path().join("notes"),
            Config {
                readers: 1,
                ..Config::default()
            },
            &[SCHEMA, DOC],
        )
    };
    let mut db = open()?;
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
            db = open()?;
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
            assert!(matches!(result, Err(Error::Invalid("roll back receipt"))));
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

    let (edit, body, receipt): (u8, String, u8) = db.read(|tx| {
        tx.one("SELECT edit, body, receipt FROM doc", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
    })?;
    assert_eq!((edit, body), request(state.latest), "{path:?}");
    assert_eq!(receipt, state.settled, "{path:?}");
    assert_eq!(FEED.position(&db)?, 7, "{path:?}");
    let rows: Vec<(u8, Option<u8>, Option<String>)> = db.read(|tx| {
        tx.query(
            "SELECT revision, frozen, payload FROM sync_outbox",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
    })?;
    let expected = (state.latest != state.settled).then(|| {
        let frozen = state
            .frozen
            .map(|edit| state.row_revision - (state.latest - edit));
        let payload = state
            .frozen
            .map(|edit| serde_json::to_string(&request(edit)).unwrap());
        (state.row_revision, frozen, payload)
    });
    assert_eq!(rows, expected.into_iter().collect::<Vec<_>>(), "{path:?}");
    Ok(state)
}

#[test]
fn a_reply_only_settles_its_frozen_edit() {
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
                    let observed = replay(&next).unwrap_or_else(|e| panic!("{next:?}: {e}"));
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
#[test]
fn replay_after_reopen_and_a_rolled_back_receipt() {
    let state = replay(&[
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
    ])
    .unwrap();
    assert_eq!(state.settled, 2);
    assert!(state.frozen.is_none());
}
