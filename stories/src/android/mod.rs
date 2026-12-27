//! Build the Compose app, run it and connect it to the viewer.
pub mod apk;
mod apksim;
mod emulator;
pub mod tools;

use crate::{
    Android,
    bridge::{self, Ended, Source},
    session::{Ending, Session, Trace},
    stage::Stage,
};
use anyhow::{Context, Result, bail};
use std::{
    fs,
    io::{self, Write},
    net::Shutdown,
    os::unix::net::UnixStream,
    path::Path,
    sync::Arc,
    time::Duration,
};
use tokio::time::timeout;

const PACKAGE: &str = "dev.whit.stories";

/// `built` says that the caller has just prepared the APK.
pub async fn run(session: &Session<'_>, runtime: Android, built: bool) -> Ending {
    let attempt = async {
        let work = tempfile::Builder::new().prefix("whit-android-").tempdir()?;
        if !built {
            apk::prepare(session.env, session.cancel, session.sources).await?;
        }
        match runtime {
            Android::Apksim => apksim::run(session, work.path()).await,
            Android::Emulator => emulator::run(session, work.path()).await,
        }
    };
    attempt.await.unwrap_or_else(|error| Ending {
        result: Err(error),
        cleanup: None,
        trace: Trace::default(),
    })
}

/// The position of the committed view and the name of the app's socket.
fn view(text: &str) -> Option<([u32; 4], &str)> {
    let mut fields = text.split_ascii_whitespace();
    let mut number = || fields.next()?.parse().ok();
    let bounds = [number()?, number()?, number()?, number()?];
    let name = fields.next().filter(|_| fields.next().is_none())?;
    let id = name.strip_prefix("whit_")?;
    let valid = id.len() == 36
        && id
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f' | b'-'));
    valid.then_some((bounds, name))
}

/// Hangs up both directions, even while the frame reader has the other half.
struct Controls(UnixStream);

impl Write for Controls {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.write(data)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

impl Drop for Controls {
    fn drop(&mut self) {
        let _ = self.0.shutdown(Shutdown::Both);
    }
}

/// No page has seen the app yet, so it may be started once more.
#[derive(Debug)]
struct NoFrame;

impl std::fmt::Display for NoFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the app sent no frame")
    }
}

impl std::error::Error for NoFrame {}

/// Identify ourselves and wait for a complete frame. An open socket does not
/// imply a visible app.
async fn connect(
    mut stream: UnixStream,
    token: &str,
    stage: Stage,
) -> Result<(Arc<Source>, Ended)> {
    writeln!(stream, "{token}").context(NoFrame)?;
    let pixels = stream.try_clone()?;
    let (source, ended) = bridge::connect(pixels, Controls(stream), None, stage);
    match timeout(Duration::from_secs(20), source.first_frame()).await {
        Ok(true) => Ok((source, ended)),
        _ => {
            source.close().await;
            bail!(NoFrame)
        }
    }
}

/// Keep the end of a log for the report of a failure.
fn show_tail(session: &Session<'_>, log: &Path, secret: Option<&str>) {
    let text = fs::read(log).unwrap_or_default();
    let text = String::from_utf8_lossy(&text);
    let lines: Vec<_> = text.lines().filter(|line| line.len() < 240).collect();
    for line in &lines[lines.len().saturating_sub(12)..] {
        session.log.line(match secret {
            Some(secret) => line.replace(secret, "<session>"),
            None => (*line).to_owned(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_complete_bounds_and_our_socket_name() {
        let name = format!("whit_{}", "a".repeat(36));
        assert_eq!(
            view(&format!("60 672 960 576 {name}\n")),
            Some(([60, 672, 960, 576], &*name))
        );
        for bad in [
            "60 672 960 576 ../outside".to_owned(),
            format!("672 960 576 {name}"),
            format!("60 672 960 576 {name} x"),
            format!("60 672 960 576 {name}a"),
            format!("60 672 960 -1 {name}"),
            String::new(),
        ] {
            assert_eq!(view(&bad), None, "{bad}");
        }
    }
}
