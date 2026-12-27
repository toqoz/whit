//! Show native iOS and Android components side by side in a local browser page.
#[macro_use]
mod report;

mod android;
mod assets;
mod benchmark;
mod bridge;
mod definitions;
mod doctor;
mod generate;
mod ios;
mod process;
mod project;
mod session;
mod smoke;
mod stage;
#[cfg(test)]
mod testing;
mod viewer;

use anyhow::{Result, ensure};
use process::{Cancel, Env, cancellation};
use project::{Project, Sources};
use report::{Platform, Reporter, Timings};
use session::{Ending, Session};
use smoke::{Check, Driver};
use std::{
    path::PathBuf,
    process::ExitCode,
    sync::{Arc, OnceLock},
};
use tokio::signal::unix::{SignalKind, signal};
use viewer::Viewer;

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
enum Action {
    /// Check prerequisites.
    Doctor,
    /// Remove the stopped Stories iPhone.
    Clean,
}

#[derive(clap::Args, Debug)]
pub struct Options {
    #[arg(value_enum)]
    action: Option<Action>,
    /// Show one platform.
    #[arg(long, value_name = "PLATFORM")]
    only: Option<Platform>,
    /// Create and delete a temporary iPhone.
    #[arg(long)]
    fresh: bool,
    /// Use an Android Virtual Device instead of apksim.
    #[arg(long)]
    emulator: bool,
    /// Use Android CLI apksim (default).
    #[arg(long, conflicts_with = "emulator")]
    apksim: bool,
    /// Also start each platform, drive the page in Chrome and verify cleanup.
    #[arg(long)]
    smoke: bool,
    /// Measure startup with --smoke, one platform at a time.
    #[arg(long)]
    benchmark: bool,
    /// Start each platform this many times in a benchmark.
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..))]
    runs: Option<u32>,
}

impl Options {
    fn check(&self) -> Result<(), &'static str> {
        let android = self.apksim || self.emulator;
        if self.action == Some(Action::Clean) {
            let other =
                self.smoke || self.benchmark || android || self.fresh || self.runs.is_some();
            if other || self.only == Some(Platform::Android) {
                return Err("clean only accepts --only ios");
            }
            return Ok(());
        }
        let checks = self.action == Some(Action::Doctor);
        if self.fresh
            && (self.only == Some(Platform::Android) || self.benchmark || checks && !self.smoke)
        {
            return Err("--fresh requires an iOS viewer or smoke run outside a benchmark");
        }
        if android && self.only == Some(Platform::Ios) {
            return Err("Android runtime flags require Android");
        }
        if self.smoke && !checks {
            return Err("--smoke requires doctor");
        }
        if self.benchmark && !self.smoke {
            return Err("--benchmark requires doctor --smoke");
        }
        if self.runs.is_some() && !self.benchmark {
            return Err("--runs requires --benchmark");
        }
        Ok(())
    }
}

/// What runs the Android app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Android {
    Apksim,
    Emulator,
}

#[derive(Clone)]
struct App {
    env: Env,
    sources: Sources,
    screens: Option<PathBuf>,
    cancel: Cancel,
    android: Android,
    /// Use an iPhone that lives only for one run.
    temporary: bool,
}

pub fn run(options: &Options) -> Result<ExitCode> {
    if let Err(message) = options.check() {
        clap::Error::raw(
            clap::error::ErrorKind::ArgumentConflict,
            format!("{message}\n"),
        )
        .exit();
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let env = Env::current();
    let result = runtime.block_on(interruptible(async |cancel| {
        start(env, options, cancel).await
    }));
    // A closed browser tab can leave a request open.
    runtime.shutdown_background();
    result
}

/// Turn the first signal into an orderly stop. Ignore the ones after it, so
/// that nothing interrupts the cleanup.
async fn interruptible(work: impl AsyncFnOnce(Cancel) -> Result<bool>) -> Result<ExitCode> {
    let (canceller, cancel) = cancellation();
    let received = Arc::new(OnceLock::new());
    for (kind, number) in [
        (SignalKind::interrupt(), 2),
        (SignalKind::terminate(), 15),
        (SignalKind::hangup(), 1),
    ] {
        let mut signals = signal(kind)?;
        let (canceller, received) = (canceller.clone(), Arc::clone(&received));
        tokio::spawn(async move {
            while signals.recv().await.is_some() {
                let _ = received.set(number);
                canceller.cancel();
            }
        });
    }
    let result = work(cancel).await;
    if let Some(number) = received.get() {
        return Ok(ExitCode::from(128 + number));
    }
    Ok(if result? {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

async fn start(mut env: Env, options: &Options, cancel: Cancel) -> Result<bool> {
    if options.action == Some(Action::Clean) {
        ios::phone::Saved::open(&env).await?.clean(&env).await?;
        return Ok(true);
    }
    let project = Project::find(&std::env::current_dir()?)?.map(Arc::new);
    let mut requested = Platform::ALL.to_vec();
    if let Some(project) = &project {
        say!("Using {}", project.file.display());
        // The times would depend on your app, and it has no pad to press.
        ensure!(
            !options.benchmark,
            "--benchmark measures the sample. Run it outside your app"
        );
        requested = project.platforms();
    }
    if let Some(only) = options.only {
        ensure!(requested.contains(&only), "stories.toml has no `{only}`");
        requested = vec![only];
    }
    // The checks also try another stage with the samples.
    let stage = match &project {
        Some(project) => project.stage,
        None => env
            .get("WHIT_TEST_STAGE")
            .map(stage::Stage::parse)
            .transpose()?
            .unwrap_or_default(),
    };
    let mut sources = Sources {
        dir: assets::unpack(&env)?,
        project,
        stories: Arc::new([]),
        stage,
    };
    let android = if options.emulator {
        Android::Emulator
    } else {
        Android::Apksim
    };
    let checks = options.action == Some(Action::Doctor);
    let ready = cancel
        .guard(async {
            Ok(doctor::diagnose(
                &mut env,
                &sources,
                &requested,
                android,
                checks,
                options.smoke,
            )
            .await)
        })
        .await?;
    let complete = ready == requested;
    if ready.is_empty() || checks && !options.smoke {
        return Ok(complete);
    }
    if let Some(project) = &sources.project {
        sources.stories = definitions::load(&env, &cancel, project).await?.into();
    }
    let app = App {
        screens: env.path("WHIT_STORIES_SCREENS"),
        // A smoke test instruments the app. Keep the one on the saved iPhone
        // unless the caller asks for a separate iPhone to reuse.
        temporary: options.fresh || options.smoke && env.path("WHIT_STORIES_IOS_CACHE").is_none(),
        env,
        sources,
        cancel,
        android,
    };
    if !options.smoke {
        app.show(&ready, None, None).await?;
        // A viewer ends on its own only when it has lost every platform.
        return Ok(false);
    }
    let script = app.sources.dir.join("smoke.mjs");
    let driver = Driver::install(&app.env, &app.cancel, script).await?;
    let mut ok = complete;
    if options.benchmark {
        for platform in ready {
            ok &= benchmark::compare(&app, &driver, platform, options.runs).await?;
        }
    } else {
        ok &= app.show(&ready, Some(&driver), None).await?;
    }
    tell!("[smoke] {}", if ok { "OK" } else { "FAIL" });
    Ok(ok)
}

impl App {
    /// Serve the page and show these platforms until they all end, or until
    /// the driver has checked them. True if every check passed.
    async fn show(
        &self,
        platforms: &[Platform],
        driver: Option<&Driver>,
        timings: Option<Arc<Timings>>,
    ) -> Result<bool> {
        let mut started = platforms.to_vec();
        let logs = Platform::ALL.map(|name| Reporter::new(name, driver.is_some(), timings.clone()));
        if driver.is_some() && started.contains(&Platform::Android) {
            // Do not let a build slow down the checks of the other platform.
            let built = android::apk::prepare(&self.env, &self.cancel, &self.sources);
            if let Err(error) = built.await {
                if self.cancel.is_cancelled() {
                    return Ok(false);
                }
                logs[Platform::Android as usize].failed(&error);
                started.retain(|name| *name != Platform::Android);
            }
        }
        let serving = Viewer::serve(&started, self.sources.stage).await?;
        let viewer = &*serving.viewer;
        // The driver stops the devices once it is done. So does a signal.
        let (canceller, cancel) = cancellation();
        let sessions = logs.each_ref().map(|log| Session {
            env: &self.env,
            sources: &self.sources,
            cancel: &cancel,
            log,
            viewer,
            smoke: driver.is_some(),
        });
        let device = async |platform: Platform| -> Option<Ending> {
            if !started.contains(&platform) {
                return None;
            }
            let session = &sessions[platform as usize];
            let ending = match platform {
                Platform::Ios => ios::run(session, self.temporary).await,
                Platform::Android => android::run(session, self.android, driver.is_some()).await,
            };
            viewer.unavailable(platform);
            if let Err(error) = &ending.result
                && !ending.cancelled()
            {
                session.log.failed(error);
            }
            if ending.cleanup.is_some_and(|cleanup| !cleanup.ok) {
                session
                    .log
                    .note("Could not confirm that everything was removed");
            }
            Some(ending)
        };
        let browser = async {
            let Some(driver) = driver else {
                tell!("{}", viewer.url());
                return true;
            };
            let url = viewer.url();
            let screens = self.screens.as_deref();
            let result = driver
                .drive(
                    &self.env,
                    &cancel,
                    &url,
                    platforms,
                    screens,
                    match &timings {
                        Some(timings) => Check::Startup(timings),
                        None if self.sources.project.is_some() => Check::Project,
                        None => Check::Sample,
                    },
                )
                .await;
            if let Err(error) = &result
                && !error.is::<process::Cancelled>()
            {
                say!("[smoke] {error:#}");
            }
            // A preview that was lost on the way has not passed.
            let ok = result.is_ok() && platforms.iter().all(|name| viewer.is_live(*name));
            canceller.cancel();
            ok
        };
        let work =
            async { tokio::join!(browser, device(Platform::Ios), device(Platform::Android)) };
        let interrupted = async {
            self.cancel.wait().await;
            canceller.cancel();
            std::future::pending::<()>().await;
        };
        let (mut ok, ios, android) = tokio::select! {
            ended = work => ended,
            () = interrupted => unreachable!(),
        };
        if driver.is_none() || self.cancel.is_cancelled() {
            return Ok(false);
        }
        for (platform, ending) in [(Platform::Ios, &ios), (Platform::Android, &android)] {
            if let Some(ending) = ending {
                ok &= smoke::cleaned(platform, ending.cleanup);
            }
        }
        if let Some(ending) = &ios {
            if self.env.flag("WHIT_TEST_REDRAW") && self.sources.project.is_none() {
                ok &= smoke::ios_recovered(&ending.trace);
            }
            if !ok {
                smoke::show_ios(&ending.trace);
            }
        }
        if let Some(ending) = &android
            && self.android == Android::Emulator
            && self.env.flag("WHIT_TEST_RECREATE")
            && self.sources.project.is_none()
        {
            ok &= smoke::android_recovered(&ending.trace);
        }
        Ok(ok)
    }
}

#[cfg(test)]
mod tests;
