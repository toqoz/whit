//! Build the UIKit app, run it on one iPhone and connect it to the viewer.
mod host;
pub mod phone;
pub mod tools;
mod xcode;

use crate::{
    bridge::{self, Source},
    process::{Cancelled, Env, Failure, Group, capture, lines},
    report::{Platform, Reporter},
    session::{Cleanup, Ending, Session, Trace, caught},
};
use anyhow::{Context, Result, bail, ensure};
use phone::{Container, Manifest, Owner, Phone, Saved, clear_session, digest, simctl};
use std::{
    fs::{self, File},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};
use tokio::time::{Instant, sleep, timeout};

const BUNDLE: &str = "dev.whit.stories";
/// The app's sources. Any change installs it again.
const APP_SOURCES: [&str; 4] = ["Fixture.m", "LivePad.h", "Story.swift", "Stories.swift"];

/// Everything a session has started or changed so far.
#[derive(Default)]
struct Owned {
    phone: Option<Phone>,
    docs: Option<PathBuf>,
    manifest: Option<Manifest>,
    /// A new process has shown its own view.
    fresh: bool,
    host: Option<(Group, Arc<Source>)>,
}

/// Show the app on the saved iPhone, or on one that lives only for this run.
pub async fn run(session: &Session<'_>, temporary: bool) -> Ending {
    let attempt = async {
        let work = tempfile::Builder::new().prefix("whit-ios-").tempdir()?;
        let saved = if temporary {
            None
        } else {
            Some(Saved::open(session.env).await?)
        };
        let mut owned = Owned::default();
        let result = caught(start(session, saved.as_ref(), work.path(), &mut owned)).await;
        // A stopped session cleans up in the same way as a failed one.
        let (cleanup, trace) = finish(session, saved.as_ref(), work.path(), owned).await;
        Ok(Ending {
            result,
            cleanup,
            trace,
        })
    };
    attempt.await.unwrap_or_else(|error| Ending {
        result: Err(error),
        cleanup: None,
        trace: Trace::default(),
    })
}

/// During an Xcode upgrade the service can disconnect even after the phone has
/// booted. Repeat only steps that are safe to repeat on our own phone.
async fn prepare(env: &Env, log: &Reporter, args: &[&str]) -> Result<String> {
    let mut delay = 0;
    loop {
        match simctl(env, args, 120).await {
            Ok(output) => return Ok(output),
            Err(error) if error.code() == Some(53) && delay < 2 => {
                delay += 1;
                log.note(format!(
                    "simctl {} lost its connection (exit 53), retrying in {delay}s",
                    args[0]
                ));
                sleep(Duration::from_secs(delay)).await;
            }
            Err(error) => {
                log.note(format!("simctl {} failed ({error})", args[0]));
                return Err(error).with_context(|| format!("simctl {} failed", args[0]));
            }
        }
    }
}

async fn text(env: &Env, program: &str, args: &[&str]) -> Result<String> {
    let mut command = env.command(program);
    command.args(args);
    let output = capture(command, Duration::from_secs(60)).await;
    Ok(output
        .with_context(|| format!("{program} failed"))?
        .stdout
        .trim()
        .to_owned())
}

async fn start(
    session: &Session<'_>,
    saved: Option<&Saved>,
    work: &Path,
    owned: &mut Owned,
) -> Result<()> {
    let Session { cancel, log, .. } = session;
    let sources = &session.sources.dir.join("ios");
    let project = session.sources.project.as_ref();
    let mut env = session.env.clone();
    let developer = match env.get("DEVELOPER_DIR") {
        Some(path) => path.to_owned(),
        None => cancel.guard(text(&env, "xcode-select", &["-p"])).await?,
    };
    env.set("DEVELOPER_DIR", &developer);
    let env = &env;
    // None of these slow reads needs another's result.
    let show_sdk = ["--sdk", "iphonesimulator", "--show-sdk-version"];
    let (runtimes, xcode, macos, sdk) = cancel
        .guard(async {
            tokio::try_join!(
                async { Ok(tools::runtimes(env).await) },
                text(env, "xcodebuild", &["-version"]),
                text(env, "sw_vers", &[]),
                text(env, "xcrun", &show_sdk),
            )
        })
        .await?;
    log.line(xcode.replace('\n', ", "));
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        std::env::consts::ARCH
    };
    let mut flags = vec![];
    let mut host_flags = vec![];
    if session.smoke {
        flags.push("-DWHIT_STORIES_SMOKE");
        if env.flag("WHIT_TEST_REDRAW") {
            flags.push("-DWHIT_TEST_REDRAW");
            host_flags.push("-DWHIT_TEST_REDRAW");
        }
    }
    let versions = [&*developer, &xcode, &macos, arch];
    let host_dir = saved.map_or(work, Saved::dir);
    let host = host::build(env, cancel, sources, host_dir, &versions, &host_flags).await?;
    log.mark("host");

    let runtimes = runtimes.context("CoreSimulator did not list its runtimes")?;
    let runtime = tools::newest(&runtimes)
        .context("install an available iOS 26 or newer Simulator runtime in Xcode")?;
    log.line(format!("Runtime: {runtime}"));
    // The sample and every project take turns on one iPhone.
    let app = project.map_or("sample".into(), |project| project.file.to_string_lossy());
    let inputs = digest(
        sources,
        &APP_SOURCES,
        &[&versions[..], &[&*sdk, runtime, &app], &flags].concat(),
    )?;

    // Never interrupt a request for a phone. Its reply names what we own.
    log.mark("boot_start");
    let phone = match saved {
        Some(saved) => saved
            .select(env, Some(runtime))
            .await?
            .expect("a runtime was given"),
        None => Phone::create(env, Owner::Temporary, runtime, None).await?,
    };
    let udid = &owned.phone.insert(phone).udid()?.to_owned();
    let previous = saved
        .map(|saved| saved.take_manifest(&inputs))
        .transpose()?
        .flatten();
    let boot = async {
        let mut command = env.command("xcrun");
        command.args(["simctl", "bootstatus", udid, "-b"]);
        follow(command, log, 420)
            .await
            .context("booting the iPhone")?;
        log.mark("boot_end");
        log.note(format!("Booted iPhone {udid}"));
        Ok(())
    };
    // Only Xcode knows whether your app has changed, so always ask it.
    let build = async {
        let Some((project, package)) =
            project.and_then(|project| Some((project, project.ios.as_ref()?)))
        else {
            return Ok(None);
        };
        project.prebuild(env, cancel, Platform::Ios).await?;
        log.note(format!("Building {}", package.display()));
        let dir = project.build_dir(session.sources).join("ios");
        let app = xcode::App {
            package,
            stories: &project.stories,
            entries: &session.sources.stories,
        };
        let (command, product) = xcode::build(env, sources, &app, &dir, arch, &flags).await?;
        follow(command, log, 1800)
            .await
            .context("Xcode could not build the app")?;
        Ok(Some(product))
    };
    let ((), built) = cancel
        .guard(async { tokio::try_join!(boot, build) })
        .await?;
    let expected = built.as_deref().map(bundle).transpose()?;

    // Both paths come from simctl on this boot. Never act on a saved path.
    let installed = async |docs: &mut Option<PathBuf>| -> Result<Manifest> {
        let data = prepare(env, log, &["get_app_container", udid, BUNDLE, "data"]).await?;
        let app = prepare(env, log, &["get_app_container", udid, BUNDLE, "app"]).await?;
        ensure!(
            data.starts_with('/') && app.starts_with('/'),
            "simctl named no app container"
        );
        let docs = docs.insert(Path::new(&data).join("Documents"));
        Ok(Manifest {
            inputs: inputs.clone(),
            container: Container::read(udid, docs)?,
            app: bundle(Path::new(&app))?,
        })
    };
    let mut manifest = None;
    if previous.is_some() {
        // A mismatch only means that the app must be installed again.
        match cancel.guard(installed(&mut owned.docs)).await {
            Err(error) if error.is::<Cancelled>() => return Err(error),
            current => {
                manifest = current.ok().filter(|current| {
                    Some(current) == previous.as_ref()
                        && expected.as_ref().is_none_or(|app| *app == current.app)
                })
            }
        }
    }
    if manifest.is_some() {
        log.mark("reused");
        log.note("Reused the installed app");
    } else {
        owned.docs = None;
        let app = match built {
            Some(app) => app,
            None => {
                let app = work.join("Stories.app");
                let build = build_app(env, sources, &app, work, arch, &flags);
                cancel.guard(build).await?;
                app
            }
        };
        let path = app.to_str().context("unexpected temporary path")?;
        cancel
            .guard(prepare(env, log, &["install", udid, path]))
            .await?;
        manifest = Some(cancel.guard(installed(&mut owned.docs)).await?);
        log.mark("installed");
        log.note("Installed the app");
    }
    let manifest = owned.manifest.insert(manifest.unwrap());
    clear_session(manifest.container.docs())?;

    let docs = manifest.container.docs();
    let pipe = &docs.join("switch");
    let mut command = env.command("mkfifo");
    command.args(["-m", "600"]).arg(pipe);
    capture(command, Duration::from_secs(10))
        .await
        .context("mkfifo failed")?;
    // Launch arguments and the environment of the app, so the saved iPhone
    // keeps its own settings and its installed app.
    let device = session.sources.device();
    let mut launcher = env.clone();
    launcher.set("SIMCTL_CHILD_TZ", &device.timezone);
    let languages = format!("({})", device.locale);
    let locale = device.apple_locale();
    // The app reads the stage from its arguments too.
    let stage = session.sources.stage;
    let (width, height) = (stage.width.to_string(), stage.height.to_string());
    let args = [
        "launch",
        udid,
        BUNDLE,
        "-AppleLanguages",
        &languages,
        "-AppleLocale",
        &locale,
        "-WhitStageWidth",
        &width,
        "-WhitStageHeight",
        &height,
    ];
    let launch = cancel
        .guard(async {
            simctl(&launcher, &args, 180)
                .await
                .context("simctl launch failed")
        })
        .await?;
    log.mark("launched");
    let pid = launch.rsplit(": ").next().unwrap_or_default().to_owned();
    cancel.guard(first_view(docs, &pid)).await?;
    owned.fresh = true;

    let log_file = File::create(work.join("host.log"))?;
    let mut command = env.command(&host);
    command
        .arg(udid)
        .arg(docs.join("geometry.txt"))
        .env("WHIT_RESET_FIFO", pipe)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(log_file);
    let mut group = Group::spawn(&mut command).context("starting the Mac host")?;
    let controls = File::from(group.child.stdin.take().unwrap().into_owned_fd()?);
    let pixels = File::from(group.child.stdout.take().unwrap().into_owned_fd()?);
    // The app holds the other end, so this neither waits nor blocks later.
    let nonblock = rustix::fs::OFlags::NONBLOCK.bits() as i32;
    let view = File::options()
        .write(true)
        .custom_flags(nonblock)
        .open(pipe)?;
    let (source, mut ended) = bridge::connect(
        pixels,
        controls,
        Some(Box::new(view)),
        session.sources.stage,
    );
    owned.host = Some((group, Arc::clone(&source)));
    session.publish(source, fs::read_to_string(docs.join("stories.json")))?;
    let reason = cancel.guard(async { Ok(ended.wait().await) }).await?;
    bail!("lost the iOS preview: {reason}")
}

/// Run a command and pass on what it says while it works.
async fn follow(mut command: tokio::process::Command, log: &Reporter, limit: u64) -> Result<()> {
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut group = Group::spawn(&mut command)?;
    let out = group.child.stdout.take().unwrap();
    let err = group.child.stderr.take().unwrap();
    let limit = Duration::from_secs(limit);
    let work = async {
        tokio::join!(
            lines(out, |line| log.line(line)),
            lines(err, |line| log.line(line))
        );
        group.wait().await
    };
    let status = timeout(limit, work)
        .await
        .map_err(|_| Failure::Timeout(limit))??;
    ensure!(status.success(), "{status}");
    Ok(())
}

/// A hash over every file of an app, to compare an installed one with a build.
fn bundle(app: &Path) -> Result<String> {
    let mut files = vec![];
    let mut dirs = vec![app.to_owned()];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(&dir).with_context(|| format!("reading {}", dir.display()))? {
            let path = entry?.path();
            if path.is_dir() {
                dirs.push(path)
            } else {
                files.push(path)
            }
        }
    }
    files.sort();
    let names: Vec<_> = files
        .iter()
        .filter_map(|path| path.strip_prefix(app).ok()?.to_str())
        .collect();
    ensure!(
        names.len() == files.len(),
        "unexpected file name in {}",
        app.display()
    );
    digest(app, &names, &names)
}

/// Wait for a view that belongs to the process this launch started.
async fn first_view(docs: &Path, pid: &str) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(60);
    let geometry = docs.join("geometry.txt");
    while !geometry.metadata().is_ok_and(|info| info.len() > 0) {
        ensure!(Instant::now() < deadline, "the app showed no view");
        sleep(Duration::from_millis(20)).await;
    }
    let state = fs::read_to_string(docs.join("session.txt")).unwrap_or_default();
    ensure!(
        state.trim_end() == format!("{pid} 1 0"),
        "expected a fresh UIKit view in the launched process"
    );
    Ok(())
}

async fn build_app(
    env: &Env,
    sources: &Path,
    app: &Path,
    work: &Path,
    arch: &str,
    flags: &[&str],
) -> Result<()> {
    let run = async |program: &str, args: &[&str]| -> Result<()> {
        let mut command = env.command(program);
        command.args(args).current_dir(sources);
        capture(command, Duration::from_secs(300))
            .await
            .context("building the iOS app")?;
        Ok(())
    };
    fs::create_dir(app)?;
    let target = format!("{arch}-apple-ios18.0-simulator");
    let path = |path: &Path| {
        path.to_str()
            .context("unexpected temporary path")
            .map(str::to_owned)
    };
    let object = path(&work.join("Fixture.o"))?;
    let binary = path(&app.join("Pad"))?;
    // Fixture.m keeps main. Swift adds the SwiftUI stories and links both.
    let clang = [
        "--sdk",
        "iphonesimulator",
        "clang",
        "-target",
        &target,
        "-fobjc-arc",
        "-O2",
    ];
    let files = ["-c", "Fixture.m", "-o", &object];
    run("xcrun", &[&clang[..], flags, &files].concat()).await?;
    let swift = [
        "--sdk",
        "iphonesimulator",
        "swiftc",
        "-target",
        &target,
        "-O",
        "-parse-as-library",
        "-module-name",
        "WhitStoriesFixture",
        "-framework",
        "UIKit",
        "-framework",
        "CoreGraphics",
        "-framework",
        "Foundation",
        "-framework",
        "QuartzCore",
        "Story.swift",
        "Stories.swift",
        &object,
        "-o",
        &binary,
    ];
    run("xcrun", &swift).await?;
    fs::write(app.join("Info.plist"), INFO)?;
    run("codesign", &["--force", "--sign", "-", &path(app)?]).await
}

/// The app has no localizations of its own. Mixed localizations let your
/// package use those it has for the languages that the launch asks for.
const INFO: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>dev.whit.stories</string>
<key>CFBundleName</key><string>Stories</string>
<key>CFBundleExecutable</key><string>Pad</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleVersion</key><string>1</string>
<key>CFBundleAllowMixedLocalizations</key><true/>
<key>CFBundleShortVersionString</key><string>1.0</string>
<key>MinimumOSVersion</key><string>18.0</string>
<key>UIDeviceFamily</key><array><integer>1</integer></array>
<key>UILaunchScreen</key><dict/>
<key>UIApplicationSceneManifest</key><dict>
  <key>UISceneConfigurations</key><dict>
    <key>UIWindowSceneSessionRoleApplication</key><array><dict>
      <key>UISceneConfigurationName</key><string>Main</string>
      <key>UISceneDelegateClassName</key><string>Scene</string>
    </dict></array>
  </dict>
</dict>
</dict></plist>
"#;

/// Stop everything in order and prove it.
async fn finish(
    session: &Session<'_>,
    saved: Option<&Saved>,
    work: &Path,
    mut owned: Owned,
) -> (Option<Cleanup>, Trace) {
    let (env, log) = (session.env, session.log);
    let mut ok = true;
    if let Some((mut group, source)) = owned.host.take() {
        // Closing the host's input releases a contact that is still down.
        source.close().await;
        let _ = timeout(Duration::from_secs(1), group.wait()).await;
        ok = group.stop().await;
    }
    let read = |path: PathBuf| fs::read_to_string(path).unwrap_or_default();
    let trace = Trace {
        guest: owned
            .docs
            .as_ref()
            .map(|docs| read(docs.join("guest.csv")))
            .unwrap_or_default(),
        host: read(work.join("host.log")),
        ..Trace::default()
    };
    let Some(phone) = &mut owned.phone else {
        return (None, trace);
    };
    let result = async {
        let Some(saved) = saved else {
            return phone.delete(env).await;
        };
        let udid = phone.udid()?;
        if let Err(error) = simctl(env, &["shutdown", udid], 90).await {
            log.note(format!("simctl shutdown: {error}"));
        }
        phone.expect(env, "Shutdown").await?;
        if let Some(manifest) = &owned.manifest {
            manifest.container.unchanged(udid)?;
            clear_session(manifest.container.docs())?;
            // Only an app that has shown its view can be reused.
            if owned.fresh {
                saved.keep_manifest(manifest)?;
            }
        }
        Ok(())
    };
    let result = result.await;
    if let Err(error) = &result {
        log.note(format!("Cleanup failed: {error:#}"));
    }
    let cleanup = Cleanup {
        ok: ok && result.is_ok(),
        retained: saved.is_some(),
    };
    (Some(cleanup), trace)
}

#[cfg(test)]
mod tests;
