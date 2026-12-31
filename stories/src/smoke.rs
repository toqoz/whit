//! Drive the page in Chrome and check what the native side recorded.
use crate::{
    process::{Cancel, Env, Failure, Group, capture, lines},
    report::{Platform, Timings},
    session::{Cleanup, Trace},
};
use anyhow::{Context, Result, ensure};
use std::{
    io::{Seek, Write},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tempfile::TempDir;
use tokio::time::timeout;

/// What the browser does with the page.
#[derive(Clone, Copy)]
pub enum Check<'a> {
    /// Use every component of the sample.
    Sample,
    /// Only press the sample's pad once, and note when.
    Startup(&'a Timings),
    /// Show each of your own components.
    Project,
}

/// A temporary copy of Playwright. Nothing is added to the user's projects.
pub struct Driver {
    dir: TempDir,
    script: PathBuf,
}

impl Driver {
    pub async fn install(env: &Env, cancel: &Cancel, script: PathBuf) -> Result<Self> {
        tell!("[smoke] Preparing Playwright in a temporary directory");
        let dir = tempfile::Builder::new().prefix("whit-smoke-").tempdir()?;
        let mut command = env.command("npm");
        command
            .args([
                "install",
                "--no-save",
                "--no-audit",
                "--no-fund",
                "--ignore-scripts",
            ])
            .arg("--prefix")
            .arg(dir.path())
            .arg("playwright-core@1.57.0");
        let install = async { Ok(capture(command, Duration::from_secs(120)).await?) };
        cancel.guard(install).await.context("npm install failed")?;
        Ok(Self { dir, script })
    }

    /// Check the page. The sample has known pixels, so every one counts. Fails on the first wrong pixel.
    pub async fn drive(
        &self,
        env: &Env,
        cancel: &Cancel,
        url: &str,
        platforms: &[Platform],
        screens: Option<&Path>,
        check: Check<'_>,
    ) -> Result<()> {
        // The URL is a capability. Keep it out of the arguments.
        let mut address = tempfile::tempfile()?;
        address.write_all(url.as_bytes())?;
        address.rewind()?;
        let own = self.dir.path().join("screens");
        let mode = if let [platform] = platforms {
            platform.name()
        } else {
            "both"
        };
        let mut command = env.command("node");
        command
            .arg(&self.script)
            .arg(self.dir.path())
            .arg(screens.unwrap_or(&own))
            .args(["-", mode])
            .stdin(address)
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        let timings = match check {
            Check::Startup(timings) => Some(timings),
            _ => None,
        };
        match check {
            Check::Sample => &mut command,
            Check::Startup(_) => command.env("WHIT_STORIES_BENCHMARK", "1"),
            Check::Project => command.env("WHIT_STORIES_PROJECT", "1"),
        };
        let mut browser = Group::spawn(&mut command).context("starting Node.js")?;
        let stdout = browser.child.stdout.take().unwrap();
        let limit = Duration::from_secs(1080);
        let work = async {
            lines(stdout, |line| {
                if let Some(timings) = timings {
                    for (end, step) in [("First frame", "frame"), ("First press", "press")] {
                        if line.ends_with(end) {
                            timings.mark(step);
                        }
                    }
                }
                say!("{line}");
            })
            .await;
            browser.wait().await
        };
        let work = async {
            Ok(timeout(limit, work)
                .await
                .map_err(|_| Failure::Timeout(limit))??)
        };
        let status = cancel.guard(work).await;
        // Chrome runs in a group of its own. Let the driver close it.
        browser.stop().await;
        let status = status?;
        ensure!(status.success(), "the browser check failed ({status})");
        Ok(())
    }
}

/// Print one result and pass it on.
pub fn verdict(platform: Platform, ok: bool, label: &str) -> bool {
    tell!("[{platform}] {}  {label}", if ok { "OK" } else { "FAIL" });
    ok
}

/// A finished session alone does not establish that its device is gone.
pub fn cleaned(platform: Platform, cleanup: Option<Cleanup>) -> bool {
    let label = match cleanup {
        Some(cleanup) if cleanup.retained => "iPhone shut down",
        _ => "Temporary device removed",
    };
    verdict(platform, cleanup.is_some_and(|cleanup| cleanup.ok), label)
}

/// CI drops one UIKit redraw and one move. Both must be recovered.
pub fn ios_recovered(trace: &Trace) -> bool {
    let events: Vec<_> = trace.guest.lines().collect();
    let point = |event: &str| event.splitn(3, ',').nth(2).map(str::to_owned);
    // Require a redraw of the same point before any further touch. The
    // browser checks the actual pixels separately.
    let redrawn = events.windows(3).any(|step| {
        step[0].starts_with("S,")
            && step[1].starts_with("R,")
            && step[2].starts_with("D,")
            && point(step[0]).is_some()
            && point(step[0]) == point(step[1])
            && point(step[1]) == point(step[2])
    });
    let host: Vec<_> = trace.host.lines().collect();
    let retries = host
        .iter()
        .filter(|line| line.starts_with("Stories retry move id=8 "))
        .count();
    let retried = host.contains(&"Stories omitted move id=8") && retries == 1;
    let redrawn = verdict(Platform::Ios, redrawn, "Redraw after skipped invalidation");
    verdict(Platform::Ios, retried, "Retry missing move") && redrawn
}

/// CI recreates the Activity during a drag. The old view must cancel the
/// contact and the new view must take it over at the same point.
pub fn android_recovered(trace: &Trace) -> bool {
    let rows: Vec<Vec<_>> = trace
        .contacts
        .lines()
        .map(|row| row.split(',').collect())
        .filter(|row: &Vec<_>| row.len() >= 4)
        .collect();
    let ok = rows.windows(2).any(|step| {
        let (old, new) = (&step[0], &step[1]);
        old[1] == "C" && new[1] == "R" && old[0] == new[0] && old[2..4] == new[2..4]
    });
    verdict(
        Platform::Android,
        ok,
        "Drag continues after Activity recreation",
    )
}

/// Evidence for a person, when an iOS check has failed.
pub fn show_ios(trace: &Trace) {
    let recovery = [
        "Stories redraw ",
        "Stories retry move ",
        "Stories omitted move ",
        "Stories release ",
    ];
    for line in trace
        .host
        .lines()
        .filter(|line| recovery.iter().any(|start| line.starts_with(start)))
    {
        say!("[ios] {line}");
    }
    say!("[ios] UIKit events (B/M/E/C = touch, R = redraw request, D = draw,");
    say!("[ios]   T/U = press/release in any view,");
    say!("[ios]   Q = story request, V = component added, P = its commit is done):");
    let events: Vec<_> = trace.guest.lines().collect();
    for event in &events[events.len().saturating_sub(16)..] {
        say!("[ios] {event}");
    }
}

#[cfg(test)]
mod tests;
