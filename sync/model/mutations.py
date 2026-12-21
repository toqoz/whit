"""Run the Driver model against deliberate source changes in a temporary checkout."""

import os
from pathlib import Path
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]
TEST = "driver::model::check_driver"
CHOOSE = "if self.refresh || self.sync || self.sync_retry.alarm.is_due(now) {"
TAKE = "self.sync_retry.alarm.take();"
WAIT = "return due.map_or(Next::Idle, Next::WaitUntil);"

# The model must report the expected violation. A compiler error, a missing
# test or an unrelated assertion must never count as a detected fault.
FAULTS = [
    ("NoExtraSync", TAKE, "self.sync_retry.alarm.take_due(now);"),
    ("RetryStarts", CHOOSE, "if self.refresh || self.sync {"),
    ("RefreshStarts", CHOOSE, "if self.sync || self.sync_retry.alarm.is_due(now) {"),
    ("KeepExplicitRefresh", "if report.pulled || failure.is_none() {",
     "if report.pulled || failure.is_none() { if !report.pulled { self.refresh = false; }"),
    ("RetryDelay", TAKE, TAKE + " self.sync_retry.failures = Failures::default();"),
    ("ResumeServed", "self.connection += 1;\n                self.push = true;",
     "self.connection += 1;"),
    ("PollContract", WAIT, "return due.map_or(Next::Idle, |t| Next::WaitUntil(t + Duration::from_secs(1)));"),
    ("PollContract", WAIT, "self.sync_retry.alarm.take(); " + WAIT),
    ("PollContract", "JobKind::Sync => Next::Sync(job)", "JobKind::Sync => Next::Sync(Job(0))"),
]


def check(root, expected=None):
    result = subprocess.run(
        ["cargo", "test", "--locked", "-p", "whit-sync", "--lib", TEST, "--", "--exact"],
        cwd=root, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
        env={**os.environ, "CARGO_TARGET_DIR": str(root / "target"), "CARGO_TERM_COLOR": "never"},
    )
    if expected is None:
        ok = result.returncode == 0 and "1 passed" in result.stdout
    else:
        ok = (result.returncode == 101 and f"{TEST} ... FAILED" in result.stdout
              and f"{expected} failed" in result.stdout)
    if not ok:
        raise SystemExit(result.stdout + f"\nExpected {expected or 'a clean run'}")
    print(expected or "baseline passed", flush=True)


def main():
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp).resolve()
        files = subprocess.check_output(["git", "ls-files", "-z"], cwd=ROOT)
        for name in files.split(b"\0")[:-1]:
            rel = Path(os.fsdecode(name))
            (work / rel).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / rel, work / rel, follow_symlinks=False)
        driver = work / "sync/src/driver.rs"
        original = driver.read_text()
        check(work)
        for prop, old, new in FAULTS:
            if original.count(old) != 1:
                raise SystemExit(f"Update mutation for {prop}: expected exactly one {old!r}")
            driver.write_text(original.replace(old, new))
            check(work, prop)


if __name__ == "__main__":
    main()
