//! Coordinate buffered input with serialized writes. The owner keeps the fields,
//! chooses the deadlines and does I/O outside its lock. There is no timer here.
use std::{
    sync::{Arc, Mutex, MutexGuard},
    time::Instant,
};

/// Identifies an edit within one [Autosave]. A later write can cover several edits.
#[derive(Clone, Copy, Debug, Eq, PartialEq, PartialOrd, Ord)]
pub struct Revision(u64);

/// Save progress for one input buffer. Call [Self::edit] under the same lock as
/// the field change, and [Self::begin] under that lock when taking a snapshot.
/// Only the returned [Save] may settle that write. It holds no lock during I/O.
///
/// A command can suspend the timer simply by not polling while it owns the
/// buffer. Resume by checking [Self::deadline] on release.
#[derive(Debug, Default)]
pub struct Autosave(Arc<Mutex<Progress>>);

// A single allocation per buffer lets a save outlive the fields lock without
// borrowing the editor or calling application code from a destructor.
#[derive(Debug, Default)]
struct Progress {
    revision: u64,
    settled: u64,
    writing: bool,
    deadline: Option<Instant>,
    failures: u32,
}

/// One snapshot in flight. Dropping it, including during unwinding, is
/// equivalent to `failed(None)`. The next edit or explicit flush can retry.
#[derive(Debug)]
#[must_use = "finish the save or drop it to leave the edit pending"]
pub struct Save {
    progress: Arc<Mutex<Progress>>,
    revision: u64,
    result: Result<(), Option<Instant>>,
}

impl Save {
    /// Acknowledge this snapshot, leaving any newer edits pending.
    pub fn saved(mut self) {
        self.result = Ok(());
    }

    /// Keep this input pending. Pass None to wait for an edit or explicit flush.
    /// A newer edit always keeps its own deadline.
    pub fn failed(mut self, retry_at: Option<Instant>) {
        self.result = Err(retry_at);
    }
}

impl Drop for Save {
    fn drop(&mut self) {
        let mut p = self.progress.lock().unwrap_or_else(|e| e.into_inner());
        p.writing = false;
        // A replacement superseded this snapshot while it was in flight.
        if self.revision <= p.settled {
            return;
        }
        match self.result {
            Ok(()) => {
                p.settled = self.revision;
                p.failures = 0;
            }
            Err(retry_at) => {
                p.failures = p.failures.saturating_add(1);
                if p.revision == self.revision {
                    p.deadline = retry_at;
                }
            }
        }
    }
}

impl Autosave {
    fn progress(&self) -> MutexGuard<'_, Progress> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Debounce from this edit. Once a write is due, further typing cannot
    /// postpone it. Use a zero delay for changes that must wake a sleeping writer.
    pub fn edit(&mut self, now: Instant, delay: std::time::Duration) -> Revision {
        let mut p = self.progress();
        p.revision += 1;
        if p.deadline.is_none_or(|due| due > now) {
            p.deadline = Some(now.checked_add(delay).unwrap_or(now));
        }
        Revision(p.revision)
    }

    /// Includes edits in flight and edits waiting for an explicit retry.
    pub fn pending(&self) -> bool {
        let p = self.progress();
        p.revision != p.settled
    }

    /// Has a write or an explicit replacement settled this edit?
    pub fn settled_through(&self, edit: Revision) -> bool {
        self.progress().settled >= edit.0
    }

    /// Consecutive failures of the current save cycle. A successful save or
    /// replacement clears the count. Typing alone cannot report a recovery.
    pub fn failures(&self) -> u32 {
        self.progress().failures
    }

    /// Next requested wake, if any. Check again when the timer fires.
    pub fn deadline(&self) -> Option<Instant> {
        self.progress().deadline
    }

    /// Start a write if due. Recheck after acquiring the writer so an old
    /// timer cannot flush a new edit after a commit or a manual flush.
    pub fn begin_due(&mut self, now: Instant) -> Option<Save> {
        self.start(Some(now))
    }

    /// Start an explicit flush, even before a timer or after retries stop.
    pub fn begin(&mut self) -> Option<Save> {
        self.start(None)
    }

    fn start(&mut self, timer: Option<Instant>) -> Option<Save> {
        let mut p = self.progress();
        if p.writing
            || p.revision == p.settled
            || timer.is_some_and(|now| p.deadline.is_none_or(|due| due > now))
        {
            return None;
        }
        p.writing = true;
        p.deadline = None;
        Some(Save {
            progress: self.0.clone(),
            revision: p.revision,
            result: Err(None),
        })
    }

    /// Supersede all current edits, including any late save result. The caller
    /// still serializes actual storage writes with the replacement transaction.
    pub fn replace(&mut self) {
        let mut p = self.progress();
        p.settled = p.revision;
        p.deadline = None;
        p.failures = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const TICK: Duration = Duration::from_millis(400);

    #[test]
    fn late_timer_cannot_flush_a_replacement_or_postpone_an_urgent_edit() {
        let mut input = Autosave::default();
        let t = Instant::now();
        input.edit(t, TICK);
        input.edit(t + TICK / 2, TICK);
        assert!(input.begin_due(t + TICK).is_none());
        input.replace();
        input.edit(t + TICK, TICK);
        assert!(input.begin_due(t + TICK + TICK / 2).is_none());
        input.edit(t + TICK + TICK / 2, Duration::ZERO);
        input.edit(t + TICK + TICK / 2, TICK);
        let save = input.begin_due(t + TICK + TICK / 2).unwrap();
        save.saved();
        assert!(!input.pending());
        assert!(input.begin().is_none());
    }

    #[test]
    fn an_older_result_cannot_acknowledge_or_delay_new_input() {
        for fail in [false, true] {
            let t = Instant::now();
            let mut input = Autosave::default();
            let a = input.edit(t, TICK);
            let save = input.begin().unwrap();
            let b = input.edit(t, TICK);
            assert!(input.begin().is_none());
            if fail {
                save.failed(Some(t + 5 * TICK));
            } else {
                save.saved();
            }
            assert_eq!(input.settled_through(a), !fail);
            assert!(!input.settled_through(b));
            let save = input.begin_due(t + TICK).unwrap();
            save.saved();
            assert!(input.settled_through(b));
            assert_eq!(input.failures(), 0);
        }
    }

    #[test]
    fn retry_from_completion_then_pause_without_losing_the_buffer() {
        let mut input = Autosave::default();
        let t = Instant::now();
        input.edit(t, TICK);
        let save = input.begin_due(t + TICK).unwrap();
        let end = t + 10 * TICK;
        save.failed(Some(end + TICK));
        assert!(input.begin_due(end).is_none());
        let save = input.begin_due(end + TICK).unwrap();
        save.failed(None);
        assert_eq!(input.failures(), 2);
        assert!(input.pending());
        assert_eq!(input.deadline(), None);
        let save = input.begin().unwrap();
        save.saved();
        assert!(!input.pending());
    }

    #[test]
    fn an_abandoned_write_releases_only_its_own_buffer() {
        let t = Instant::now();
        let mut input = Autosave::default();
        let first = input.edit(t, TICK);
        let save = input.begin().unwrap();
        let next = input.edit(t, TICK);
        assert!(
            std::panic::catch_unwind(move || {
                let _save = save;
                panic!("write interrupted");
            })
            .is_err()
        );
        assert!(!input.settled_through(first));
        assert_eq!(input.failures(), 1);
        assert_eq!(input.deadline(), Some(t + TICK));
        drop(input.begin_due(t + TICK).unwrap());
        assert_eq!(input.failures(), 2);
        assert_eq!(input.deadline(), None);
        assert!(input.pending());
        input.begin().unwrap().saved();
        assert!(input.settled_through(next));
        assert_eq!(input.failures(), 0);
    }

    #[test]
    fn a_late_result_cannot_revive_a_replaced_buffer() {
        let t = Instant::now();
        for failed in [false, true] {
            let mut input = Autosave::default();
            input.edit(t, TICK);
            let save = input.begin().unwrap();
            input.replace();
            let next = input.edit(t, TICK);
            assert!(input.begin().is_none());
            if failed {
                save.failed(Some(t));
            } else {
                save.saved();
            }
            assert!(!input.settled_through(next));
            assert_eq!(input.failures(), 0);
            assert_eq!(input.deadline(), Some(t + TICK));
            input.begin().unwrap().saved();
        }
    }
}
