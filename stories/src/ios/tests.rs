use super::*;
use crate::{
    project::Sources,
    report::Platform,
    testing::{Tools, count, frame, until_live},
};
use rustix::process::{Pid, test_kill_process};

const SAVED: &str = "whit-stories-ios";

fn setup() -> Tools {
    let mut tools = Tools::new();
    tools.simulator();
    tools.script("xcodebuild", "echo Xcode 27.3");
    tools.script("sw_vers", "echo macOS");
    tools.script("codesign", "");
    // Send one frame, then keep all touches until the input closes.
    tools.script("host", r#"echo $$ > "$TEST/host.pid"; cat "$TEST/frame"; cat > "$TEST/touches"; echo closed >> "$TEST/touches""#);
    tools.write("frame", frame());
    tools.env.set("DEVELOPER_DIR", "/Xcode");
    tools.env.set("WHIT_STORIES_IOS_CACHE", tools.path(""));
    tools
}

struct Launch {
    ending: Ending,
    calls: Vec<String>,
    live: bool,
}

/// Run until the preview is live and `live` returns.
async fn launch_with(
    tools: &Tools,
    temporary: bool,
    smoke: bool,
    live: impl AsyncFnOnce(),
) -> Launch {
    let sources = Sources {
        dir: env!("CARGO_MANIFEST_DIR").into(),
        project: None,
        stories: Arc::new([]),
        stage: Default::default(),
    };
    launch_from(tools, &sources, temporary, smoke, live).await
}

async fn launch_from(
    tools: &Tools,
    sources: &Sources,
    temporary: bool,
    smoke: bool,
    live: impl AsyncFnOnce(),
) -> Launch {
    tools.calls();
    let run = async |session: &Session<'_>| run(session, temporary).await;
    let (ending, shown) = until_live(Platform::Ios, &tools.env, smoke, sources, run, live).await;
    if shown {
        // Whatever happened, no process of ours is left.
        let pid = tools.read("host.pid").trim().parse().unwrap();
        assert!(test_kill_process(Pid::from_raw(pid).unwrap()).is_err());
        assert!(tools.read("touches").ends_with("closed\n"));
    }
    Launch {
        ending,
        calls: tools.calls(),
        live: shown,
    }
}

async fn launch(tools: &Tools) -> Launch {
    launch_with(tools, false, false, async || {}).await
}

/// A session on the saved iPhone that works and leaves it stopped.
async fn passes(tools: &Tools, installs: usize) -> Vec<String> {
    passes_with(tools, installs, false).await
}

async fn passes_with(tools: &Tools, installs: usize, smoke: bool) -> Vec<String> {
    let Launch {
        ending,
        calls,
        live,
    } = launch_with(tools, false, smoke, async || {}).await;
    assert!(live && ending.cancelled(), "{:?}", ending.result);
    assert_eq!(
        ending.cleanup,
        Some(Cleanup {
            ok: true,
            retained: true
        })
    );
    assert_eq!(ending.trace.guest, "draw\n");
    assert_eq!(count(&calls, "compile app"), installs);
    assert_eq!(count(&calls, "install"), installs);
    for (name, times) in [("launch", 1), ("shutdown", 1), ("delete", 0)] {
        assert_eq!(count(&calls, name), times, "{name}: {calls:?}");
    }
    assert!(tools.read("devices").contains("|Shutdown|"));
    calls
}

#[tokio::test]
async fn the_saved_iphone_keeps_the_app_between_sessions() {
    let tools = setup();
    let calls = passes(&tools, 1).await;
    assert_eq!(
        (count(&calls, "create"), count(&calls, "compile host")),
        (1, 1)
    );
    tools.write("data/Documents/kept", "");
    let calls = passes(&tools, 0).await;
    assert_eq!(
        (count(&calls, "create"), count(&calls, "compile host")),
        (0, 0)
    );
    assert!(tools.path("data/Documents/kept").exists());
}

#[tokio::test]
async fn any_change_installs_the_app_again_on_the_same_iphone() {
    let tools = setup();
    passes(&tools, 1).await;
    tools.write("Stories.app/Pad", "replaced");
    passes(&tools, 1).await;
    // Smoke builds are instrumented.
    passes_with(&tools, 1, true).await;
    std::fs::rename(tools.path("data/Documents"), tools.path("old")).unwrap();
    std::fs::create_dir(tools.path("data/Documents")).unwrap();
    passes_with(&tools, 1, true).await;
    std::fs::remove_dir_all(tools.path("data")).unwrap();
    passes_with(&tools, 1, true).await;
    tools.script("xcodebuild", "echo Xcode 27.4");
    let calls = passes_with(&tools, 1, true).await;
    assert_eq!(
        count(&calls, "create") + tools.read("devices").lines().count(),
        1
    );
}

#[tokio::test]
async fn compiles_the_host_once_for_each_toolchain_and_set_of_flags() {
    let mut tools = setup();
    let saved = tools.path(SAVED);
    let hosts = || {
        let entries = std::fs::read_dir(&saved).unwrap();
        let names = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap());
        names
            .filter(|name| name.starts_with("host-"))
            .collect::<Vec<_>>()
    };
    passes(&tools, 1).await;
    let first = hosts();
    assert_eq!(first.len(), 1);
    tools.script("xcodebuild", "echo Xcode 27.4");
    tools.write("plan", "fail host\n");
    let failed = launch(&tools).await;
    assert!(!failed.live && failed.ending.cleanup.is_none());
    // An interrupted build must not be mistaken for a finished one.
    assert_eq!(hosts(), ["host-partial"]);
    passes(&tools, 1).await;
    let second = hosts();
    assert!(second.len() == 1 && second != first);
    tools.env.set("WHIT_TEST_REDRAW", "1");
    let calls = passes_with(&tools, 1, true).await;
    assert_eq!(count(&calls, "compile host"), 1);
    Saved::open(&tools.env)
        .await
        .unwrap()
        .clean(&tools.env)
        .await
        .unwrap();
    assert!(hosts().is_empty());
}

#[tokio::test]
async fn failed_preparation_creates_no_iphone_and_leaves_no_listing_behind() {
    let tools = setup();
    tools.write("plan", "fail list\nfail list\n");
    let failed = launch(&tools).await;
    assert!(!failed.live && count(&failed.calls, "create") == 0);
    tools.write("plan", "hang runtimes\n");
    tools.script("xcodebuild", "exit 1");
    let started = Instant::now();
    let failed = launch(&tools).await;
    assert!(!failed.live && started.elapsed() < Duration::from_secs(10));
    assert_eq!(count(&failed.calls, "create"), 0);
}

#[tokio::test]
async fn the_saved_iphone_is_locked_until_it_has_stopped() {
    let tools = setup();
    let env = &tools.env;
    let launch = launch_with(&tools, false, false, async || {
        assert!(
            Saved::open(env)
                .await
                .err()
                .unwrap()
                .to_string()
                .contains("in use")
        );
    });
    assert!(launch.await.ending.cancelled());
    Saved::open(env).await.unwrap();
}

#[tokio::test]
async fn a_failed_launch_stops_the_iphone_and_hands_over_nothing() {
    let tools = setup();
    passes(&tools, 1).await;
    tools.write("plan", "fail launch\n");
    let failed = launch(&tools).await;
    assert!(!failed.live && failed.ending.cleanup.unwrap().ok);
    // A second launch could show two apps, so it is never repeated.
    assert_eq!(count(&failed.calls, "launch"), 1);
    assert_eq!(count(&failed.calls, "shutdown"), 1);
    assert_eq!(
        std::fs::read_dir(tools.path("data/Documents"))
            .unwrap()
            .count(),
        0
    );
    passes(&tools, 1).await;
}

#[tokio::test]
async fn rejects_the_view_of_another_process() {
    let tools = setup();
    tools.write("guest", "99999");
    let failed = launch(&tools).await;
    let error = failed.ending.result.unwrap_err().to_string();
    assert!(error.contains("fresh UIKit view"), "{error}");
    assert!(!failed.live && count(&failed.calls, "shutdown") == 1);
}

#[tokio::test]
async fn a_temporary_iphone_is_always_deleted() {
    let tools = setup();
    for (plan, ok) in [
        ("", true),
        ("lose delete\n", true),
        ("fail delete\n", false),
    ] {
        tools.write("plan", plan);
        tools.write("devices", "");
        let Launch {
            ending,
            calls,
            live,
        } = launch_with(&tools, true, true, async || {}).await;
        assert!(live && ending.cancelled());
        assert_eq!(
            ending.cleanup,
            Some(Cleanup {
                ok,
                retained: false
            })
        );
        assert_eq!((count(&calls, "create"), count(&calls, "delete")), (1, 1));
        assert_eq!(tools.read("devices").is_empty(), ok);
    }
    assert!(!tools.path(SAVED).exists());
}

#[tokio::test]
async fn repeats_only_safe_steps_when_the_service_restarts() {
    for command in ["install", "get_app_container"] {
        let tools = setup();
        tools.write("plan", format!("fail {command}\n").repeat(2));
        let Launch {
            ending,
            calls,
            live,
        } = launch_with(&tools, true, false, async || {}).await;
        assert!(live, "{:?}", ending.result);
        let normal = if command == "install" { 1 } else { 2 };
        assert_eq!(count(&calls, command), normal + 2);
        assert_eq!(count(&calls, "launch"), 1);
    }
    for (command, code, times) in [
        ("install", "53", 3),
        ("get_app_container", "2", 1),
        ("launch", "53", 1),
    ] {
        let tools = setup();
        tools.write("plan", format!("fail {command}\n").repeat(5));
        tools.write("code", code);
        let failed = launch_with(&tools, true, false, async || {}).await;
        assert!(!failed.live && failed.ending.cleanup.unwrap().ok);
        assert_eq!(count(&failed.calls, command), times);
        let error = format!("{:#}", failed.ending.result.unwrap_err());
        assert!(error.contains(&format!("exit {code}")), "{error}");
    }
}

#[tokio::test]
async fn a_lost_host_ends_the_session_and_still_cleans_up() {
    let tools = setup();
    tools.script(
        "host",
        r#"echo $$ > "$TEST/host.pid"; cat "$TEST/frame"; echo closed > "$TEST/touches""#,
    );
    let lost = launch_with(&tools, true, false, std::future::pending).await;
    let error = lost.ending.result.unwrap_err().to_string();
    assert!(
        lost.live && error.contains("lost the iOS preview"),
        "{error}"
    );
    assert!(lost.ending.cleanup.unwrap().ok && tools.read("devices").is_empty());
}

/// A project whose app has the contents of `$TEST/version`.
fn project(tools: &Tools) -> Sources {
    tools.script(
        "xcodebuild",
        r#"
if [[ $1 == -version ]]; then echo Xcode 27.3; exit; fi
[[ $1 == -quiet && -f $3/project.pbxproj && "${!#}" == build ]] || exit 1
grep -q 'Badge()' "$3/../Stories.swift" || exit 1
echo build >> "$TEST/calls"
if [[ -f "$TEST/broken" ]]; then echo "error: no such module"; exit 65; fi
while [[ $1 != -derivedDataPath ]]; do shift; done
app="$2/Build/Products/Debug-iphonesimulator/Stories.app"
mkdir -p "$app/Kit.bundle"
cp "$TEST/version" "$app/Pad"
cp "$TEST/version" "$app/Kit.bundle/strings""#,
    );
    tools.write("version", "1");
    tools.write("app/Kit/Package.swift", "");
    tools.write("app/Stories/Cargo.toml", "");
    tools.write("app/stories.toml", "stories = \"Stories\"\nios = \"Kit\"\n");
    let mut sources = tools.sources();
    sources.stories = tools.stories("Badge");
    fs::create_dir(&sources.dir).unwrap();
    let ios = Path::new(env!("CARGO_MANIFEST_DIR")).join("ios");
    std::os::unix::fs::symlink(ios, sources.dir.join("ios")).unwrap();
    sources.project = crate::project::Project::find(&tools.path("app"))
        .unwrap()
        .map(Arc::new);
    sources
}

#[tokio::test]
async fn the_prebuild_runs_before_xcode_and_a_failure_stops_ios() {
    let tools = setup();
    let mut sources = project(&tools);
    tools.write(
        "app/stories.toml",
        "stories = \"Stories\"\nios = \"Kit\"\n[prebuild]\nios = [\"./gen.sh\"]\n",
    );
    sources.project = crate::project::Project::find(&tools.path("app"))
        .unwrap()
        .map(Arc::new);
    tools.script("app/gen.sh", r#"echo prebuild >> "$TEST/calls""#);
    let launch = launch_from(&tools, &sources, false, false, async || {}).await;
    assert!(launch.live, "{:?}", launch.ending.result);
    let steps: Vec<_> = launch
        .calls
        .iter()
        .filter(|call| ["prebuild", "build"].contains(&call.as_str()))
        .collect();
    assert_eq!(steps, ["prebuild", "build"]);

    tools.script("app/gen.sh", r#"echo prebuild >> "$TEST/calls"; exit 3"#);
    let launch = launch_from(&tools, &sources, false, false, async || {}).await;
    let error = format!("{:#}", launch.ending.result.unwrap_err());
    assert!(
        !launch.live && error.contains("`prebuild.ios` failed"),
        "{error}"
    );
    assert_eq!(count(&launch.calls, "prebuild"), 1);
    assert_eq!(count(&launch.calls, "build"), 0);
}

#[tokio::test]
async fn the_app_starts_with_the_locale_and_time_zone_of_the_project() {
    let tools = setup();
    let mut sources = project(&tools);
    let launched = async |sources: &Sources| {
        let launch = launch_from(&tools, sources, false, false, async || {}).await;
        assert!(launch.live, "{:?}", launch.ending.result);
        (count(&launch.calls, "install"), tools.read("launch"))
    };
    let (_, launch) = launched(&sources).await;
    assert!(
        launch.ends_with(
            " dev.whit.stories -AppleLanguages (en-US) -AppleLocale en_US \
             -WhitStageWidth 320 -WhitStageHeight 192 TZ=UTC\n"
        ),
        "{launch}"
    );
    // Only the launch changes, so the installed app stays.
    tools.write(
        "app/stories.toml",
        "stories = \"Stories\"\nios = \"Kit\"\n[device]\nlocale = \"ja-JP\"\ntimezone = \"Asia/Tokyo\"\n",
    );
    sources.project = crate::project::Project::find(&tools.path("app"))
        .unwrap()
        .map(Arc::new);
    let (installs, launch) = launched(&sources).await;
    assert_eq!(installs, 0);
    assert!(
        launch.contains(" -AppleLanguages (ja-JP) -AppleLocale ja_JP ")
            && launch.ends_with(" TZ=Asia/Tokyo\n"),
        "{launch}"
    );
}

#[tokio::test]
async fn your_app_is_always_built_but_installed_only_if_it_changed() {
    let tools = setup();
    let sources = project(&tools);
    for (version, installs) in [("1", 1), ("1", 0), ("2", 1), ("2", 0)] {
        tools.write("version", version);
        let launch = launch_from(&tools, &sources, false, false, async || {}).await;
        assert!(launch.live, "{:?}", launch.ending.result);
        assert_eq!(count(&launch.calls, "build"), 1, "{:?}", launch.calls);
        assert_eq!(count(&launch.calls, "install"), installs, "{version}");
        assert_eq!(count(&launch.calls, "compile app"), 0);
        assert_eq!(tools.read("Stories.app/Kit.bundle/strings"), version);
    }
    // The sample shares the iPhone and its bundle ID.
    let sample = Sources {
        project: None,
        ..sources.clone()
    };
    for (sources, builds, installs) in [(&sample, 0, 1), (&sources, 1, 1)] {
        let launch = launch_from(&tools, sources, false, false, async || {}).await;
        assert!(launch.live);
        assert_eq!(count(&launch.calls, "build"), builds);
        assert_eq!(count(&launch.calls, "install"), installs);
        assert_eq!(count(&launch.calls, "create"), 0);
    }
}

#[tokio::test]
async fn an_app_that_does_not_build_leaves_the_iphone_stopped() {
    let tools = setup();
    let sources = project(&tools);
    tools.write("broken", "");
    let failed = launch_from(&tools, &sources, false, false, async || {}).await;
    let error = format!("{:#}", failed.ending.result.unwrap_err());
    assert!(
        !failed.live && error.contains("Xcode could not build"),
        "{error}"
    );
    assert!(failed.ending.cleanup.unwrap().ok);
    assert!(tools.read("devices").contains("|Shutdown|"));
}
