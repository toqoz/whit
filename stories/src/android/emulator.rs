//! One disposable Android Virtual Device that nothing else can use.
use super::{NoFrame, PACKAGE, connect, show_tail, tools, view};
use crate::{
    bridge::{Ended, Source},
    process::{Cancelled, Env, Failure, Group, capture},
    session::{Cleanup, Ending, Session, Trace, caught},
    stage::{SCALE, Stage},
    viewer::random_hex,
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs::{self, File},
    net::TcpListener,
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::time::{Instant, sleep};

/// adb for one device, or for the server if there is no serial.
struct Adb<'a> {
    env: &'a Env,
    path: PathBuf,
    serial: Option<String>,
}

impl Adb<'_> {
    async fn run(&self, args: &[&str], limit: u64) -> Result<String, Failure> {
        let mut command = self.env.command(&self.path);
        if let Some(serial) = &self.serial {
            command.args(["-s", serial]);
        }
        command.args(args);
        let output = capture(command, Duration::from_secs(limit)).await?;
        Ok(output.stdout.trim().to_owned())
    }

    async fn shell(&self, command: &str) -> Result<String, Failure> {
        self.run(&["shell", command], 30).await
    }

    /// A file that the app wrote, or nothing if it has not.
    async fn file(&self, name: &str) -> String {
        let path = format!("files/{name}");
        self.run(&["exec-out", "run-as", PACKAGE, "cat", &path], 20)
            .await
            .unwrap_or_default()
    }

    async fn devices(&self) -> Result<Vec<String>, Failure> {
        let mut command = self.env.command(&self.path);
        command.arg("devices");
        let output = capture(command, Duration::from_secs(10)).await?;
        let serials = output.stdout.lines().skip(1);
        Ok(serials
            .filter_map(|line| line.split_whitespace().next().map(str::to_owned))
            .collect())
    }
}

#[derive(Default)]
struct Owned {
    emulator: Option<Group>,
    forward: Option<String>,
    source: Option<Arc<Source>>,
}

pub async fn run(session: &Session<'_>, work: &Path) -> Result<Ending> {
    let sdk = tools::sdk(session.env).context("set ANDROID_HOME to your Android SDK directory")?;
    let mut adb = Adb {
        env: session.env,
        path: sdk.join("platform-tools/adb"),
        serial: None,
    };
    let port = session.cancel.guard(free_ports(&adb)).await?;
    let serial = format!("emulator-{port}");
    adb.serial = Some(serial.clone());
    let home = tempfile::Builder::new().prefix("whit-avd-").tempdir()?;
    let log = work.join("emulator.log");
    let mut owned = Owned::default();
    let result = caught(start(
        session,
        &sdk,
        &adb,
        port,
        home.path(),
        work,
        &mut owned,
    ))
    .await;
    if let Err(error) = &result
        && !error.is::<Cancelled>()
    {
        show_tail(session, &log, None);
    }

    if let Some(source) = &owned.source {
        source.close().await;
    }
    let mut trace = Trace::default();
    if session.smoke && owned.source.is_some() {
        trace.contacts = adb.file("contacts.csv").await;
    }
    if let Some(forward) = &owned.forward {
        let _ = adb.run(&["forward", "--remove", forward], 10).await;
    }
    // Stop only the processes started here. Another emulator could have
    // claimed the port in the meantime, so never send it an adb command.
    let mut ok = true;
    if let Some(mut emulator) = owned.emulator {
        ok = emulator.stop().await && absent(&adb, &serial).await;
    }
    ok &= home.close().is_ok();
    let cleanup = Some(Cleanup {
        ok,
        retained: false,
    });
    Ok(Ending {
        result,
        cleanup,
        trace,
    })
}

async fn absent(adb: &Adb<'_>, serial: &str) -> bool {
    for _ in 0..20 {
        match adb.devices().await {
            Ok(devices) if devices.iter().all(|device| device != serial) => return true,
            Ok(_) => sleep(Duration::from_millis(250)).await,
            Err(_) => return false,
        }
    }
    false
}

async fn free_ports(adb: &Adb<'_>) -> Result<u16> {
    let taken = adb.devices().await.context("adb devices failed")?;
    (5554..5682)
        .step_by(2)
        .filter(|port| !taken.contains(&format!("emulator-{port}")))
        .find(|&port| {
            let console = TcpListener::bind(("127.0.0.1", port));
            console.is_ok() && TcpListener::bind(("127.0.0.1", port + 1)).is_ok()
        })
        .context("no free emulator ports")
}

async fn start(
    session: &Session<'_>,
    sdk: &Path,
    adb: &Adb<'_>,
    port: u16,
    home: &Path,
    work: &Path,
    owned: &mut Owned,
) -> Result<()> {
    let Session {
        env, cancel, log, ..
    } = session;
    let capture = env.get("WHIT_CAPTURE").unwrap_or("pixel");
    ensure!(
        ["layer", "pixel"].contains(&capture),
        "expected WHIT_CAPTURE=pixel or layer"
    );
    let device = &tools::Virtual::read(env)?;
    let name = &format!("whit_{}", random_hex(8)?);
    let display = display(session.sources.stage);
    cancel
        .guard(create(env, sdk, home, name, device, display))
        .await?;

    log.mark("boot_start");
    let output = File::create(work.join("emulator.log"))?;
    let mut command = env.command(sdk.join("emulator/emulator"));
    command
        .args(["-avd", name, "-port", &port.to_string()])
        .args(["-no-window", "-no-audio", "-no-boot-anim", "-no-snapshot"])
        .args(["-gpu", &device.gpu, "-memory", "2048"]);
    if device.gpu == "host" {
        command.args(["-accel", "on", "-cores", "2", "-show-kernel"]);
        // Intel macOS lacks native GLES 3.1. API 34 can use the host's GL
        // path without silently substituting software Vulkan.
        if device.api == "34" {
            command.args(["-feature", "-Vulkan"]);
        }
    }
    command
        .env("ANDROID_AVD_HOME", home.join(".android/avd"))
        .stderr(output.try_clone()?)
        .stdout(output);
    let emulator = owned
        .emulator
        .insert(Group::spawn(&mut command).context("starting the emulator")?);
    cancel
        .guard(boot(env, adb, emulator, name, display))
        .await?;
    log.mark("boot_end");
    let info = cancel
        .guard(async { Ok(adb.shell("dumpsys SurfaceFlinger").await?) })
        .await?;
    let renderer = info
        .lines()
        .find(|line| line.contains("GLES:"))
        .unwrap_or_default()
        .trim();
    log.line(format!("Renderer: {renderer}"));
    let software = ["swiftshader", "llvmpipe", "lavapipe", "software"];
    let renderer = renderer.to_lowercase();
    ensure!(
        device.gpu != "host"
            || !renderer.is_empty() && !software.iter().any(|name| renderer.contains(name)),
        "the emulator does not render on the host's GPU"
    );
    log.note(format!("Booted {} {name}", adb.serial.as_deref().unwrap()));

    let apk = super::apk::path(session.sources);
    let apk = apk.to_str().context("unexpected APK path")?;
    cancel
        .guard(async {
            adb.run(&["install", "-t", apk], 120)
                .await
                .context("adb install failed")
        })
        .await?;
    log.mark("installed");
    let mut shown = cancel.guard(show(session, adb, work, capture, owned)).await;
    if shown.as_ref().is_err_and(|error| error.is::<NoFrame>()) {
        log.note("Android disconnected before the first frame. Starting the app once more");
        shown = cancel.guard(show(session, adb, work, capture, owned)).await;
    }
    let mut ended = shown?;
    let reason = cancel.guard(async { Ok(ended.wait().await) }).await?;
    bail!("lost the Android preview: {reason}")
}

async fn create(
    env: &Env,
    sdk: &Path,
    home: &Path,
    name: &str,
    device: &tools::Virtual,
    (width, height): (u32, u32),
) -> Result<()> {
    let android = home.join(".android");
    let avds = android.join("avd");
    let avd = avds.join(format!("{name}.avd"));
    fs::create_dir_all(&avds)?;
    // Decline the custom hardware profile.
    let answer = home.join("answer");
    fs::write(&answer, "no\n")?;
    let mut command = env.command(tools::avdmanager(sdk));
    command
        .args([
            "create",
            "avd",
            "-n",
            name,
            "-k",
            &device.image(),
            "-d",
            "pixel_6",
            "-p",
        ])
        .arg(&avd)
        .env("ANDROID_USER_HOME", &android)
        .env("ANDROID_SDK_HOME", home)
        .env("ANDROID_AVD_HOME", &avds)
        .env("ANDROID_EMULATOR_HOME", &android)
        .stdin(File::open(answer)?);
    capture(command, Duration::from_secs(120))
        .await
        .context("avdmanager failed")?;
    // Size the virtual display itself for the stage.
    let config = avd.join("config.ini");
    let skin = format!("{width}x{height}");
    let geometry = [
        ("hw.lcd.width", width.to_string()),
        ("hw.lcd.height", height.to_string()),
        ("hw.lcd.density", DENSITY.to_string()),
        ("skin.name", skin.clone()),
        ("skin.path", skin),
    ];
    let mut text = String::new();
    for line in fs::read_to_string(&config)
        .context("missing AVD configuration")?
        .lines()
    {
        let key = line.split('=').next().unwrap().trim();
        if geometry.iter().all(|(name, _)| *name != key) {
            text += &format!("{line}\n");
        }
    }
    for (key, value) in geometry {
        text += &format!("{key}={value}\n");
    }
    fs::write(config, text)?;
    let pointer = format!("path={}\ntarget=android-{}\n", avd.display(), device.api);
    fs::write(avds.join(format!("{name}.ini")), pointer)?;
    Ok(())
}

/// The density of the display: `SCALE` pixels per dp.
const DENSITY: u32 = SCALE * 160;

/// The display for a stage, in pixels: 16 dp more across and 176 dp more
/// down, for the system bars, so 1008 × 1104 for the default stage. A
/// smaller stage keeps that display, which is known to work.
fn display(stage: Stage) -> (u32, u32) {
    let (width, height) = stage.pixels();
    let (width, height) = (width + 16 * SCALE, height + 176 * SCALE);
    (width.max(1008), height.max(1104))
}

async fn boot(
    env: &Env,
    adb: &Adb<'_>,
    emulator: &mut Group,
    name: &str,
    (width, height): (u32, u32),
) -> Result<()> {
    let limit = env
        .get("WHIT_ANDROID_BOOT_SECONDS")
        .and_then(|text| text.parse().ok())
        .unwrap_or(300);
    let deadline = Instant::now() + Duration::from_secs(limit);
    loop {
        // The device is offline at first.
        let booted = adb.shell("getprop sys.boot_completed").await;
        // Without our emulator, that reply came from another one.
        ensure!(
            emulator.exited().is_none(),
            "the emulator quit during its boot"
        );
        if booted.is_ok_and(|value| value == "1") {
            break;
        }
        ensure!(
            Instant::now() < deadline,
            "the emulator did not boot within {limit}s"
        );
        sleep(Duration::from_secs(1)).await;
    }
    let mut actual = String::new();
    for property in ["ro.boot.qemu.avd_name", "ro.kernel.qemu.avd_name"] {
        if actual.is_empty() {
            actual = adb.shell(&format!("getprop {property}")).await?;
        }
    }
    if actual.is_empty() {
        let reply = adb.run(&["emu", "avd", "name"], 10).await?;
        actual = reply.lines().next().unwrap_or_default().to_owned();
    }
    ensure!(
        actual == name && emulator.exited().is_none(),
        "another emulator answered on our port"
    );
    for command in [
        "input keyevent KEYCODE_WAKEUP".into(),
        "wm dismiss-keyguard".into(),
        "settings put system screen_off_timeout 1800000".into(),
        "wm user-rotation lock 0".into(),
        format!("wm size {width}x{height}"),
        format!("wm density {DENSITY}"),
    ] {
        adb.shell(&command)
            .await
            .with_context(|| format!("{command} failed"))?;
    }
    Ok(())
}

/// Start the app and publish it once it has sent a frame.
async fn show(
    session: &Session<'_>,
    adb: &Adb<'_>,
    work: &Path,
    capture: &str,
    owned: &mut Owned,
) -> Result<Ended> {
    let token = &random_hex(16)?;
    let result = async {
        adb.shell(&format!("am force-stop {PACKAGE}")).await?;
        adb.shell("wm dismiss-keyguard").await?;
        adb.shell(&format!("run-as {PACKAGE} rm -f files/bounds"))
            .await?;
        if let Some(forward) = owned.forward.take() {
            adb.run(&["forward", "--remove", &forward], 10).await?;
        }
        // CI replaces the Activity once before input and once during a drag.
        let recreate = session.smoke && session.env.flag("WHIT_TEST_RECREATE");
        // Stories checked both when it read stories.toml, so neither has a
        // character that the shell of the device would read.
        let device = session.sources.device();
        let start = format!(
            "am start -W -n {PACKAGE}/.StoryActivity --es session {token} --es capture {capture} \
             --ez recreate {recreate} --es locale {} --es timezone {} \
             --ei stageWidth {} --ei stageHeight {}",
            device.locale,
            device.timezone,
            session.sources.stage.width,
            session.sources.stage.height
        );
        adb.run(&["shell", &start], 60).await?;
        session.log.mark("launched");
        let mut text = String::new();
        let mut endpoint = None;
        for _ in 0..120 {
            text = adb.file("bounds").await;
            if let Some(([_, _, width, height], name)) = view(&text)
                && (width, height) == session.sources.stage.pixels()
            {
                endpoint = Some(format!("localabstract:{name}"));
                break;
            }
            sleep(Duration::from_millis(250)).await;
        }
        let (width, height) = session.sources.stage.pixels();
        let endpoint =
            endpoint.with_context(|| format!("no {width}x{height} Compose view: {text}"))?;
        let stories = adb.file("stories.json").await;
        let socket = work.join(format!("stage-{}.sock", random_hex(4)?));
        let forward = format!("localfilesystem:{}", socket.display());
        adb.run(&["forward", "--no-rebind", &forward, &endpoint], 20)
            .await?;
        owned.forward = Some(forward);
        let (source, ended) =
            connect(UnixStream::connect(socket)?, token, session.sources.stage).await?;
        owned.source = Some(Arc::clone(&source));
        session.publish(source, Ok(stories))?;
        Ok(ended)
    };
    let result = result.await;
    if result.is_err() {
        diagnose(session, adb, token).await;
    }
    result
}

async fn diagnose(session: &Session<'_>, adb: &Adb<'_>, token: &str) {
    let windows = adb
        .shell("dumpsys window windows")
        .await
        .unwrap_or_default();
    let log = adb
        .run(
            &["logcat", "-d", "-s", "AndroidRuntime:E", "WhitStory:I"],
            20,
        )
        .await;
    let log = log.unwrap_or_default();
    let focus = windows
        .lines()
        .filter(|row| row.contains("mCurrentFocus=") || row.contains("mFocusedApp="));
    let log: Vec<_> = log.lines().collect();
    for line in focus.chain(log[log.len().saturating_sub(16)..].iter().copied()) {
        session.log.line(line.replace(token, "<session>"));
    }
}

#[cfg(test)]
mod tests;
