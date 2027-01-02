"""Run the exhaustive models against deliberate source changes in a temporary checkout."""

import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]
MODEL = "driver::model"
CHOOSE = "if self.refresh || self.sync || sync_retry.is_due(now) {"
TAKE = "self.sync_retry.alarm.take();"
UNSETTLED = "            self.back_off(queue, id);"
WAIT = "return due.map_or(Next::Idle, Next::WaitUntil);"

# The model must report the expected violation. A compiler error, a missing
# test or an unrelated assertion must never count as a detected fault.
REFRESH = [
    ("NoExtraSync", TAKE, "self.sync_retry.alarm.take_due(now);"),
    ("RetryStarts", CHOOSE, "if self.refresh || self.sync {"),
    ("RefreshStarts", CHOOSE, "if self.sync || sync_retry.is_due(now) {"),
    ("KeepExplicitRefresh", "if report.pulled || failure.is_none() {",
     "if report.pulled || failure.is_none() { if !report.pulled { self.refresh = false; }"),
    ("RetryDelay", TAKE, TAKE + " self.sync_retry.failures = Failures::default();"),
    ("ResumeServed", "self.connection += 1;\n                self.push = true;",
     "self.connection += 1;"),
    ("PollContract", WAIT, "return due.map_or(Next::Idle, |t| Next::WaitUntil(t + Duration::from_secs(1)));"),
    ("PollContract", WAIT, "self.sync_retry.alarm.take(); " + WAIT),
    ("PollContract", "JobKind::Sync => Next::Sync(job)", "JobKind::Sync => Next::Sync(Job(0))"),
]

# Faults in the Runner and in the scan of the outbox.
RUNNER = [
    ("NotBefore", "            Decision::Retry => self.back_off(queue, id),",
     "            Decision::Retry => {}", "sync/src/lib.rs"),
    ("NotBefore", UNSETTLED, "            let _ = (queue, id);", "sync/src/lib.rs"),
    ("IdleWithWork", UNSETTLED, UNSETTLED + " self.take_alarm(id);", "sync/src/lib.rs"),
    ("RetryForgotten", "        for id in std::mem::take(&mut self.unseen) {\n"
     "            batch.forget(id);\n        }",
     "        self.unseen.clear();", "sync/src/scan.rs"),
]

SUITES = {
    f"{MODEL}::check_driver": REFRESH,
    f"{MODEL}::scenarios::push_scheduling": [
        ("PushScheduling", "Event::Scheduled | Event::Wake => self.push = true,",
         "Event::Scheduled => self.push = true, Event::Wake => {},"),
        ("PushScheduling", "push_failed.map_or(at, |push| at.max(push))", "at"),
        ("PushScheduling", ".filter(|_| self.push_failed)", ""),
        ("PushScheduling", "_ if report.push.exhausted && !report.push.progressed => {",
         "_ if report.push.exhausted && !report.push.progressed && failure.is_none() => {"),
    ],
    f"{MODEL}::scenarios::outage_recovery": [
        ("OutageRecovery", "if running.connection == self.connection {", "if true {"),
    ],
    f"{MODEL}::scenarios::authorization": [
        ("Authorization", "self.unauthorized |= running.credentials == self.credentials;",
         "self.unauthorized = true;"),
    ],
    f"{MODEL}::scenarios::combined_events": [
        ("CombinedEvents", "self.push = true;\n                self.push_retry.reset();",
         "self.push = true;"),
        ("CombinedEvents", "if !matches!(failure, Some(Failure::Outage | Failure::Interrupted)) {",
         "if failure.is_none() {"),
        ("CombinedEvents", "Some(Failure::Outage | Failure::Interrupted)", "Some(Failure::Outage)"),
    ],
    # The real Runner and outbox under the Driver. A fault names its file.
    f"{MODEL}::runner::deliveries_with_the_real_runner": RUNNER,
    # The same faults must show when the store is awaited.
    f"{MODEL}::runner::deliveries_with_the_real_runner_in_an_awaited_store": RUNNER,
    f"{MODEL}::scenarios::completion_identity": [
        ("CompletionIdentity", "self.running.filter(|r| r.job == job)", "self.running"),
    ],
}

# The Query Store under writes, key switches, discards, prefetch and pauses.
STORE = "query/rust/whit-query/src/lib.rs"
PENDING = "            e.stale && e.running.is_none()\n"
REFRESH_DUE = "let refresh = !e.stale || e.data.is_some() || e.running.is_some();"
DEBOUNCE = "let due = if cached || entry.running.is_some() || entry.error.is_some() {"
QUERY = {
    "model::prefetch_and_discard": [
        ("DiscardFence", "let sample = job.generation >= e.barrier\n            &&", "let sample ="),
        ("DiscardFence", "        for w in self.watches.values_mut() {\n            w.previous = None;\n        }\n",
         ""),
        ("IdleIsCurrent", "            e.stale = true;\n            for w in", "            for w in"),
        ("Notified", "        for w in self.watches.values_mut().filter(|w| w.key == key) {\n"
         "            w.dirty = true;\n        }\n        Some(Job {", "        Some(Job {"),
        ("CacheBound", "        if idle.len() > self.idle_limit {", "        if false {"),
        ("SwitchDebounce", DEBOUNCE, "let due = if true {"),
        ("DebounceKept", REFRESH_DUE, "let refresh = true;"),
        ("CurrentCompletion", "            e.generation += 1;\n",
         "            if e.running.is_none() { e.generation += 1; }\n"),
        ("OneReadPerKey", PENDING, "            e.stale\n"),
    ],
    "model::pause_and_failures": [
        ("ReadShown", "        if current || sample {\n", "        if current {\n"),
        ("DiscardFence", "            e.error = None;\n            e.panicked = false;\n        }",
         "            e.panicked = false;\n        }"),
        ("DiscardFence", "            e.error = None;\n            e.panicked = false;\n        }",
         "            e.error = None;\n        }"),
        ("CurrentCompletion", "let current = e.generation == job.generation && !cancelled_error;",
         "let current = e.generation == job.generation;"),
        ("PausedIsQuiet", "    pub fn next_deadline(&self) -> Option<Instant> {\n        if self.paused {",
         "    pub fn next_deadline(&self) -> Option<Instant> {\n        if false {"),
        ("ObserverSettles", PENDING, "            e.stale && e.running.is_none() && e.error.is_none()\n"),
        ("IdleIsCurrent", "        if current || sample {\n            e.stale = !current;",
         "        if current || sample || result.as_ref().is_some_and(Result::is_err) {\n"
         "            e.stale = false;"),
    ],
    "model::switch_after_failure": [
        ("PreviousOptIn", "let previous = if options.keep_previous {", "let previous = if true {"),
        ("SwitchDebounce", DEBOUNCE, "let due = if cached || entry.running.is_some() {"),
        ("RefreshImmediate", REFRESH_DUE, "let refresh = !e.stale || e.data.is_some();"),
        ("IdleIsCurrent", "        self.cancel_if_unobserved(&old.key);\n        self.prune();\n        true",
         "        self.cancel_if_unobserved(&old.key);\n        self.prune();\n"
         "        if let Some(e) = self.entries.get_mut(&old.key) { e.stale = false; }\n        true"),
    ],
}
SUITES.update({("whit-query", test): [(*f, STORE) for f in faults] for test, faults in QUERY.items()})

# The Pager's scrolling, refresh and re-seeking over the same Store.
PAGER = "query/rust/whit-query/src/paging.rs"
PAGING = {
    "paging::model::scrolls_and_edits": [
        ("ShownKeepsAnchor", "if misses(window, target, self.cursor) && *target != key.anchor {", "if false {"),
        ("ShownKeepsAnchor", "            if job.generation >= entry.barrier {",
         "            if entry.data.is_some() && entry.generation == job.generation {"),
        ("ShownKeepsAnchor", "            if job.generation >= entry.barrier {",
         "            if entry.generation == job.generation {"),
        ("ShownKeepsAnchor", "            if cached.is_some_and(", "            if false && cached.is_some_and("),
        ("AnchorRestored", "            Some((self.cursor)(&window.items[range.start]))\n",
         "            Some((self.cursor)(&window.items[range.start + range.len() / 2]))\n"),
        ("EdgeShifts", "window.has_after && len - range.end <= self.margin;",
         "window.has_after && len - range.end < self.margin;"),
        ("AnchorRestored", "        if entry.data.is_none() {\n            if at_edge",
         "        if false {\n            if at_edge"),
        ("ReadShown", "misses(window, target, self.cursor) && *target != key.anchor {", "*target != key.anchor {"),
        ("PositionOnlyWhenSettled", "            || snapshot.phase != crate::Phase::Idle\n", "\n"),
        ("KeepsDisplay", "entry.data.clone().or_else(|| w.previous.clone());", "entry.data.clone();"),
        ("ShiftSeeksRow", "                key.anchor = position.anchor.clone();", "                key.anchor = None;"),
    ],
    "paging::model::filters_and_faults": [
        ("ShownKeepsAnchor", "            if window.anchor_index != expected\n"
         "                || (job.key().anchor.is_none() && window.has_before)", "            if false"),
        ("AnchorRestored", "        position.filter = filter.clone();\n        position.anchor = None;",
         "        position.filter = filter.clone();"),
    ],
}
SUITES.update({("whit-query", test): [(*f, PAGER) for f in faults] for test, faults in PAGING.items()})

# The ForwardPager's chains of continuation tokens over the same Store.
FORWARD = {
    "forward::model::scrolls_and_edits": [
        ("Ordered", "            chain.pending = true;\n            chain.restart = true;\n            let mut request",
         "            chain.pending = true;\n            let mut request"),
        ("IdleIsCurrent", "            || (entry.stale && !provisional)\n", ""),
        ("Ordered", "        request.anchor = chain.pages.back().unwrap().next.clone();",
         "        request.anchor = chain.pages.front().unwrap().next.clone();"),
        ("Retention", "        if chain.pages.len() > self.retention {", "        if false {"),
        ("IdleIsCurrent", "                let chain = self.chains.get_mut(&id).unwrap();\n"
         "                chain.pending = true;\n                chain.restart = true;\n", "\n"),
    ],
    "forward::model::filters_discards_and_faults": [
        ("HeadIsShown", "} else if (sample && self.chains[&id].restart)", "} else if false"),
        ("MalformedKeepsWindow",
         "            if page.next.is_some() && (page.items.is_empty() || page.next == key.anchor) {",
         "            if false {"),
        ("Ordered", "            if page.items.len() > self.limit.get() {", "            if false {"),
        ("DiscardClears", "        for chain in self.chains.values_mut() {\n            *chain = Chain::empty();\n        }\n",
         ""),
    ],
}
SUITES.update({("whit-query", test): [(*f, "query/rust/whit-query/src/forward.rs") for f in faults]
               for test, faults in FORWARD.items()})
# A read begun before a discard must stay fenced in the Store under the ForwardPager too.
SUITES[("whit-query", "forward::model::filters_discards_and_faults")].append(
    ("DiscardFence", "let sample = job.generation >= e.barrier\n", "let sample = true\n",
     "query/rust/whit-query/src/lib.rs"))

# Shared read slots: a waiter that runs or loses priority wakes the others.
SUITES[("whit-query", "scheduler::model::admission")] = [
    (*f, "query/rust/whit-query/src/scheduler.rs") for f in [
        ("NoMissedWake", "admitted || before < index", "before < index"),
        ("NoMissedWake", "admitted || before < index", "admitted"),
        ("Counts", "self.running < limit &&", "self.running <= limit &&"),
    ]
]

# The Canvas Presenter: frames offered, replies, reconfiguration and a pointer.
DELIVERY = "canvas/src/delivery.rs"
PRESENTER = "canvas/src/presenter.rs"
REQUEST = "if self.pending.is_some() || self.shown.as_ref().is_some_and(|s| s.key == *key) {"
SUITES[("whit-canvas", "model::delivery_and_capture")] = [
    ("OneCandidate", REQUEST, "if self.shown.as_ref().is_some_and(|s| s.key == *key) {", DELIVERY),
    ("UnchangedSkips", REQUEST, "if self.pending.is_some() {", DELIVERY),
    ("CorrectionImmediate", "            self.model.cancel();\n        }\n        self.offer()",
     "            self.model.cancel();\n        }\n        None", PRESENTER),
    ("LateIgnored", ".is_none_or(|s| s.revision() != revision)", ".is_none()", DELIVERY),
    ("SameConfigIgnored", "if self.scope == scope && self.viewport == viewport {", "if false {", DELIVERY),
    # A late reply is ignored the same way, but the repeated configuration comes first.
    ("SameConfigIgnored", "Effect::Ignore => return None,",
     "Effect::Ignore => { self.model.cancel(); return None; }", PRESENTER),
    ("AdoptedIsHit", "self.shown.as_ref().filter(|s| s.revision == revision)", "None", DELIVERY),
    ("StaleNotHit", "self.pending = self.pending.map(|s| Pending::Invalidated(s.revision()));", "",
     DELIVERY),
    # Input still finds the frame that the adopted one replaced.
    ("StaleNotHit", "self.shown.as_ref().filter(|s| s.revision == revision)",
     "self.shown.as_ref().filter(|s| s.revision >= revision)", DELIVERY),
    ("CaptureLifetime", "Effect::Stop => return self.stop(),", "Effect::Stop => return self.offer(),",
     PRESENTER),
    ("CaptureLifetime", "self.pointer = None;\n        self.model.stop();", "self.model.stop();", PRESENTER),
    ("CaptureLifetime", "if self.pointer.is_some() {\n            return None;",
     "if false {\n            return None;", PRESENTER),
    ("CaptureLifetime", "is_some_and(|p| p.down == rev || p.drag == Some(rev))",
     "is_some_and(|p| p.drag == Some(rev))", PRESENTER),
    ("CaptureLifetime", "s.slots.iter().any(|(id, _)| *id == p.slot))\n            }),",
     "true)\n            }),", PRESENTER),
    ("CaptureLifetime", "if self.pointer.as_ref()?.capture.operation != operation {", "if false {", PRESENTER),
    ("CaptureLifetime", "self.end(operation)?;\n        self.model.cancel();", "self.end(operation)?;",
     PRESENTER),
    ("CorrectionImmediate", "self.model.stop();\n        self.offer()", "self.model.stop();\n        None",
     PRESENTER),
    ("FrameIsCurrent", "scene.frame(self.scope(), revision)", "scene.frame(0, revision)", PRESENTER),
]


def check(root, suite, expected=None):
    package, test = suite if isinstance(suite, tuple) else ("whit-sync", suite)
    result = subprocess.run(
        ["cargo", "test", "--locked", "-p", package, "--lib", test, "--", "--exact"],
        cwd=root, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
        env={**os.environ, "CARGO_TARGET_DIR": str(root / "target"), "CARGO_TERM_COLOR": "never"},
    )
    lines = result.stdout.splitlines()
    if expected is None:
        ok = result.returncode == 0 and f"test {test} ... ok" in lines
    else:
        # Match the actual panic message, not a warning or a log line that
        # happens to mention the property. Allow Rust's optional thread ID.
        panic = (rf"^thread '{re.escape(test)}'(?: \(\d+\))? panicked at [^\n]+:\n"
                 rf"{re.escape(expected)} failed(?: after |: trigger after )")
        ok = (result.returncode == 101 and f"test {test} ... FAILED" in lines
              and re.search(panic, result.stdout, re.MULTILINE))
    if not ok:
        raise SystemExit(result.stdout + f"\nExpected {expected or 'a clean run'}")
    print(expected or f"{test} baseline passed", flush=True)


def main():
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp).resolve()
        files = subprocess.check_output(["git", "ls-files", "-z"], cwd=ROOT)
        for name in files.split(b"\0")[:-1]:
            rel = Path(os.fsdecode(name))
            (work / rel).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / rel, work / rel, follow_symlinks=False)
        for suite in SUITES:
            check(work, suite)
        for suite, faults in SUITES.items():
            for prop, old, new, *file in faults:
                source = work / (file[0] if file else "sync/src/driver.rs")
                original = source.read_text()
                if original.count(old) != 1:
                    raise SystemExit(f"Update mutation for {prop}: expected exactly one {old!r}")
                print(f"{prop}: {old!r} -> {new!r}", flush=True)
                source.write_text(original.replace(old, new))
                try:
                    check(work, suite, prop)
                finally:
                    source.write_text(original)


if __name__ == "__main__":
    main()
