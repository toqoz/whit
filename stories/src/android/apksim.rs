//! One private, headless apksim process.
use super::{PACKAGE, connect, show_tail, view};
use crate::{
    bridge::Source,
    process::{Env, Failure, Group, capture},
    report::Reporter,
    session::{Cleanup, Ending, Session, Trace, caught},
    stage::{self, SCALE, Stage},
    viewer::random_hex,
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs::{self, File},
    io,
    os::unix::{
        fs::{FileTypeExt, MetadataExt},
        net::UnixStream,
    },
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::time::{Instant, sleep, timeout};

/// apksim's exit status when it ends the app as unresponsive.
const ANR: i32 = 3;

/// The display of the profile, in pixels. The largest stage fills it.
const DISPLAY: (u32, u32) = (stage::MAX.width * SCALE, stage::MAX.height * SCALE);

/// Where apksim commits the view for this display: in its center.
fn committed(stage: Stage) -> [u32; 4] {
    let (width, height) = stage.pixels();
    [
        (DISPLAY.0 - width) / 2,
        (DISPLAY.1 - height) / 2,
        width,
        height,
    ]
}

fn profile(locale: &str) -> String {
    serde_json::json!({
        "name": "whit", "width": DISPLAY.0, "height": DISPLAY.1, "densityDpi": SCALE * 160, "locale": locale,
        "night": false, "fontScale": 1.0, "refreshRate": 60, "apiLevel": 37, "systemBars": false,
    })
    .to_string()
}

/// A socket that apksim created outside its own directory.
struct Socket {
    path: PathBuf,
    device: u64,
    inode: u64,
}

impl Socket {
    fn own(path: &str) -> Result<Self> {
        let info = fs::symlink_metadata(path)?;
        let ours = info.uid() == rustix::process::getuid().as_raw() && info.file_type().is_socket();
        ensure!(ours, "expected a socket that we own");
        Ok(Self {
            path: path.into(),
            device: info.dev(),
            inode: info.ino(),
        })
    }

    /// Never delete another process's replacement or follow a symlink.
    fn remove(&self) -> bool {
        match fs::symlink_metadata(&self.path) {
            Ok(info) if (info.dev(), info.ino()) == (self.device, self.inode) => {
                fs::remove_file(&self.path).is_ok()
            }
            Ok(_) => false,
            Err(error) => error.kind() == io::ErrorKind::NotFound,
        }
    }
}

/// apksim maps Android's abstract sockets to private names on macOS. Only the
/// process that owns this instance's control socket can be our app.
fn mac_socket(table: &str, root: &Path) -> Result<String> {
    let mut processes: Vec<(&str, Vec<&str>)> = vec![];
    for row in table.lines() {
        if let Some(pid) = row.strip_prefix('p') {
            processes.push((pid, vec![]));
        } else if let (Some(name), Some((_, names))) = (row.strip_prefix('n'), processes.last_mut())
        {
            names.push(name);
        }
    }
    let control = root.join("control.sock");
    let mut matches: Vec<&str> = vec![];
    for (pid, names) in &processes {
        if names.iter().any(|name| Path::new(name) == control) {
            matches.extend(names.iter().copied().filter(|name| {
                name.strip_prefix(&format!("/tmp/ds-abs-{pid}-"))
                    .and_then(|rest| rest.strip_suffix(".sock"))
                    .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_hexdigit()))
            }));
        }
    }
    let [path] = matches[..] else {
        bail!("expected exactly one app socket for this apksim process");
    };
    Ok(path.to_owned())
}

#[derive(Default)]
struct Owned {
    app: Option<Group>,
    socket: Option<Socket>,
    source: Option<Arc<Source>>,
}

pub async fn run(session: &Session<'_>, work: &Path) -> Result<Ending> {
    let runs = session
        .env
        .home()
        .context("no home directory")?
        .join(".apksim/run");
    fs::create_dir_all(&runs)?;
    let instance = tempfile::Builder::new().prefix("whit-").tempdir_in(runs)?;
    let token = random_hex(16)?;
    let log = work.join("app.log");
    let mut owned = Owned::default();
    let result = caught(start(
        session,
        work,
        &log,
        instance.path(),
        &token,
        &mut owned,
    ))
    .await;
    if let Err(error) = &result
        && !error.is::<crate::process::Cancelled>()
    {
        show_tail(session, &log, Some(&token));
    }

    if let Some(source) = &owned.source {
        source.close().await;
    }
    let mut ok = true;
    if let Some(mut app) = owned.app {
        // An app that was connected ends by itself once we hang up.
        if owned.source.is_some() {
            let _ = timeout(Duration::from_secs(2), app.wait()).await;
        }
        ok = app.stop().await;
    }
    ok &= owned.socket.is_none_or(|socket| ok && socket.remove());
    ok &= instance.close().is_ok();
    let cleanup = Some(Cleanup {
        ok,
        retained: false,
    });
    Ok(Ending {
        result,
        cleanup,
        trace: Trace::default(),
    })
}

async fn start(
    session: &Session<'_>,
    work: &Path,
    log: &Path,
    root: &Path,
    token: &str,
    owned: &mut Owned,
) -> Result<()> {
    let Session { env, cancel, .. } = session;
    let capture = env.get("WHIT_CAPTURE").unwrap_or("layer");
    ensure!(
        ["layer", "pixel"].contains(&capture),
        "expected WHIT_CAPTURE=layer or pixel"
    );
    let profile = work.join("profile.json");
    let device = session.sources.device();
    let stage = session.sources.stage;
    fs::write(&profile, self::profile(&device.locale))?;
    session.log.mark("boot_start");
    let output = File::create(log)?;
    let mut command = env.command("android");
    command
        .args(["--no-metrics", "apksim", "--"])
        .arg(super::apk::path(session.sources))
        .arg("--instance")
        .arg(root.file_name().unwrap())
        .arg("--profile")
        .arg(&profile)
        .args(["--headless", "--no-webview", "--renderer", "gpu"])
        .args(["--activity", "dev.whit.stories.StoryActivity", "--"])
        .args(["--es", "session", token, "--es", "capture", capture])
        .args(["--ez", "portableColors", "true"])
        .args([
            "--es",
            "locale",
            &device.locale,
            "--es",
            "timezone",
            &device.timezone,
        ])
        .args(["--ei", "stageWidth", &stage.width.to_string()])
        .args(["--ei", "stageHeight", &stage.height.to_string()])
        .env("ANDROID_CLI_APKSIM", "1")
        .stderr(output.try_clone()?)
        .stdout(output);
    let app = owned
        .app
        .insert(Group::spawn(&mut command).context("starting apksim")?);
    let files = root.join("data/data").join(PACKAGE).join("files");
    let endpoint = cancel
        .guard(endpoint(
            env,
            session.log,
            log,
            app,
            root,
            &files,
            session.sources.stage,
        ))
        .await?;
    session.log.mark("boot_end");
    if !endpoint.starts_with('@') {
        owned.socket = Some(Socket::own(&endpoint)?);
    }
    session.log.note(format!(
        "Booted apksim {}",
        root.file_name().unwrap().display()
    ));
    let (source, mut ended) = cancel
        .guard(connect(open(&endpoint)?, token, session.sources.stage))
        .await?;
    owned.source = Some(Arc::clone(&source));
    session.publish(source, fs::read_to_string(files.join("stories.json")))?;
    let reason = cancel.guard(async { Ok(ended.wait().await) }).await?;
    bail!("lost the Android preview: {reason}")
}

/// Wait for the app's first commit and find its socket. The marks time the
/// steps for `--benchmark`.
async fn endpoint(
    env: &Env,
    log: &Reporter,
    app_log: &Path,
    app: &mut Group,
    root: &Path,
    files: &Path,
    stage: Stage,
) -> Result<String> {
    let bounds = files.join("bounds");
    // Allow the CLI to fetch its pack on first use.
    let deadline = Instant::now() + Duration::from_secs(180);
    // The app's warm-up touch, which can keep its main thread busy.
    let warmup = || {
        for step in ["warmup", "warmed"] {
            if files.join(step).is_file() {
                log.mark(step);
            }
        }
    };
    while !bounds.is_file() {
        warmup();
        if let Some(status) = app.exited() {
            warmup();
            // apksim exits with 3 when it ends an unresponsive app.
            if status.code() == Some(ANR) {
                log.mark("anr");
                // Where the main thread was, for a report of a busy Mac.
                if let Some(anr) = unresponsive(app_log) {
                    log.note(format!("apksim found the app unresponsive: {anr}"));
                }
            } else {
                log.mark("exited");
            }
            bail!("apksim stopped before it showed a view ({status})");
        }
        ensure!(
            Instant::now() < deadline,
            "apksim showed no view. Check its renderer and EGL"
        );
        sleep(Duration::from_millis(25)).await;
    }
    warmup();
    log.mark("bounds");
    let text = fs::read_to_string(bounds)?;
    let Some((_, name)) = view(&text).filter(|(at, _)| *at == committed(stage)) else {
        bail!("unexpected Compose bounds or endpoint");
    };
    if cfg!(target_os = "linux") {
        return Ok(format!("@{name}"));
    }
    let mut command = env.command("lsof");
    command.args(["-n", "-a", "-g", &app.id().to_string(), "-U", "-Fpn"]);
    let table = capture(command, Duration::from_secs(5)).await;
    log.mark(match table {
        Ok(_) => "lsof",
        Err(Failure::Timeout(_)) => "lsof_timeout",
        Err(_) => "lsof_failed",
    });
    mac_socket(&table.context("lsof failed")?.stdout, root)
}

/// apksim's own line about an ANR, such as `process=dev.whit.stories
/// waited_ms=5001 main_top=dev.whit.stories.StoryActivity…`.
fn unresponsive(log: &Path) -> Option<String> {
    let text = fs::read(log).ok()?;
    String::from_utf8_lossy(&text)
        .lines()
        .rev()
        .find_map(|line| line.strip_prefix("DROIDSIM-RUN anr "))
        .map(str::to_owned)
}

fn open(endpoint: &str) -> io::Result<UnixStream> {
    #[cfg(target_os = "linux")]
    if let Some(name) = endpoint.strip_prefix('@') {
        use std::os::{linux::net::SocketAddrExt, unix::net::SocketAddr};
        return UnixStream::connect_addr(&SocketAddr::from_abstract_name(name)?);
    }
    UnixStream::connect(endpoint)
}

#[cfg(test)]
mod tests;
