use std::{
    any::TypeId,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};
use whit_query::{
    changes::ChangeBus,
    command::{Command, CommandError, Concurrency, Invocation},
};

const WAIT: Duration = Duration::from_secs(3);
struct Rows;

#[test]
fn reject_holds_the_key_from_begin_through_notification_and_releases_on_drop() {
    let bus = ChangeBus::default();
    let (tx, rx) = mpsc::channel();
    let cmd = Arc::new(Command::new(
        bus.clone(),
        Concurrency::Reject.by_key(|&x| x),
        |c| c.mark::<Rows>(),
        Ok::<_, ()>,
    ));
    let owner = cmd.clone();
    let _watch = bus.listen(&[TypeId::of::<Rows>()], move || {
        tx.send(owner.begin(1).is_none()).unwrap()
    });
    let call = cmd.begin(1).unwrap();
    assert!(cmd.begin(1).is_none());
    assert_eq!(cmd.execute(1), Err(CommandError::Busy));
    assert!(cmd.begin(2).is_some());
    drop(call);
    assert!(rx.try_recv().is_err());
    let call = cmd.begin(1).unwrap();
    assert_eq!(thread::spawn(move || call.execute()).join().unwrap(), Ok(1));
    assert!(rx.recv_timeout(WAIT).unwrap());
    assert!(rx.try_recv().is_err());
    assert!(cmd.begin(1).is_some());
}

#[test]
fn serial_queues_at_execute_so_a_later_tap_can_use_the_only_worker() {
    let cmd = Command::new(
        ChangeBus::default(),
        Concurrency::Serial,
        |_| {},
        Ok::<_, ()>,
    );
    let a = cmd.begin(1).unwrap();
    let b = cmd.begin(2).unwrap();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        tx.send(b.execute()).unwrap();
        tx.send(cmd.execute(3)).unwrap();
        tx.send(a.execute()).unwrap();
    });
    for id in [2, 3, 1] {
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), Ok(id));
    }
}

#[test]
fn reentry_on_the_worker_from_write_and_notification_returns_busy() {
    for policy in [Concurrency::Serial, Concurrency::Reject] {
        let bus = ChangeBus::default();
        let cmd = Arc::new(OnceLock::<Command<(), (), ()>>::new());
        let owner = Arc::downgrade(&cmd);
        let (tx, rx) = mpsc::channel();
        let (again, written) = (owner.clone(), tx.clone());
        let _listen = bus.listen(&[TypeId::of::<Rows>()], move || {
            tx.send(owner.upgrade().unwrap().get().unwrap().execute(()))
                .unwrap();
        });
        cmd.set(Command::new(
            bus,
            policy,
            |c| c.mark::<Rows>(),
            move |()| {
                written
                    .send(again.upgrade().unwrap().get().unwrap().execute(()))
                    .unwrap();
                Ok(())
            },
        ))
        .ok()
        .unwrap();
        let a = cmd.get().unwrap().begin(()).unwrap();
        let worker = thread::spawn(move || a.execute());
        for _ in 0..2 {
            assert_eq!(rx.recv_timeout(WAIT).unwrap(), Err(CommandError::Busy));
        }
        assert_eq!(worker.join().unwrap(), Ok(()));
    }
}

#[test]
fn parallel_calls_overlap_and_keep_the_writer_alive() {
    let (tx, rx) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let gate = Mutex::new(gate);
    let cmd = Command::new(
        ChangeBus::default(),
        Concurrency::Parallel,
        |_| {},
        move |block| {
            if block {
                tx.send(()).unwrap();
                gate.lock().unwrap().recv_timeout(WAIT).unwrap();
            }
            Ok::<_, ()>(())
        },
    );
    let a = cmd.begin(true).unwrap();
    let b = cmd.begin(false).unwrap();
    drop(cmd);
    let worker = thread::spawn(move || a.execute());
    rx.recv_timeout(WAIT).unwrap();
    b.execute().unwrap();
    release.send(()).unwrap();
    worker.join().unwrap().unwrap();
}

#[test]
fn custom_admission_and_release_cover_cancellation_failure_success_and_unwind() {
    let released = Arc::new(AtomicUsize::new(0));
    let count = released.clone();
    let cmd = Command::from_begin(move |i| {
        let count = count.clone();
        if i == 0 {
            return None;
        }
        Some(
            Invocation::new(move || match i {
                1 => Err(CommandError::Failed("write")),
                2 => panic!("writer"),
                _ => Ok(i),
            })
            .on_release(move || {
                count.fetch_add(1, Ordering::SeqCst);
            }),
        )
    });
    assert_eq!(cmd.execute(0), Err(CommandError::Busy));
    assert_eq!(released.load(Ordering::SeqCst), 0);
    drop(cmd.begin(3).unwrap());
    assert_eq!(released.load(Ordering::SeqCst), 1);
    assert_eq!(cmd.execute(1), Err(CommandError::Failed("write")));
    assert!(catch_unwind(AssertUnwindSafe(|| cmd.execute(2))).is_err());
    let last = cmd.begin(4).unwrap();
    drop(cmd);
    assert_eq!(last.execute(), Ok(4));
    assert_eq!(released.load(Ordering::SeqCst), 4);
}
