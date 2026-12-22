"""Run the Driver model against deliberate source changes in a temporary checkout."""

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
        ("CombinedEvents", "if failure != Some(Failure::Outage) {", "if failure.is_none() {"),
    ],
    # The real Runner and outbox under the Driver. A fault names its file.
    f"{MODEL}::runner::deliveries_with_the_real_runner": [
        ("NotBefore", "            Decision::Retry => batch.back_off(pending.queue.name, id),",
         "            Decision::Retry => {}", "sync/src/lib.rs"),
        ("RetryForgotten", "            for id in std::mem::take(&mut self.unseen) {\n"
         "                self.batch.forget(id);\n            }",
         "            self.unseen.clear();", "sync/src/lib.rs"),
    ],
    f"{MODEL}::scenarios::completion_identity": [
        ("CompletionIdentity", "self.running.filter(|r| r.job == job)", "self.running"),
    ],
}


def check(root, test, expected=None):
    result = subprocess.run(
        ["cargo", "test", "--locked", "-p", "whit-sync", "--lib", test, "--", "--exact"],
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
        for test in SUITES:
            check(work, test)
        for test, faults in SUITES.items():
            for prop, old, new, *file in faults:
                source = work / (file[0] if file else "sync/src/driver.rs")
                original = source.read_text()
                if original.count(old) != 1:
                    raise SystemExit(f"Update mutation for {prop}: expected exactly one {old!r}")
                print(f"{prop}: {old!r} -> {new!r}", flush=True)
                source.write_text(original.replace(old, new))
                try:
                    check(work, test, prop)
                finally:
                    source.write_text(original)


if __name__ == "__main__":
    main()
