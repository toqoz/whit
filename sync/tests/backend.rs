//! What Whit Sync asks of any store, one operation at a time. Every
//! backend must pass the same checks, so the decisions built on top of
//! them stay the same.
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use whit_sync::memory::Memory;
use whit_sync::{Backend, Entry, Error, Frozen, Key, Queued, Store, SyncTx, Tx};

type Fault<S> = <<S as Store>::Backend as Backend>::Error;

trait Fixture: Store<Error = Fault<Self>> + Sized {
    /// An empty store that counts its notifications of new work.
    fn open(dir: &tempfile::TempDir, scheduled: Arc<AtomicUsize>) -> Self;
}

impl Fixture for Memory {
    fn open(_: &tempfile::TempDir, scheduled: Arc<AtomicUsize>) -> Self {
        Memory::default().on_scheduled(move || {
            scheduled.fetch_add(1, Ordering::SeqCst);
        })
    }
}

#[cfg(feature = "sqlite")]
impl Fixture for whit_sqlite::Database {
    fn open(dir: &tempfile::TempDir, scheduled: Arc<AtomicUsize>) -> Self {
        let path = dir.path().join("test.db");
        whit_sqlite::Database::open(path, whit_sqlite::Config::default(), &[whit_sync::SCHEMA])
            .unwrap()
            .on_signal::<whit_sync::OutboxScheduled>(move || {
                scheduled.fetch_add(1, Ordering::SeqCst);
            })
    }
}

struct Opened<S> {
    store: S,
    scheduled: Arc<AtomicUsize>,
    _dir: tempfile::TempDir,
}

impl<S: Fixture> Opened<S> {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let scheduled = Arc::new(AtomicUsize::new(0));
        Self {
            store: S::open(&dir, scheduled.clone()),
            scheduled,
            _dir: dir,
        }
    }

    fn write<T>(&self, f: impl FnOnce(&Tx<'_, S>) -> Result<T, Fault<S>>) -> T {
        self.store
            .write(f)
            .unwrap_or_else(|_| panic!("the write failed"))
    }

    fn read<T>(&self, f: impl FnOnce(&Tx<'_, S>) -> Result<T, Fault<S>>) -> T {
        self.store
            .read(f)
            .unwrap_or_else(|_| panic!("the read failed"))
    }

    fn scheduled(&self) -> usize {
        self.scheduled.swap(0, Ordering::SeqCst)
    }
}

fn text(key: &str) -> Key {
    Key::Text(key.into())
}

fn rows_keep_what_they_are_given<S: Fixture>() {
    let db = Opened::<S>::new();
    let (edit, command) = db.write(|tx| {
        assert_eq!(tx.find("notes", &text("a"))?, None);
        tx.insert("notes", &text("a"), "user", None)?;
        tx.insert("notes", &text("b"), "user", Some((3, b"\"request\"")))?;
        // A write reads its own changes.
        let edit = tx.find("notes", &text("a"))?.expect("the edit");
        let command = tx.find("notes", &text("b"))?.expect("the command");
        Ok((edit, command))
    });
    assert!(0 < edit.seq && edit.seq < command.seq);
    assert_eq!(
        edit,
        Entry {
            seq: edit.seq,
            owner: "user".into(),
            revision: 1,
            immutable: false,
            frozen: None,
        }
    );
    let request = Frozen {
        revision: 1,
        version: 3,
        payload: b"\"request\"".to_vec(),
    };
    assert_eq!(
        command,
        Entry {
            seq: command.seq,
            owner: "user".into(),
            revision: 1,
            immutable: true,
            frozen: Some(request.clone()),
        }
    );

    let frozen = Frozen {
        revision: 2,
        version: 1,
        payload: b"{\"body\":\"\xe3\x83\xa1\xe3\x83\xa2\"}".to_vec(),
    };
    db.write(|tx| {
        tx.set_revision(edit.seq, 3)?;
        tx.set_frozen(edit.seq, Some(&frozen))?;
        tx.set_checkpoint(edit.seq, Some((2, &[0, 255, 7])))
    });
    db.read(|tx| {
        let row = tx.get(edit.seq)?.expect("the edit");
        assert_eq!((row.revision, row.frozen.as_ref()), (3, Some(&frozen)));
        assert_eq!(tx.checkpoint(edit.seq)?, (Some(2), Some(vec![0, 255, 7])));
        // Each row has its own request and checkpoint.
        assert_eq!(tx.get(command.seq)?.expect("the command"), command);
        assert_eq!(tx.checkpoint(command.seq)?, (None, None));
        Ok(())
    });

    db.write(|tx| {
        tx.set_frozen(edit.seq, None)?;
        tx.set_checkpoint(edit.seq, None)
    });
    db.read(|tx| {
        let row = tx.get(edit.seq)?.expect("the edit");
        assert_eq!((row.revision, row.frozen), (3, None));
        assert_eq!(tx.checkpoint(edit.seq)?, (None, None));
        Ok(())
    });

    // A removed row does not free its number, even the last one.
    db.write(|tx| {
        tx.remove(command.seq)?;
        assert_eq!(tx.get(command.seq)?, None);
        assert_eq!(tx.checkpoint(command.seq)?, (None, None));
        tx.insert("notes", &text("b"), "other", None)
    });
    let again = db.read(|tx| tx.find("notes", &text("b")));
    let again = again.expect("the new row");
    assert!(again.seq > command.seq);
    assert_eq!((again.owner.as_str(), again.revision), ("other", 1));
}

fn keys_and_queues_stay_apart<S: Fixture>() {
    let db = Opened::<S>::new();
    let keys = [
        Key::Integer(1),
        text("1"),
        Key::Integer(i64::MAX),
        Key::Integer(i64::MIN),
        text(""),
        text("メモ"),
    ];
    db.write(|tx| {
        for key in &keys {
            tx.insert("notes", key, "user", None)?;
        }
        tx.insert("images", &Key::Integer(1), "user", None)
    });
    db.read(|tx| {
        let mut seqs = Vec::new();
        for key in &keys {
            seqs.push(tx.find("notes", key)?.expect("every key has its row").seq);
        }
        let image = tx.find("images", &Key::Integer(1))?.expect("the image");
        assert!(seqs.iter().all(|seq| *seq < image.seq));
        assert!(seqs.windows(2).all(|pair| pair[0] < pair[1]));

        assert_eq!(tx.last("notes")?, seqs[5]);
        assert_eq!(tx.last("images")?, image.seq);
        assert_eq!(tx.last("nothing")?, 0);

        // Pages follow `seq` inside one queue and keep the stored key.
        let all = tx.page("notes", 0, i64::MAX, usize::MAX)?;
        let targets: Vec<Key> = all.iter().map(|row| row.target.clone()).collect();
        assert_eq!(targets, keys);
        let middle = tx.page("notes", seqs[0], seqs[4], 2)?;
        let expected = |i: usize| Queued {
            seq: seqs[i],
            target: keys[i].clone(),
            revision: 1,
            frozen: None,
        };
        assert_eq!(middle, [expected(1), expected(2)]);
        assert!(tx.page("notes", seqs[5], i64::MAX, 8)?.is_empty());
        assert!(tx.page("notes", seqs[2], seqs[2], 8)?.is_empty());
        assert_eq!(tx.page("images", 0, i64::MAX, 8)?.len(), 1);
        Ok(())
    });

    // A page reports the frozen revision next to the current one.
    let first = db.read(|tx| tx.find("notes", &keys[0])).expect("the row");
    db.write(|tx| {
        tx.set_revision(first.seq, 4)?;
        let frozen = Frozen {
            revision: 2,
            version: 1,
            payload: b"1".to_vec(),
        };
        tx.set_frozen(first.seq, Some(&frozen))
    });
    let page = db.read(|tx| tx.page("notes", 0, first.seq, 8));
    assert_eq!((page[0].revision, page[0].frozen), (4, Some(2)));
}

fn quarantine_takes_the_row_out_of_the_queue<S: Fixture>() {
    let db = Opened::<S>::new();
    db.write(|tx| {
        tx.insert("notes", &text("bad"), "user", Some((1, &[255])))?;
        tx.insert("notes", &text("good"), "user", Some((1, b"1")))
    });
    let bad = db.read(|tx| tx.find("notes", &text("bad"))).expect("bad");
    db.write(|tx| {
        tx.set_checkpoint(bad.seq, Some((1, &[1, 2])))?;
        tx.quarantine(bad.seq)
    });
    db.read(|tx| {
        assert_eq!(tx.find("notes", &text("bad"))?, None);
        assert_eq!(tx.get(bad.seq)?, None);
        assert_eq!(tx.page("notes", 0, i64::MAX, 8)?.len(), 1);
        Ok(())
    });
    // The target is free again, under a new number.
    db.write(|tx| tx.insert("notes", &text("bad"), "user", None));
    let next = db.read(|tx| tx.find("notes", &text("bad"))).expect("new");
    assert!(next.seq > bad.seq);
}

fn a_failed_write_keeps_nothing_and_tells_nobody<S: Fixture>() {
    let db = Opened::<S>::new();
    db.write(|tx| {
        tx.insert("notes", &text("kept"), "user", None)?;
        tx.set_position("feed", 3)?;
        tx.scheduled();
        tx.scheduled();
        Ok(())
    });
    // Once per committed write, however often it was asked for.
    assert_eq!(db.scheduled(), 1);
    let kept = db.read(|tx| tx.find("notes", &text("kept"))).expect("kept");

    let failed = db.store.write(|tx| {
        tx.insert("notes", &text("lost"), "user", None)?;
        tx.set_revision(kept.seq, 9)?;
        tx.remove(kept.seq)?;
        tx.set_position("feed", 8)?;
        tx.set_position("other", 1)?;
        tx.scheduled();
        Err::<(), _>(Error::Invalid("stop").into())
    });
    assert!(failed.is_err());
    assert_eq!(db.scheduled(), 0);
    db.read(|tx| {
        assert_eq!(tx.find("notes", &text("lost"))?, None);
        assert_eq!(tx.get(kept.seq)?, Some(kept.clone()));
        assert_eq!(tx.position("feed")?, Some(3));
        assert_eq!(tx.position("other")?, None);
        Ok(())
    });

    // A write that registers nothing tells nobody either.
    db.write(|tx| tx.set_position("feed", 0));
    assert_eq!(db.scheduled(), 0);
    assert_eq!(db.read(|tx| tx.position("feed")), Some(0));
}

macro_rules! on {
    ($backend:ident, $store:ty) => {
        mod $backend {
            #[test]
            fn rows_keep_what_they_are_given() {
                super::rows_keep_what_they_are_given::<$store>();
            }

            #[test]
            fn keys_and_queues_stay_apart() {
                super::keys_and_queues_stay_apart::<$store>();
            }

            #[test]
            fn quarantine_takes_the_row_out_of_the_queue() {
                super::quarantine_takes_the_row_out_of_the_queue::<$store>();
            }

            #[test]
            fn a_failed_write_keeps_nothing_and_tells_nobody() {
                super::a_failed_write_keeps_nothing_and_tells_nobody::<$store>();
            }
        }
    };
}

on!(in_memory, whit_sync::memory::Memory);
#[cfg(feature = "sqlite")]
on!(in_sqlite, whit_sqlite::Database);

#[test]
fn memory_refuses_a_write_in_a_read_and_keeps_quarantined_rows() {
    let db = Memory::new(0_u8);
    let refused = db.read(|tx| tx.insert("notes", &text("a"), "user", None));
    assert_eq!(refused, Err(Error::Invalid("write in a read transaction")));
    assert!(db.read(|tx| tx.app_mut().map(|_| ())).is_err());

    db.write(|tx| {
        *tx.app_mut()? = 7;
        tx.insert("notes", &text("a"), "user", Some((1, &[255])))?;
        let row = tx.find("notes", &text("a"))?.expect("the row");
        tx.set_checkpoint(row.seq, Some((1, &[1, 2])))?;
        tx.quarantine(row.seq)
    })
    .unwrap();
    db.read(|tx| {
        assert_eq!(*tx.app(), 7);
        let quarantined = tx.quarantined();
        assert_eq!(quarantined.len(), 1);
        let row = &quarantined[0];
        assert_eq!((row.queue.as_str(), &row.target), ("notes", &text("a")));
        assert_eq!(row.entry.frozen.as_ref().unwrap().payload, [255]);
        assert_eq!(row.checkpoint, Some((1, vec![1, 2])));
        Ok(())
    })
    .unwrap();

    // Application data rolls back with the rows.
    let failed = db.write(|tx| {
        *tx.app_mut()? = 9;
        Err::<(), _>(Error::Invalid("stop"))
    });
    assert!(failed.is_err());
    assert_eq!(db.read(|tx| Ok(*tx.app())), Ok(7));
}

/// Databases written before the rows moved behind the boundary hold
/// requests as JSON text and keys as SQLite integers or text.
#[cfg(feature = "sqlite")]
#[test]
fn sqlite_keeps_its_stored_format() {
    let db = Opened::<whit_sqlite::Database>::new();
    db.write(|tx| {
        tx.insert("notes", &Key::Integer(7), "user", Some((2, b"{\"a\":1}")))?;
        tx.insert("notes", &text("k"), "user", None)?;
        let row = tx.find("notes", &text("k"))?.expect("the row");
        let frozen = Frozen {
            revision: 1,
            version: 2,
            payload: b"\"body\"".to_vec(),
        };
        tx.set_frozen(row.seq, Some(&frozen))?;
        tx.set_checkpoint(row.seq, Some((1, b"{}")))
    });
    let stored: Vec<[String; 6]> = db.read(|tx| {
        tx.query(
            "SELECT typeof(target), target, typeof(payload), payload, payload_version,
                    typeof(checkpoint) FROM sync_outbox ORDER BY seq",
            [],
            |r| {
                let target: whit_sqlite::rusqlite::types::Value = r.get(1)?;
                Ok([
                    r.get(0)?,
                    format!("{target:?}"),
                    r.get(2)?,
                    r.get(3)?,
                    r.get::<_, i64>(4)?.to_string(),
                    r.get(5)?,
                ])
            },
        )
    });
    let row = |cells: [&str; 6]| cells.map(String::from);
    assert_eq!(
        stored,
        [
            row(["integer", "Integer(7)", "text", "{\"a\":1}", "2", "null"]),
            row(["text", "Text(\"k\")", "text", "\"body\"", "2", "blob"]),
        ]
    );

    // A row as an earlier version wrote it reads back the same.
    db.write(|tx| {
        tx.execute(
            "INSERT INTO sync_outbox(queue,target,owner,frozen,payload,immutable,payload_version)
             VALUES('old','op','user',1,'\"x\"',1,1)",
            [],
        )?;
        Ok(())
    });
    let old = db.read(|tx| tx.find("old", &text("op"))).expect("old");
    assert_eq!((old.immutable, old.revision), (true, 1));
    let frozen = old.frozen.expect("a command is frozen");
    assert_eq!(
        (frozen.revision, frozen.version, frozen.payload),
        (1, 1, b"\"x\"".to_vec())
    );
}
