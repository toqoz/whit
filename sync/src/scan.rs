//! The decisions of a queue scan, without its storage. The caller performs
//! each read or write the scan asks for, synchronously or not, and reports
//! the result. The order of deliveries depends only on those results.
#[cfg(feature = "tracing")]
use super::diagnostics;
use super::{Attempt, Batch, Error, OutboxKey, Queued, Reservation};
use std::collections::HashSet;

/// Rows per read. Keyset pagination also bounds the memory used by a
/// cold-start backlog.
pub(crate) const PAGE: usize = 64;

/// Scan once per round so one busy key cannot starve the other keys.
/// A new round picks up edits scheduled during the previous round.
pub(crate) struct Scan<K> {
    queue: &'static str,
    work: std::vec::IntoIter<(i64, K, i64)>,
    /// The row whose reservation was asked for and not yet reported. A
    /// caller that gave up in between is asked for it again.
    reserving: Option<(i64, K, i64)>,
    after: i64,
    through: i64,
    /// The round that is starting has spent its scan of the budget, and
    /// its boundary is being read.
    began: bool,
    /// The boundary of the round that is starting has been read.
    bounded: bool,
    rescan: bool,
    /// Retries of this queue at the start of the round that the round has
    /// not read yet. Those left at its end are for removed rows.
    unseen: HashSet<(i64, i64)>,
}

/// The storage access a scan needs next.
pub(crate) enum Ask {
    /// Read the queue's last `seq`, then call [`Scan::bounded`].
    Boundary,
    /// Read this page, then call [`Scan::paged`].
    Page { after: i64, through: i64 },
    /// Reserve [`Scan::reserving`] in a write, then call
    /// [`Scan::reserved`], or [`Scan::refused`] if the write failed.
    Reserve,
    /// Nothing more in this run.
    Done,
}

/// What a committed reservation means for the caller.
pub(crate) enum Reserved<K, R> {
    /// Hand this request for this key to the transport.
    Deliver(K, Attempt<R>),
    /// Tell `Push::on_prepare_rejected`, then ask again.
    Rejected(&'static str),
    /// Ask again.
    Skipped,
}

/// A reservation that took its row out of the queue. Unlike every other
/// outcome, reserving the row again does not find it again. A scan whose
/// caller gave up keeps this, so that the count and the notice of it are
/// not lost with the answer.
#[derive(Clone, Copy)]
pub(crate) enum Taken {
    Consumed {
        rejection: Option<&'static str>,
        rescheduled: bool,
    },
    Quarantined,
}

impl Taken {
    pub(crate) fn of<R>(outcome: &Reservation<R>) -> Option<Self> {
        match *outcome {
            Reservation::Consumed {
                rejection,
                rescheduled,
            } => Some(Self::Consumed {
                rejection,
                rescheduled,
            }),
            Reservation::Quarantined => Some(Self::Quarantined),
            _ => None,
        }
    }

    pub(crate) fn outcome<R>(self) -> Reservation<R> {
        match self {
            Self::Consumed {
                rejection,
                rescheduled,
            } => Reservation::Consumed {
                rejection,
                rescheduled,
            },
            Self::Quarantined => Reservation::Quarantined,
        }
    }
}

impl<K: OutboxKey> Scan<K> {
    pub(crate) fn new(queue: &'static str) -> Self {
        Self {
            queue,
            work: Vec::new().into_iter(),
            reserving: None,
            after: 0,
            through: 0,
            began: false,
            bounded: false,
            rescan: false,
            unseen: HashSet::new(),
        }
    }

    /// The key to reserve, after [`Ask::Reserve`].
    pub(crate) fn reserving(&self) -> &K {
        let (_, key, _) = self
            .reserving
            .as_ref()
            .expect("a reservation was asked for");
        key
    }

    /// The row to reserve as `(seq, revision)`, after [`Ask::Reserve`].
    pub(crate) fn reserving_id(&self) -> (i64, i64) {
        let (seq, _, revision) = self
            .reserving
            .as_ref()
            .expect("a reservation was asked for");
        (*seq, *revision)
    }

    /// What the scan needs next. Asking again without an answer asks for
    /// the same thing and changes nothing, so a caller that gave up while
    /// its store worked goes on where it was.
    pub(crate) fn ask(&mut self, batch: &mut Batch) -> Ask {
        if self.reserving.is_some() {
            return Ask::Reserve;
        }
        for (seq, key, revision) in self.work.by_ref() {
            if batch.blocked.contains(&(seq, revision)) || batch.deferred(seq, revision) {
                continue;
            }
            self.reserving = Some((seq, key, revision));
            return Ask::Reserve;
        }
        // Freeze the scan boundary too: a busy producer can keep adding
        // new keys while the transport is suspended.
        if self.after == 0 && !self.bounded {
            if !self.began {
                if !batch.begin_scan(self.queue) {
                    return Ask::Done;
                }
                self.unseen = batch.retries_of(self.queue);
                self.began = true;
            }
            return Ask::Boundary;
        }
        Ask::Page {
            after: self.after,
            through: self.through,
        }
    }

    pub(crate) fn bounded(&mut self, through: i64) {
        self.through = through;
        self.began = false;
        self.bounded = true;
    }

    /// Whether the scan goes on. `false` ends this call for the queue.
    pub(crate) fn paged(&mut self, batch: &mut Batch, rows: Vec<Queued>) -> Result<bool, Error> {
        self.bounded = false;
        // An unreadable key fails the page before the scan moves past it.
        let mut work = Vec::with_capacity(rows.len());
        for row in rows {
            let key =
                K::from_key(row.target).ok_or(Error::Invalid("outbox key of another kind"))?;
            work.push((row.seq, key, row.frozen.unwrap_or(row.revision)));
        }
        if let Some((last, _, _)) = work.last() {
            self.after = *last;
            for (seq, _, revision) in &work {
                self.unseen.remove(&(*seq, *revision));
            }
            self.work = work.into_iter();
            return Ok(true);
        }
        // The round read every row up to its boundary, and a retried
        // row is never newer than that: the rest are gone, for example
        // removed by a pull. A long-lived runner must not keep them.
        for id in std::mem::take(&mut self.unseen) {
            batch.forget(id);
        }
        if self.rescan {
            self.after = 0;
            self.rescan = false;
            Ok(true)
        } else {
            Ok(false)
        }
    }
}

impl<K> Scan<K> {
    /// The write of a reservation failed, and nothing of it is stored.
    /// The scan goes on with the next row, as it always did.
    pub(crate) fn refused(&mut self) {
        self.reserving = None;
    }

    pub(crate) fn reserved<R>(
        &mut self,
        batch: &mut Batch,
        outcome: Reservation<R>,
    ) -> Reserved<K, R> {
        let (seq, key, revision) = self.reserving.take().expect("a reservation was asked for");
        let id = (seq, revision);
        let attempt = match outcome {
            Reservation::Ready(attempt) => attempt,
            Reservation::Skipped => {
                batch.forget(id);
                return Reserved::Skipped;
            }
            Reservation::Consumed {
                rejection,
                rescheduled,
            } => {
                batch.forget(id);
                self.rescan |= rescheduled;
                let Some(reason) = rejection else {
                    return Reserved::Skipped;
                };
                batch.rejected += 1;
                #[cfg(feature = "tracing")]
                diagnostics::report!(PREPARE_REJECTED, reason);
                return Reserved::Rejected(reason);
            }
            Reservation::Unsupported(seq, revision) => {
                batch.blocked.insert((seq, revision));
                batch.unsupported += 1;
                #[cfg(feature = "tracing")]
                if batch.unsupported == 1 {
                    diagnostics::report!(UNSUPPORTED);
                }
                return Reserved::Skipped;
            }
            Reservation::Quarantined => {
                batch.forget(id);
                batch.quarantined += 1;
                #[cfg(feature = "tracing")]
                diagnostics::report!(QUARANTINED);
                return Reserved::Skipped;
            }
        };
        self.rescan = true;
        let id = (attempt.seq, attempt.revision);
        // An abandoned delivery must not spin in the same run.
        batch.blocked.insert(id);
        // This attempt is what the delivery's alarm was for.
        batch.take_alarm(id);
        batch.unsettled = Some((self.queue, id));
        Reserved::Deliver(key, attempt)
    }
}
