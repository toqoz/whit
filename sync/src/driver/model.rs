//! Finite slice shared with sync/model/Resume.tla. Only the current job
//! completes, pushes succeed and pulls may succeed, defer or fail transiently.
use super::*;
use Action::*;
use std::collections::BTreeSet;

mod runner;
mod scenarios;

const SECOND: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Tick,
    Refresh,
    Resumed,
    StartSync,
    StartPush,
    Transient,
    Defer,
    Success,
    Pushed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum JobState {
    Idle,
    Push,
    Sync,
}

// Independent obligations from inputs and observed job starts. Never use
// the driver's flags to decide whether a request still needs service.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct History {
    demand: bool,
    held: bool,
    owe_push: bool,
    had_failure: bool,
    retry: Option<Duration>,
    retry_now: bool,
}

#[derive(Clone)]
struct World {
    driver: Driver,
    now: Instant,
    parity: bool,
    history: History,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    job: JobState,
    push: bool,
    sync: bool,
    refresh: bool,
    alarm: Option<Duration>,
    failed: bool,
    parity: bool,
    history: History,
    poll_ok: bool,
}

impl World {
    // Derive the expected result from external inputs and earlier outcomes.
    // A poll that returns no work must leave even a future alarm intact.
    fn poll_ok(&self) -> bool {
        let h = self.history;
        let mut after = self.driver.clone();
        let result = after.poll(self.now);
        if self.driver.is_syncing() {
            return result == Next::Idle && after == self.driver;
        }
        let sync = h.demand || h.retry_now || h.retry == Some(Duration::ZERO);
        let started = after.running.map(|r| (r.kind, r.job));
        match result {
            Next::Sync(job) => sync && started == Some((JobKind::Sync, job)),
            Next::Push(job) => !sync && h.owe_push && started == Some((JobKind::Push, job)),
            _ => {
                let wait = h
                    .retry
                    .map_or(Next::Idle, |d| Next::WaitUntil(self.now + d));
                !sync && !h.owe_push && result == wait && after == self.driver
            }
        }
    }

    fn key(&self) -> Key {
        // Exhaustive patterns force a decision about every new field, even
        // when an omitted distinction would only matter several steps later.
        let Driver {
            backoff: Backoff { initial, max },
            push,
            sync,
            refresh,
            deliveries: Alarm(deliveries),
            push_retry,
            push_failed,
            sync_retry,
            outage,
            running,
            next_job,
            credentials,
            connection,
            unauthorized,
        } = self.driver;

        let JobRetry {
            failures: Failures(failures),
            alarm: Alarm(alarm),
        } = sync_retry;
        let JobRetry {
            failures: Failures(push_failures),
            alarm: Alarm(push_alarm),
        } = push_retry;
        let Outage {
            failures: Failures(outages),
            until,
        } = outage;

        // Successful pushes, no delivery failures, outage or credential events.
        assert_eq!((deliveries, push_failures, push_alarm), (None, 0, None));
        assert!(!push_failed);
        assert_eq!((outages, until), (0, None));
        assert_eq!((credentials, unauthorized), (0, false));

        // Only the running job can complete. Connection generations matter
        // only to outage reports, which this scenario never sends.
        let job = match running {
            None => JobState::Idle,
            Some(Running {
                job: Job(id),
                kind,
                credentials: started_with,
                connection: started_on,
            }) => {
                assert_eq!(id, next_job);
                assert_eq!(started_with, credentials);
                assert!(started_on <= connection);
                match kind {
                    JobKind::Push => JobState::Push,
                    JobKind::Sync => JobState::Sync,
                }
            }
        };
        // One prior failure suffices to reach the cap on the next failure.
        assert_eq!((initial, max), (2 * SECOND, 4 * SECOND));
        Key {
            job,
            push,
            sync,
            refresh,
            // Only time remaining affects poll. All expired alarms are due.
            alarm: alarm.map(|at| at.saturating_duration_since(self.now)),
            failed: failures != 0,
            parity: self.parity,
            history: self.history,
            poll_ok: self.poll_ok(),
        }
    }

    fn event(&self, event: Event) -> Self {
        let mut next = self.clone();
        next.driver.on_event(event, self.now);
        next
    }

    fn steps(&self) -> Vec<(Action, Self)> {
        let mut refresh = self.event(Event::Refresh);
        refresh.history.demand = true;
        refresh.history.held = false;

        let mut resume = self.event(Event::Resumed);
        resume.history.owe_push = true;
        resume.history.had_failure = false;
        resume.history.retry_now |= self.history.retry.is_some();
        resume.history.retry = None;

        let mut tick = self.clone();
        tick.now += SECOND;
        // Even past the last deadline, a tick must change the state for fairness.
        tick.parity = !self.parity;
        tick.history.retry = self.history.retry.map(|d| d.saturating_sub(SECOND));
        let mut steps = vec![(Refresh, refresh), (Resumed, resume), (Tick, tick)];

        let Some(running) = self.driver.running else {
            let mut next = self.clone();
            let start = match next.driver.poll(self.now) {
                Next::Sync(_) => {
                    next.history.demand = false;
                    next.history.retry = None;
                    next.history.retry_now = false;
                    StartSync
                }
                Next::Push(_) => StartPush,
                Next::Idle | Next::WaitUntil(_) => return steps,
            };
            next.history.owe_push = false;
            steps.push((start, next));
            return steps;
        };

        let complete = |report| self.event(Event::Completed(running.job, report));
        let done = Report::default();
        if running.kind == JobKind::Push {
            steps.push((Pushed, complete(done)));
        } else {
            let mut failed = complete(done.failed(StepFailure::Pull(Failure::Transient)));
            failed.history.retry = Some(SECOND * if self.history.had_failure { 4 } else { 2 });
            failed.history.had_failure = true;
            steps.push((Transient, failed));

            let mut deferred = complete(done);
            deferred.history.held = !self.history.demand;
            deferred.history.had_failure = false;
            steps.push((Defer, deferred));

            let mut success = complete(done.pulled());
            success.history.had_failure = false;
            steps.push((Success, success));
        }
        steps
    }
}

// Canonical state labels used by the optional TLC comparison.
impl Key {
    fn label(&self) -> String {
        let alarm = self.alarm.map_or(-1, |d| d.as_secs() as i64);
        format!(
            "{:?},{},{},{},{alarm},{},{},{},{}",
            self.job,
            self.push as u8,
            self.sync as u8,
            self.refresh as u8,
            self.failed as u8,
            self.parity as u8,
            self.history.demand as u8,
            self.history.held as u8
        )
    }
}

#[test]
fn check_driver() {
    let initial = World {
        driver: Driver::new(Backoff::new(2 * SECOND, 4 * SECOND).unwrap()),
        now: Instant::now(),
        parity: false,
        history: History::default(),
    };
    let start = initial.key();
    let graph = whit_machine::explore(initial, 512, World::key, World::steps);
    graph.assert_always("NoExtraSync", |s| {
        !s.history.held || s.job != JobState::Sync
    });
    graph.assert_always("KeepExplicitRefresh", |s| !s.history.demand || s.refresh);

    let fair: &[fn(Action) -> bool] = &[
        |a| a == Tick,
        |a| matches!(a, StartPush | StartSync),
        |a| matches!(a, Pushed | Transient | Defer | Success),
    ];
    graph.assert_leads_to(
        "RefreshStarts",
        |s| s.history.demand,
        |s| !s.history.demand,
        fair,
    );
    graph.assert_leads_to(
        "RetryStarts",
        |s| s.job != JobState::Sync && (s.sync || s.alarm.is_some()),
        |s| s.job == JobState::Sync,
        fair,
    );
    graph.assert_leads_to(
        "ResumeServed",
        |s| s.history.owe_push,
        |s| !s.history.owe_push,
        fair,
    );
    graph.assert_leads_to("RecoveryPushStarts", |s| s.push, |s| !s.push, fair);
    graph.assert_always("RetryDelay", |s| s.history.retry == s.alarm);
    graph.assert_always("PollContract", |s| s.poll_ok);

    if let Some(path) = std::env::var_os("WHIT_SYNC_GRAPH") {
        let mut labels = BTreeSet::new();
        let mut edges = BTreeSet::new();
        for (from, action, to) in graph.edges() {
            labels.insert(from.label());
            edges.insert(format!("{}\t{action:?}\t{}\n", from.label(), to.label()));
        }
        assert_eq!(labels.len(), graph.len(), "ambiguous graph labels");
        let initial = format!("initial\t{}\n", start.label());
        std::fs::write(path, initial + &edges.into_iter().collect::<String>()).unwrap();
    }
}
