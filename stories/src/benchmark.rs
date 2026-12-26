//! Measure what a person waits for: the time to the first press.
use crate::{
    App, android, ios,
    process::Env,
    report::{Platform, Timings},
    smoke::Driver,
};
use anyhow::Result;
use std::{collections::BTreeMap, iter, sync::Arc};

/// Start one platform several times, `runs` or the default. The first iPhone
/// is new. Later starts reuse it and its app, as they do outside a benchmark.
/// A failed start does not end the comparison, so that a run under load can
/// count how starts fail.
pub async fn compare(
    app: &App,
    driver: &Driver,
    platform: Platform,
    runs: Option<u32>,
) -> Result<bool> {
    let mut app = app.clone();
    let cache = tempfile::Builder::new().prefix("whit-startup-").tempdir()?;
    if platform == Platform::Ios {
        // Only this comparison knows the phone. It is deleted below.
        app.env
            .set("WHIT_STORIES_IOS_CACHE", cache.path().canonicalize()?);
        app.temporary = false;
    } else {
        // Build outside the timed part.
        android::apk::prepare(&app.env, &app.cancel, &app.sources).await?;
    }
    let result = trials(&app, driver, platform, runs).await;
    if platform == Platform::Ios {
        if let Err(error) = remove(&app.env).await {
            // The record names the iPhone, so it must outlive this run.
            let kept = cache.keep();
            return Err(error.context(format!(
                "could not remove the benchmark iPhone. Shut it down in Simulator, then run: \
                 WHIT_STORIES_IOS_CACHE='{}' whit stories clean",
                kept.display()
            )));
        }
        tell!("[ios] OK  Removed benchmark iPhone");
    }
    result
}

async fn remove(env: &Env) -> Result<()> {
    ios::phone::Saved::open(env).await?.clean(env).await
}

async fn trials(app: &App, driver: &Driver, platform: Platform, runs: Option<u32>) -> Result<bool> {
    let trials: Vec<&str> = match platform {
        Platform::Ios => {
            let reuses = runs.map_or(3, |runs| runs as usize - 1);
            iter::once("install")
                .chain(iter::repeat_n("reuse", reuses))
                .collect()
        }
        Platform::Android => vec!["start"; runs.map_or(3, |runs| runs as usize)],
    };
    let mut presses = vec![];
    let mut failures = BTreeMap::<&str, usize>::new();
    let mut started = 0;
    for (i, trial) in trials.iter().enumerate() {
        started += 1;
        let label = format!("{platform}-{}-{trial}", i + 1);
        tell!("[startup] Starting {label}");
        let mut app = app.clone();
        if let Some(screens) = &mut app.screens {
            screens.push(&label);
        }
        let timings = Arc::new(Timings::start());
        let passed = app
            .show(&[platform], Some(driver), Some(Arc::clone(&timings)))
            .await?;
        let times = timings.take();
        let time = |step| {
            times
                .iter()
                .find(|(name, _)| *name == step)
                .map(|(_, time)| *time)
        };
        // Never report a time for something other than its label says.
        let expected = if *trial == "reuse" {
            "reused"
        } else {
            "installed"
        };
        let complete = time("ready").is_some()
            && time("frame").is_some()
            && (platform == Platform::Android || time(expected).is_some());
        let ok = passed && complete && time("press").is_some();
        let seconds: serde_json::Map<_, _> = times
            .iter()
            .map(|(name, time)| ((*name).to_owned(), (*time).into()))
            .collect();
        let mut line = serde_json::json!({ "trial": label, "seconds": seconds, "ok": ok });
        if !ok {
            let failure = failure(|step| times.iter().any(|(name, _)| *name == step));
            line["failure"] = failure.into();
            *failures.entry(failure).or_default() += 1;
        }
        tell!("[startup] {line}");
        if ok {
            presses.extend(time("press").filter(|_| i > 0 || platform == Platform::Android));
        } else if *trial == "install" {
            // Without an installed app, no later launch is a reuse.
            break;
        }
    }
    let passed = started - failures.values().sum::<usize>();
    tell!(
        "[startup] {}",
        serde_json::json!({
            "platform": platform.name(),
            "runs": started,
            "passed": passed,
            "failures": failures,
        })
    );
    if !presses.is_empty() {
        let mean = presses.iter().sum::<f64>() / presses.len() as f64;
        tell!(
            "[startup] {platform} mean first press ({} runs): {mean:.2}s",
            presses.len()
        );
    }
    Ok(failures.is_empty())
}

/// How a start failed, from the steps that the launcher marked. Only apksim
/// marks these so far.
fn failure(marked: impl Fn(&str) -> bool) -> &'static str {
    ["anr", "exited", "lsof_timeout", "lsof_failed"]
        .into_iter()
        .find(|step| marked(step))
        .unwrap_or("other")
}

#[cfg(test)]
mod tests {
    use super::failure;

    #[test]
    fn names_how_a_start_failed() {
        for (marks, expected) in [
            (&["boot_start", "warmup", "anr"][..], "anr"),
            (&["boot_start", "exited"], "exited"),
            (&["boot_start", "bounds", "lsof_timeout"], "lsof_timeout"),
            (&["boot_start", "bounds", "lsof", "frame"], "other"),
        ] {
            assert_eq!(failure(|step| marks.contains(&step)), expected);
        }
    }
}
