//! Each test explores one account with a different set of events.
//! The reference history only sees inputs and admitted jobs.
use super::super::*;
use super::{JobState, SECOND};
use Action::*;
use Outcome::*;
use whit_machine::{Graph, explore};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scenario {
    Push,
    Outage,
    Authorization,
    Identity,
    Combined,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Scheduled,
    Wake,
    Refresh,
    Resumed,
    Authorized,
    Tick,
    Start,
    Finish(Outcome),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Done,
    Exhausted { progressed: bool },
    DeliveryRetry,
    PushFailed,
    // The pull failed, after a push that finished or one that stalled.
    PullFailed { stalled: bool },
    Offline,
    Refused,
    Interrupted,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct Retry {
    failed: bool,
    due: Option<Duration>,
}

impl Retry {
    // The first failure costs one tick, every subsequent one costs two.
    fn fail(&mut self) {
        self.due = Some(if self.failed { 2 * SECOND } else { SECOND });
        self.failed = true;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct Requests {
    fresh: bool,
    manual: bool,
    repeat_sync: bool,
    delivery: Option<Duration>,
    push: Retry,
    // The last push failed, rather than spending its budget.
    push_failed: bool,
    pull: Retry,
    hold: Retry,
    blocked: bool,
    stale_connection: bool,
    stale_credentials: bool,
}

impl Requests {
    fn tick(&mut self) {
        for d in [
            &mut self.delivery,
            &mut self.push.due,
            &mut self.pull.due,
            &mut self.hold.due,
        ]
        .into_iter()
        .flatten()
        {
            *d = d.saturating_sub(SECOND);
        }
    }

    fn admit(&mut self, kind: JobKind) {
        self.fresh = false;
        if self.delivery == Some(Duration::ZERO) {
            self.delivery = None;
        }
        if self.push.due == Some(Duration::ZERO) {
            self.push.due = None;
        }
        if kind == JobKind::Sync {
            self.manual = false;
            self.repeat_sync = false;
            self.pull.due = None;
        }
    }

    // Derive obligations from the chosen outcome, independently of the
    // Report passed to the driver. A successful early push settles its own
    // backoff but does not settle a failed delivery or an earlier pull.
    fn finish(&mut self, kind: JobKind, outcome: Outcome) {
        let sync = kind == JobKind::Sync;
        match outcome {
            PushFailed | Exhausted { progressed: false } | PullFailed { stalled: true } => {
                self.push.fail();
                self.push_failed = outcome == PushFailed;
            }
            // A push cut short by an outage, refusal or interruption keeps
            // the earlier push failure and its deadline.
            Offline | Refused | Interrupted => {}
            _ => {
                self.push = Retry::default();
                self.push_failed = false;
            }
        }
        if sync {
            if matches!(outcome, PushFailed | PullFailed { .. }) {
                self.pull.fail();
            } else if matches!(outcome, Offline | Refused | Interrupted) {
                // The sync runs again and keeps its failure count.
            } else {
                self.pull = Retry::default();
            }
        }
        if outcome == Offline && !self.stale_connection {
            self.hold.fail();
        } else if outcome != Interrupted {
            // An interruption says nothing about the service.
            self.hold = Retry::default();
        }
        match outcome {
            Offline | Refused | Interrupted => {
                self.fresh = true;
                self.repeat_sync |= sync;
                self.blocked = outcome == Refused && !self.stale_credentials;
            }
            Exhausted { progressed: true } => self.fresh = true,
            DeliveryRetry => self.delivery = Some(2 * SECOND),
            _ => {}
        }
        self.stale_connection = false;
        self.stale_credentials = false;
    }

    fn expected(&self, running: bool, now: Instant, next: Job) -> Next {
        if running || self.blocked {
            return Next::Idle;
        }
        if !self.manual
            && let Some(delay) = self.hold.due
            && !delay.is_zero()
        {
            return Next::WaitUntil(now + delay);
        }
        // An automatic pull retry pushes first, so it also waits for the
        // backoff of a failed push. A push that spent its budget does not
        // keep a sync from its pull, so its backoff does not count.
        let pull = match self.push.due {
            Some(push) if self.push_failed => self.pull.due.map(|d| d.max(push)),
            _ => self.pull.due,
        };
        if self.manual || self.repeat_sync || pull == Some(Duration::ZERO) {
            return Next::Sync(next);
        }
        let earliest = [self.delivery, self.push.due, pull]
            .into_iter()
            .flatten()
            .min();
        if self.fresh || earliest == Some(Duration::ZERO) {
            return Next::Push(next);
        }
        earliest.map_or(Next::Idle, |d| Next::WaitUntil(now + d))
    }
}

#[derive(Clone)]
struct World {
    driver: Driver,
    now: Instant,
    requests: Requests,
    running: Option<(Job, JobKind)>,
    previous: Option<(Job, Report)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    job: JobState,
    previous: bool,
    requests: Requests,
    observed: Requests,
    poll_ok: bool,
    duplicate_ok: bool,
}

impl World {
    fn observed(&self) -> Requests {
        let d = &self.driver;
        let remaining = |at: Instant| at.saturating_duration_since(self.now);
        let retry = |r: JobRetry| Retry {
            failed: r.failures.0 > 0,
            due: r.alarm.at().map(remaining),
        };
        assert_eq!((d.backoff.initial, d.backoff.max), (SECOND, 2 * SECOND));
        Requests {
            fresh: d.push,
            manual: d.refresh,
            repeat_sync: d.sync,
            delivery: d.deliveries.at().map(remaining),
            push: retry(d.push_retry),
            push_failed: d.push_failed,
            pull: retry(d.sync_retry),
            hold: Retry {
                failed: d.outage.failures.0 > 0,
                due: d.outage.until.map(|t| remaining(t.0)),
            },
            blocked: d.is_unauthorized(),
            stale_connection: d.running.is_some_and(|r| r.connection != d.connection),
            stale_credentials: d.running.is_some_and(|r| r.credentials != d.credentials),
        }
    }

    fn key(&self) -> Key {
        let mut polled = self.driver.clone();
        let next = Job(self.driver.next_job + 1);
        let expected = self
            .requests
            .expected(self.running.is_some(), self.now, next);
        let poll_ok = self.driver.running.map(|r| (r.job, r.kind)) == self.running
            && polled.poll(self.now) == expected
            && match expected {
                Next::Idle | Next::WaitUntil(_) => polled == self.driver,
                Next::Push(_) | Next::Sync(_) => polled.next_job == next.0,
            };
        // The only old token we retain is the last completed one. Probe
        // the original report and a refusal with a new deadline. Both
        // must leave every field unchanged, even the absolute counters.
        let duplicate_ok = self.previous.is_none_or(|(old, original)| {
            let poison = Report {
                next_retry: Some(self.now + SECOND),
                ..Report::default().failed(StepFailure::Push(Failure::Unauthorized))
            };
            [original, poison].into_iter().all(|report| {
                let mut after = self.driver.clone();
                after.on_event(Event::Completed(old, report), self.now);
                after == self.driver
            })
        });
        Key {
            job: match self.running {
                None => JobState::Idle,
                Some((_, JobKind::Push)) => JobState::Push,
                Some((_, JobKind::Sync)) => JobState::Sync,
            },
            previous: self.previous.is_some(),
            requests: self.requests,
            observed: self.observed(),
            poll_ok,
            duplicate_ok,
        }
    }

    fn event(&self, event: Event) -> Self {
        let mut next = self.clone();
        next.driver.on_event(event, self.now);
        next
    }

    fn finish(&self, scenario: Scenario, outcome: Outcome) -> Self {
        let (job, kind) = self.running.unwrap();
        // One runner-held delivery. Before it is due, every report echoes
        // its deadline. Starting at or past it consumes the delivery.
        let mut report = Report {
            next_retry: self.requests.delivery.map(|d| self.now + d),
            ..Report::default()
        };
        match outcome {
            Done => report.pulled = kind == JobKind::Sync,
            DeliveryRetry => report.next_retry = Some(self.now + 2 * SECOND),
            Exhausted { progressed } => {
                report.push = PushReport {
                    progressed,
                    exhausted: true,
                }
            }
            PushFailed => report.failure = Some(StepFailure::Push(Failure::Transient)),
            PullFailed { stalled } => {
                report.push.exhausted = stalled;
                report.failure = Some(StepFailure::Pull(Failure::Transient));
            }
            Offline => report.failure = Some(StepFailure::Push(Failure::Outage)),
            Refused => report.failure = Some(StepFailure::Push(Failure::Unauthorized)),
            Interrupted => report.failure = Some(StepFailure::Push(Failure::Interrupted)),
        }
        let mut next = self.event(Event::Completed(job, report));
        next.requests.finish(kind, outcome);
        next.running = None;
        if matches!(scenario, Scenario::Identity | Scenario::Combined) {
            next.previous = Some((job, report));
        }
        next
    }

    fn steps(&self, scenario: Scenario) -> Vec<(Action, Self)> {
        let mut scheduled = self.event(Event::Scheduled);
        scheduled.requests.fresh = true;
        let mut refresh = self.event(Event::Refresh);
        refresh.requests.manual = true;
        let mut steps = vec![(Scheduled, scheduled), (Refresh, refresh)];
        match scenario {
            Scenario::Push => {
                let mut wake = self.event(Event::Wake);
                wake.requests.fresh = true;
                steps.push((Wake, wake));
            }
            Scenario::Outage => {
                let mut resume = self.event(Event::Resumed);
                resume.requests.hold = Retry::default();
                resume.requests.stale_connection = self.running.is_some();
                resume.requests.fresh = true;
                steps.push((Resumed, resume));
            }
            Scenario::Authorization => {
                let mut auth = self.event(Event::Authorized);
                auth.requests.blocked = false;
                auth.requests.stale_credentials = self.running.is_some();
                auth.requests.fresh = true;
                steps.push((Authorized, auth));
            }
            Scenario::Identity => {}
            Scenario::Combined => {
                let mut wake = self.event(Event::Wake);
                wake.requests.fresh = true;
                steps.push((Wake, wake));
                let mut resume = self.event(Event::Resumed);
                let r = &mut resume.requests;
                r.hold = Retry::default();
                r.push = Retry::default();
                r.push_failed = false;
                // A pending pull retry runs now; its failures no longer count.
                r.repeat_sync |= r.pull.due.is_some();
                r.pull = Retry::default();
                r.stale_connection = self.running.is_some();
                r.fresh = true;
                steps.push((Resumed, resume));
                let mut auth = self.event(Event::Authorized);
                auth.requests.blocked = false;
                auth.requests.stale_credentials = self.running.is_some();
                auth.requests.fresh = true;
                steps.push((Authorized, auth));
            }
        }
        let mut tick = self.clone();
        tick.now += SECOND;
        tick.requests.tick();
        steps.push((Tick, tick));

        if let Some((_, kind)) = self.running {
            let mut finish =
                |outcome| steps.push((Finish(outcome), self.finish(scenario, outcome)));
            finish(Done);
            if matches!(
                scenario,
                Scenario::Push | Scenario::Identity | Scenario::Combined
            ) && self.requests.delivery.is_none()
            {
                finish(DeliveryRetry);
            }
            match scenario {
                Scenario::Push => {
                    finish(PushFailed);
                    finish(Exhausted { progressed: false });
                    finish(Exhausted { progressed: true });
                    if kind == JobKind::Sync {
                        finish(PullFailed { stalled: false });
                        finish(PullFailed { stalled: true });
                    }
                }
                Scenario::Outage => finish(Offline),
                Scenario::Authorization => finish(Refused),
                Scenario::Identity => finish(Interrupted),
                Scenario::Combined => {
                    finish(PushFailed);
                    finish(Exhausted { progressed: false });
                    finish(Exhausted { progressed: true });
                    if kind == JobKind::Sync {
                        finish(PullFailed { stalled: false });
                        finish(PullFailed { stalled: true });
                    }
                    finish(Offline);
                    finish(Refused);
                    finish(Interrupted);
                }
            }
        } else {
            let mut next = self.clone();
            let started = match next.driver.poll(self.now) {
                Next::Push(job) => (job, JobKind::Push),
                Next::Sync(job) => (job, JobKind::Sync),
                _ => return steps,
            };
            next.running = Some(started);
            next.requests.admit(started.1);
            steps.push((Start, next));
        }
        steps
    }
}

// Fair polling and completion apply to jobs, not particular outcomes.
// Tick only needs fairness while time can still change a deadline.
// No fairness is assumed for external requests or credential replacement.
fn check(scenario: Scenario, name: &str, limit: usize) -> Graph<Key, Action> {
    let initial = World {
        driver: Driver::new(Backoff::new(SECOND, 2 * SECOND).unwrap()),
        now: Instant::now(),
        running: None,
        previous: None,
        requests: Requests::default(),
    };
    let graph = explore(initial, limit, World::key, |w| w.steps(scenario));
    println!(
        "{name}: {} states, {} transitions",
        graph.len(),
        graph.edges().count()
    );
    graph.assert_always(name, |k| {
        k.requests == k.observed && k.poll_ok && k.duplicate_ok
    });
    let fair: &[fn(Action) -> bool] = &[|a| a == Tick, |a| a == Start, |a| matches!(a, Finish(_))];
    graph.assert_leads_to(
        "FreshWorkStartsOrBlocks",
        |k| k.requests.fresh && !k.requests.blocked,
        |k| !k.requests.fresh || k.requests.blocked,
        fair,
    );
    graph.assert_leads_to(
        "ManualRefreshStartsOrBlocks",
        |k| k.requests.manual && !k.requests.blocked,
        |k| !k.requests.manual || k.requests.blocked,
        fair,
    );
    assert!(
        graph
            .edges()
            .any(|(k, a, _)| { a == Refresh && k.job != JobState::Idle && !k.requests.manual })
    );
    if matches!(scenario, Scenario::Push | Scenario::Combined) {
        graph.assert_leads_to(
            "DeliveryAlarmServed",
            |k| k.requests.delivery.is_some() && !k.requests.blocked,
            |k| k.requests.delivery.is_none() || k.requests.blocked,
            fair,
        );
        graph.assert_leads_to(
            "RetryStarts",
            |k| {
                k.job == JobState::Idle
                    && !k.requests.blocked
                    && (k.requests.push.due.is_some()
                        || k.requests.delivery.is_some()
                        || k.requests.pull.due.is_some())
            },
            |k| k.job != JobState::Idle || k.requests.blocked,
            fair,
        );
    }
    if scenario != Scenario::Push {
        graph.assert_leads_to(
            "InterruptedSyncRestartsOrBlocks",
            |k| k.requests.repeat_sync && !k.requests.blocked,
            |k| k.job == JobState::Sync || k.requests.blocked,
            fair,
        );
    }
    graph
}

#[test]
fn push_scheduling() {
    let graph = check(Scenario::Push, "PushScheduling", 4096);
    for action in [Scheduled, Wake] {
        assert!(
            graph
                .edges()
                .any(|(k, a, _)| a == action && k.job != JobState::Idle && !k.requests.fresh)
        );
    }
    assert!(graph.edges().any(|(k, a, _)| {
        a == Finish(Exhausted { progressed: false }) && !k.requests.fresh && !k.requests.manual
    }));
    assert!(graph.edges().any(|(k, a, _)| {
        a == Finish(Exhausted { progressed: true }) && k.requests.delivery.is_some()
    }));
    assert!(graph.edges().any(|(k, a, _)| {
        a == Start && k.requests.fresh && k.requests.pull.due == Some(SECOND)
    }));
    // A pull retry that comes due before the push retry waits for a failed
    // push, but starts when the push only spent its budget.
    let early_pull = |k: &Key| {
        k.job == JobState::Idle
            && !k.requests.fresh
            && !k.requests.manual
            && k.requests.pull.due == Some(Duration::ZERO)
            && k.requests.push.due == Some(SECOND)
    };
    assert!(
        graph
            .edges()
            .any(|(k, a, _)| a == Tick && early_pull(k) && k.requests.push_failed)
    );
    assert!(
        graph
            .edges()
            .any(|(k, a, _)| a == Start && early_pull(k) && !k.requests.push_failed)
    );
}

#[test]
fn outage_recovery() {
    let graph = check(Scenario::Outage, "OutageRecovery", 512);
    assert!(
        graph
            .edges()
            .any(|(k, a, _)| a == Finish(Offline) && k.requests.stale_connection)
    );
    assert!(graph.edges().any(|(k, a, _)| {
        a == Start && k.requests.manual && k.requests.hold.due == Some(2 * SECOND)
    }));
}

#[test]
fn authorization() {
    let graph = check(Scenario::Authorization, "Authorization", 256);
    assert!(
        graph
            .edges()
            .any(|(k, a, _)| a == Finish(Refused) && k.requests.stale_credentials)
    );
    assert!(
        graph
            .edges()
            .any(|(k, a, _)| a == Authorized && k.requests.blocked && k.requests.manual)
    );
}

#[test]
fn completion_identity() {
    let graph = check(Scenario::Identity, "CompletionIdentity", 512);
    for job in [JobState::Idle, JobState::Push, JobState::Sync] {
        assert!(graph.edges().any(|(k, _, _)| {
            k.previous && k.job == job && k.requests.manual && k.requests.delivery.is_some()
        }));
    }
    assert!(
        graph
            .edges()
            .any(|(k, a, _)| a == Start && k.requests.repeat_sync && !k.requests.manual)
    );
}

#[test]
fn combined_events() {
    let graph = check(Scenario::Combined, "CombinedEvents", 16384);
    // Interactions the separate graphs cannot reach.
    assert!(
        graph
            .edges()
            .any(|(k, a, _)| a == Resumed && k.requests.push.due.is_some())
    );
    assert!(
        graph.edges().any(|(k, a, _)| {
            matches!(a, Finish(PushFailed | Refused)) && k.requests.hold.failed
        })
    );
    assert!(graph.edges().any(|(k, a, _)| {
        a == Finish(Offline) && k.requests.stale_credentials && !k.requests.stale_connection
    }));
    assert!(graph.edges().any(|(k, a, t)| {
        a == Finish(Interrupted) && k.requests.hold.due == Some(SECOND) && t.requests.repeat_sync
    }));
}
