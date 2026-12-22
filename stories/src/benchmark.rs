//! Measure what a person waits for: the time to the first press.
use crate::{
    App, android, ios,
    report::{Platform, Timings},
    smoke::Driver,
};
use anyhow::Result;
use std::sync::Arc;

/// Start one platform several times. The first iPhone is new. Later starts
/// reuse it and its app, as they do outside a benchmark.
pub async fn compare(app: &App, driver: &Driver, platform: Platform) -> Result<bool> {
    let mut app = app.clone();
    let cache = tempfile::Builder::new().prefix("whit-startup-").tempdir()?;
    if platform == Platform::Ios {
        // Only this comparison knows the phone. It is deleted below.
        app.env
            .set("WHIT_STORIES_IOS_CACHE", cache.path().canonicalize()?);
        app.temporary = false;
    } else {
        // Build outside the timed part.
        android::apk::prepare(&app.env, &app.cancel, &app.sources.join("android")).await?;
    }
    let result = trials(&app, driver, platform).await;
    if platform == Platform::Ios {
        ios::phone::Saved::open(&app.env)?.clean(&app.env).await?;
        println!("[ios] OK  Removed benchmark iPhone");
    }
    result
}

async fn trials(app: &App, driver: &Driver, platform: Platform) -> Result<bool> {
    let trials: &[&str] = match platform {
        Platform::Ios => &["install", "reuse", "reuse", "reuse"],
        Platform::Android => &["start", "start", "start"],
    };
    let mut presses = vec![];
    for (i, trial) in trials.iter().enumerate() {
        let label = format!("{platform}-{}-{trial}", i + 1);
        println!("[startup] Starting {label}");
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
        println!(
            "[startup] {}",
            serde_json::json!({ "trial": label, "seconds": seconds, "ok": ok })
        );
        if !ok {
            return Ok(false);
        }
        presses.extend(time("press").filter(|_| i > 0 || platform == Platform::Android));
    }
    let mean = presses.iter().sum::<f64>() / presses.len() as f64;
    println!(
        "[startup] {platform} mean first press ({} runs): {mean:.2}s",
        presses.len()
    );
    Ok(true)
}
