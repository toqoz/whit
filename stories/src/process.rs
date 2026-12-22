//! Child processes in groups of their own. Ctrl+C reaches only this process,
//! which then decides the order in which everything stops.
use rustix::{
    io::Errno,
    process::{Pid, Signal, kill_process_group, test_kill_process_group},
};
use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    fmt, io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader},
    process::{Child, Command},
    sync::watch,
    time::{Instant, sleep, timeout},
};

/// The environment for every tool, taken once and passed explicitly.
#[derive(Clone, Default)]
pub struct Env(BTreeMap<OsString, OsString>);

impl Env {
    pub fn current() -> Self {
        Self(std::env::vars_os().collect())
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.0
            .get(OsStr::new(name))?
            .to_str()
            .filter(|value| !value.is_empty())
    }

    pub fn path(&self, name: &str) -> Option<PathBuf> {
        let value = self.0.get(OsStr::new(name))?;
        (!value.is_empty()).then(|| value.into())
    }

    pub fn flag(&self, name: &str) -> bool {
        self.get(name) == Some("1")
    }

    pub fn set(&mut self, name: &str, value: impl Into<OsString>) {
        self.0.insert(name.into(), value.into());
    }

    pub fn remove(&mut self, name: &str) -> Option<PathBuf> {
        self.0.remove(OsStr::new(name)).map(PathBuf::from)
    }

    pub fn home(&self) -> Option<PathBuf> {
        self.path("HOME").filter(|path| path.is_absolute())
    }

    pub fn which(&self, program: &str) -> Option<PathBuf> {
        if program.contains('/') {
            return Some(program.into()).filter(|path: &PathBuf| executable(path));
        }
        std::env::split_paths(self.0.get(OsStr::new("PATH"))?)
            .map(|dir| dir.join(program))
            .find(|path| executable(path))
    }

    /// A command that is found on our PATH, reads nothing and dies with us.
    pub fn command(&self, program: impl AsRef<OsStr>) -> Command {
        let program = program.as_ref();
        let found = program.to_str().and_then(|name| self.which(name));
        let mut command = Command::new(found.as_deref().map_or(program, Path::as_os_str));
        command
            .env_clear()
            .envs(&self.0)
            .stdin(Stdio::null())
            .process_group(0)
            .kill_on_drop(true);
        command
    }

    /// The trimmed output of a read-only query, or nothing if it failed.
    pub async fn probe(&self, program: impl AsRef<OsStr>, args: &[&str]) -> Option<String> {
        let mut command = self.command(program);
        command.args(args);
        let output = capture(command, Duration::from_secs(15)).await.ok()?;
        Some(
            format!("{}{}", output.stdout, output.stderr)
                .trim()
                .to_owned(),
        )
    }
}

pub fn executable(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

#[derive(Debug)]
pub enum Failure {
    Start(io::Error),
    Timeout(Duration),
    Exit { code: Option<i32>, stderr: String },
}

impl Failure {
    pub fn code(&self) -> Option<i32> {
        match self {
            Self::Exit { code, .. } => *code,
            _ => None,
        }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Start(error) => write!(f, "could not start: {error}"),
            Self::Timeout(limit) => write!(f, "timed out after {}s", limit.as_secs()),
            Self::Exit { code, stderr } => {
                match code {
                    Some(code) => write!(f, "exit {code}")?,
                    None => write!(f, "stopped by a signal")?,
                }
                match stderr.trim() {
                    "" => Ok(()),
                    text => write!(f, ": {text}"),
                }
            }
        }
    }
}

impl std::error::Error for Failure {}

pub struct Output {
    pub stdout: String,
    pub stderr: String,
}

pub async fn capture(mut command: Command, limit: Duration) -> Result<Output, Failure> {
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut group = Group::spawn(&mut command).map_err(Failure::Start)?;
    let (mut stdout, mut stderr) = (vec![], vec![]);
    let mut out = group.child.stdout.take().unwrap();
    let mut err = group.child.stderr.take().unwrap();
    // Reap the leader last. Until then the group is ours, so dropping it on a
    // timeout also kills a child that kept the output open.
    let finished = timeout(limit, async {
        tokio::try_join!(out.read_to_end(&mut stdout), err.read_to_end(&mut stderr))?;
        group.wait().await
    });
    let status = finished
        .await
        .map_err(|_| Failure::Timeout(limit))?
        .map_err(Failure::Start)?;
    let text = |bytes: Vec<u8>| String::from_utf8_lossy(&bytes).into_owned();
    if status.success() {
        Ok(Output {
            stdout: text(stdout),
            stderr: text(stderr),
        })
    } else {
        Err(Failure::Exit {
            code: status.code(),
            stderr: text(stderr),
        })
    }
}

/// Pass on each line until the stream closes.
pub async fn lines(stream: impl AsyncRead + Unpin, mut each: impl FnMut(&str)) {
    let mut reader = BufReader::new(stream);
    let mut line = vec![];
    while matches!(reader.read_until(b'\n', &mut line).await, Ok(n) if n > 0) {
        each(String::from_utf8_lossy(&line).trim_end());
        line.clear();
    }
}

/// A process and everything it starts, unless that opts out.
pub struct Group {
    pub child: Child,
    id: Pid,
    reaped: bool,
}

impl Group {
    pub fn spawn(command: &mut Command) -> io::Result<Self> {
        let child = command.spawn()?;
        let id = Pid::from_raw(child.id().unwrap() as i32).unwrap();
        Ok(Self {
            child,
            id,
            reaped: false,
        })
    }

    pub fn id(&self) -> i32 {
        self.id.as_raw_nonzero().get()
    }

    pub async fn wait(&mut self) -> io::Result<std::process::ExitStatus> {
        let status = self.child.wait().await?;
        self.reaped = true;
        Ok(status)
    }

    pub fn exited(&mut self) -> Option<std::process::ExitStatus> {
        let status = self.child.try_wait().ok().flatten();
        self.reaped |= status.is_some();
        status
    }

    /// Stop the whole group. True only if it is known to be gone.
    pub async fn stop(&mut self) -> bool {
        let id = self.id;
        stop(
            |signal| match signal {
                Some(signal) => kill_process_group(id, signal),
                None => test_kill_process_group(id),
            },
            || self.exited().is_some(),
        )
        .await
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        // Until the leader is reaped, nobody else can own this group ID. It may
        // have exited already and left a child behind.
        if !self.reaped {
            let _ = kill_process_group(self.id, Signal::KILL);
        }
    }
}

async fn stop(
    mut signal: impl FnMut(Option<Signal>) -> Result<(), Errno>,
    mut reap: impl FnMut() -> bool,
) -> bool {
    let mut reaped = reap();
    for (kind, seconds) in [(Signal::TERM, 8), (Signal::KILL, 4)] {
        let deadline = Instant::now() + Duration::from_secs(seconds);
        let mut next = signal(Some(kind));
        // A refused signal must not skip the teardown of other groups.
        if next.is_err_and(|error| error != Errno::SRCH) {
            return false;
        }
        loop {
            reaped |= reap();
            if next == Err(Errno::SRCH) {
                if reaped {
                    return true;
                }
                next = Ok(());
            }
            if Instant::now() >= deadline {
                break;
            }
            sleep(Duration::from_millis(50)).await;
            next = signal(None);
        }
        // macOS can deny a query after accepting a signal. That proves
        // neither that the group is gone nor that it is still ours.
        if next.is_err() {
            return false;
        }
    }
    false
}

/// Asks everything started for one session to stop.
#[derive(Clone)]
pub struct Cancel(watch::Receiver<bool>);

#[derive(Clone)]
pub struct Canceller(watch::Sender<bool>);

pub fn cancellation() -> (Canceller, Cancel) {
    let (sender, receiver) = watch::channel(false);
    (Canceller(sender), Cancel(receiver))
}

impl Canceller {
    pub fn cancel(&self) {
        self.0.send_replace(true);
    }
}

#[derive(Debug)]
pub struct Cancelled;

impl fmt::Display for Cancelled {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("stopped")
    }
}

impl std::error::Error for Cancelled {}

impl Cancel {
    pub fn is_cancelled(&self) -> bool {
        *self.0.borrow()
    }

    pub async fn wait(&self) {
        let _ = self.0.clone().wait_for(|cancelled| *cancelled).await;
    }

    /// Give up on work that owns nothing yet, killing its processes.
    pub async fn guard<T>(
        &self,
        work: impl Future<Output = anyhow::Result<T>>,
    ) -> anyhow::Result<T> {
        tokio::select! {
            biased;
            () = self.wait() => Err(Cancelled.into()),
            result = work => result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    async fn replay(replies: &[Result<(), Errno>]) -> (bool, Vec<Option<Signal>>) {
        let mut replies: VecDeque<_> = replies.to_vec().into();
        let last = *replies.back().unwrap();
        let mut sent = vec![];
        let gone = stop(
            |signal| {
                sent.push(signal);
                replies.pop_front().unwrap_or(last)
            },
            || true,
        )
        .await;
        (gone, sent)
    }

    #[tokio::test(start_paused = true)]
    async fn a_denied_query_is_not_proof_of_exit() {
        let (gone, sent) = replay(&[Ok(()), Err(Errno::PERM), Err(Errno::SRCH)]).await;
        assert!(gone);
        assert_eq!(sent, [Some(Signal::TERM), None, None]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_denied_signal_reports_incomplete_cleanup() {
        assert_eq!(
            replay(&[Err(Errno::PERM)]).await,
            (false, vec![Some(Signal::TERM)])
        );
    }

    #[tokio::test(start_paused = true)]
    async fn an_unconfirmed_group_is_not_signalled_again() {
        let (gone, sent) = replay(&[Ok(()), Err(Errno::PERM)]).await;
        assert!(!gone);
        assert_eq!(sent.iter().flatten().count(), 1);
    }

    #[tokio::test]
    async fn stops_descendants_that_ignore_the_first_signal() {
        let env = Env::current();
        let mut command = env.command("sh");
        command
            .args([
                "-c",
                "trap '' TERM; (trap '' TERM; sleep 60) & echo ready; wait; sleep 60",
            ])
            .stdout(Stdio::piped());
        let mut group = Group::spawn(&mut command).unwrap();
        let mut out = BufReader::new(group.child.stdout.take().unwrap());
        out.read_line(&mut String::new()).await.unwrap();
        assert!(group.stop().await);
        assert_eq!(test_kill_process_group(group.id), Err(Errno::SRCH));
    }

    #[tokio::test]
    async fn a_timeout_kills_what_a_finished_process_left_behind() {
        let env = Env::current();
        let dir = tempfile::tempdir().unwrap();
        let alive = dir.path().join("alive");
        let mut command = env.command("sh");
        // The child keeps our pipe, so its output never ends.
        command
            .args(["-c", "(sleep 1; echo > \"$1\"; sleep 60) & exit 0", "sh"])
            .arg(&alive);
        let result = capture(command, Duration::from_millis(300)).await;
        assert!(matches!(result, Err(Failure::Timeout(_))));
        sleep(Duration::from_millis(1500)).await;
        assert!(!alive.exists());
    }

    #[tokio::test]
    async fn a_timeout_or_cancellation_kills_the_group() {
        let env = Env::current();
        let dir = tempfile::tempdir().unwrap();
        let pid = dir.path().join("pid");
        let command = || {
            let mut command = env.command("sh");
            command
                .args(["-c", "sleep 60 & echo $! > \"$1\"; wait", "sh"])
                .arg(&pid);
            command
        };
        let gone = async || {
            let id: i32 = std::fs::read_to_string(&pid)
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            for _ in 0..100 {
                let state = std::fs::read_to_string(format!("/proc/{id}/stat")).unwrap_or_default();
                if state.is_empty() || state.contains(") Z ") {
                    return true;
                }
                sleep(Duration::from_millis(20)).await;
            }
            false
        };
        let result = capture(command(), Duration::from_millis(300)).await;
        assert!(matches!(result, Err(Failure::Timeout(_))));
        if cfg!(target_os = "linux") {
            assert!(gone().await);
        }
        let (canceller, cancel) = cancellation();
        let work = cancel.guard(async { Ok(capture(command(), Duration::from_secs(60)).await?) });
        let (result, ()) = tokio::join!(work, async {
            sleep(Duration::from_millis(300)).await;
            canceller.cancel();
        });
        assert!(result.err().unwrap().is::<Cancelled>());
        if cfg!(target_os = "linux") {
            assert!(gone().await);
        }
    }
}
