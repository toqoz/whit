//! Coordinate buffered input with serialized writes. The owner keeps the fields,
//! chooses the deadlines and does I/O outside its lock. There is no timer here.
use std::time::Instant;

/// Identifies an edit within one [Autosave]. A later write can cover several edits.
#[derive(Clone, Copy, Debug, Eq, PartialEq, PartialOrd, Ord)]
pub struct Revision(u64);

/// Save progress for one input buffer. Call [Self::edit] under the same lock as
/// the field change, and [Self::begin] under that lock when taking a snapshot.
/// Pair each successful begin with one [Self::saved] or [Self::failed].
/// A command can suspend the timer simply by not polling while it owns the
/// buffer. Resume by checking [Self::deadline] on release.
#[derive(Debug, Default)]
pub struct Autosave {
    revision: u64,
    settled: u64,
    writing: Option<u64>,
    deadline: Option<Instant>,
    failures: u32,
}

impl Autosave {
    /// Debounce from this edit. Once a write is due, further typing cannot
    /// postpone it. Use a zero delay for changes that must wake a sleeping writer.
    pub fn edit(&mut self, now: Instant, delay: std::time::Duration) -> Revision {
        self.revision += 1;
        if self.deadline.is_none_or(|due| due > now) {
            self.deadline = Some(now.checked_add(delay).unwrap_or(now));
        }
        Revision(self.revision)
    }

    /// Includes edits in flight and edits waiting for an explicit retry.
    pub fn pending(&self) -> bool {
        self.revision != self.settled
    }

    /// Has a write or an explicit replacement settled this edit?
    pub fn settled_through(&self, edit: Revision) -> bool {
        self.settled >= edit.0
    }

    /// Consecutive failures of the current save cycle. A successful save or
    /// replacement clears the count. Typing alone cannot report a recovery.
    pub fn failures(&self) -> u32 {
        self.failures
    }

    /// Next requested wake, if any. Check again when the timer fires.
    pub fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    /// Start a write if due. Rechecking after acquiring the writer prevents an
    /// old timer from flushing a new edit after a commit or a manual flush.
    pub fn begin_due(&mut self, now: Instant) -> bool {
        self.deadline.is_some_and(|due| due <= now) && self.begin()
    }

    /// Start an explicit flush, even before a timer or after retries stop.
    pub fn begin(&mut self) -> bool {
        if self.writing.is_some() || !self.pending() {
            return false;
        }
        self.deadline = None;
        self.writing = Some(self.revision);
        true
    }

    /// Acknowledge exactly the snapshot taken at begin, leaving newer edits pending.
    pub fn saved(&mut self) {
        self.settled = self.writing.take().expect("save was not started");
        self.failures = 0;
    }

    /// Keep the failed input. A newer edit already has its own deadline.
    /// Pass None to wait for another edit or an explicit flush.
    pub fn failed(&mut self, retry_at: Option<Instant>) {
        let attempted = self.writing.take().expect("save was not started");
        self.failures = self.failures.saturating_add(1);
        if attempted == self.revision {
            self.deadline = retry_at;
        }
    }

    /// Replace the buffer from storage or a committed command, with no save
    /// pending. This also settles any edits the user explicitly discarded.
    pub fn replace(&mut self) {
        assert!(
            self.writing.is_none(),
            "finish the write before replacement"
        );
        self.settled = self.revision;
        self.deadline = None;
        self.failures = 0;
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
        assert!(!input.begin_due(t + TICK));
        input.replace();
        input.edit(t + TICK, TICK);
        assert!(!input.begin_due(t + TICK + TICK / 2));
        input.edit(t + TICK + TICK / 2, Duration::ZERO);
        input.edit(t + TICK + TICK / 2, TICK);
        assert!(input.begin_due(t + TICK + TICK / 2));
        input.saved();
        assert!(!input.pending());
        assert!(!input.begin());
    }

    #[test]
    fn an_older_result_cannot_acknowledge_or_delay_new_input() {
        for fail in [false, true] {
            let t = Instant::now();
            let mut input = Autosave::default();
            let a = input.edit(t, TICK);
            assert!(input.begin());
            let b = input.edit(t, TICK);
            assert!(!input.begin());
            if fail {
                input.failed(Some(t + 5 * TICK));
            } else {
                input.saved();
            }
            assert_eq!(input.settled_through(a), !fail);
            assert!(!input.settled_through(b));
            assert!(input.begin_due(t + TICK));
            input.saved();
            assert!(input.settled_through(b));
            assert_eq!(input.failures(), 0);
        }
    }

    #[test]
    fn retry_from_completion_then_pause_without_losing_the_buffer() {
        let mut input = Autosave::default();
        let t = Instant::now();
        input.edit(t, TICK);
        assert!(input.begin_due(t + TICK));
        let end = t + 10 * TICK;
        input.failed(Some(end + TICK));
        assert!(!input.begin_due(end));
        assert!(input.begin_due(end + TICK));
        input.failed(None);
        assert_eq!(input.failures(), 2);
        assert!(input.pending());
        assert_eq!(input.deadline(), None);
        assert!(input.begin());
        input.saved();
        assert!(!input.pending());
    }
}
