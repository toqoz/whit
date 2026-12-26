use super::*;
use crate::testing::{APKSIM_HELP, Tools};
use clap::Parser;
use process::cancellation;
use std::time::Duration;
use tokio::time::sleep;

#[derive(Parser)]
struct Cli {
    #[command(flatten)]
    options: Options,
}

fn accepts(args: &str) -> bool {
    let args = std::iter::once("whit").chain(args.split_whitespace());
    Cli::try_parse_from(args).is_ok_and(|cli| cli.options.check().is_ok())
}

#[test]
fn rejects_options_that_would_be_ignored() {
    for args in [
        "",
        "--only ios --fresh",
        "--emulator",
        "--only android --apksim",
        "doctor",
        "doctor --only android --emulator",
        "doctor --smoke --fresh",
        "doctor --smoke --benchmark --only ios",
        "doctor --smoke --benchmark --only android --runs 20",
        "clean",
        "clean --only ios",
    ] {
        assert!(accepts(args), "{args}");
    }
    for args in [
        "--smoke",
        "doctor --benchmark",
        "doctor --fresh",
        "doctor --smoke --benchmark --fresh",
        "doctor --smoke --runs 3",
        "doctor --smoke --benchmark --runs 0",
        "clean --runs 3",
        "--fresh --only android",
        "--only ios --apksim",
        "--only ios --emulator",
        "--emulator --apksim",
        "clean --only android",
        "clean --smoke",
        "clean --fresh",
        "other",
    ] {
        assert!(!accepts(args), "{args}");
    }
}

/// Every tool that apksim needs, with an app that never shows a view. Hide
/// a real Xcode, so that no test can ever reach a real Simulator.
fn tools() -> Tools {
    let tools = Tools::new();
    for name in ["xcodebuild", "xcode-select", "xcrun"] {
        tools.script(name, "exit 1");
    }
    let app = "touch \"$TEST/started\"; exec sleep 30";
    tools.script("android", &format!("{APKSIM_HELP}\n{app}"));
    tools.script("lsof", "");
    android::apk::tests::fake_build(&tools);
    tools
}

async fn ready(tools: &Tools, smoke: bool) -> Vec<Platform> {
    let sources = tools.sources();
    let mut env = tools.env.clone();
    doctor::diagnose(
        &mut env,
        &sources,
        &Platform::ALL,
        Android::Apksim,
        true,
        smoke,
    )
    .await
}

#[tokio::test]
async fn one_missing_platform_does_not_hold_back_the_other() {
    let tools = tools();
    assert_eq!(ready(&tools, false).await, [Platform::Android]);
    // Without a browser, a smoke test could not check either.
    tools.script("node", "echo v18.0.0");
    assert_eq!(ready(&tools, true).await, []);
    tools.script("node", "echo v22.1.0");
    tools.script("npm", "");
    tools.script("google-chrome", "");
    assert_eq!(ready(&tools, true).await, [Platform::Android]);
    assert!(!tools.path("started").exists(), "the doctor starts nothing");
}

#[tokio::test]
async fn a_stopped_viewer_cleans_up_while_a_device_still_starts() {
    let tools = tools();
    let (canceller, cancel) = cancellation();
    let app = App {
        env: tools.env.clone(),
        sources: tools.sources(),
        screens: None,
        cancel,
        android: Android::Apksim,
        temporary: false,
    };
    let stop = async {
        while !tools.path("started").exists() {
            sleep(Duration::from_millis(5)).await;
        }
        canceller.cancel();
    };
    let (shown, ()) = tokio::join!(app.show(&[Platform::Android], None, None), stop);
    assert!(!shown.unwrap());
    let instances = std::fs::read_dir(tools.path("home/.apksim/run")).unwrap();
    assert_eq!(instances.count(), 0);
}

#[tokio::test]
async fn a_viewer_without_any_preview_left_ends_by_itself() {
    let tools = tools();
    tools.script("android", "exit 1");
    let (_canceller, cancel) = cancellation();
    let app = App {
        env: tools.env.clone(),
        sources: tools.sources(),
        screens: None,
        cancel,
        android: Android::Apksim,
        temporary: true,
    };
    assert!(!app.show(&Platform::ALL, None, None).await.unwrap());
}

#[tokio::test]
async fn the_first_signal_decides_the_status_and_later_ones_change_nothing() {
    use rustix::process::{Signal, getpid, kill_process};
    let code = interruptible(async |cancel| {
        kill_process(getpid(), Signal::HUP).unwrap();
        cancel.wait().await;
        // This is where a session stops its device.
        kill_process(getpid(), Signal::TERM).unwrap();
        sleep(Duration::from_millis(50)).await;
        Err(process::Cancelled.into())
    });
    assert_eq!(code.await.unwrap(), ExitCode::from(129));
    let code = interruptible(async |_| Ok(true)).await.unwrap();
    assert_eq!(code, ExitCode::SUCCESS);
}
