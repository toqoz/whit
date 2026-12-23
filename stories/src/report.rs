//! What one preview tells the terminal and the startup comparison.
use std::{
    collections::VecDeque,
    fmt::Display,
    sync::{Arc, Mutex},
};
use tokio::time::Instant;

/// Print to stdout, or go on if nobody can read it. `println!` would panic
/// once the terminal has closed, in the middle of stopping a device.
macro_rules! tell {
    ($($text:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stdout(), $($text)*);
    }};
}

/// Like `tell!`, for everything that is not a result.
macro_rules! say {
    ($($text:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), $($text)*);
    }};
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, clap::ValueEnum)]
pub enum Platform {
    Ios,
    Android,
}

impl Platform {
    pub const ALL: [Self; 2] = [Self::Ios, Self::Android];

    pub fn name(self) -> &'static str {
        match self {
            Self::Ios => "ios",
            Self::Android => "android",
        }
    }
}

impl Display for Platform {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// Seconds from the start of a session to each step, in order. Only the
/// first occurrence of a step counts.
pub struct Timings {
    started: Instant,
    marks: Mutex<Vec<(&'static str, f64)>>,
}

impl Timings {
    pub fn start() -> Self {
        Self {
            started: Instant::now(),
            marks: Mutex::default(),
        }
    }

    pub fn mark(&self, step: &'static str) {
        let mut marks = self.marks.lock().unwrap();
        if marks.iter().all(|(name, _)| *name != step) {
            let seconds = self.started.elapsed().as_secs_f64();
            marks.push((step, (seconds * 1000.).round() / 1000.));
        }
    }

    pub fn take(&self) -> Vec<(&'static str, f64)> {
        std::mem::take(&mut self.marks.lock().unwrap())
    }
}

/// Everything a preview prints. A smoke test keeps routine lines for later,
/// so that they appear only if something goes wrong.
#[derive(Clone)]
pub struct Reporter {
    pub platform: Platform,
    quiet: bool,
    tail: Arc<Mutex<VecDeque<String>>>,
    timings: Option<Arc<Timings>>,
}

const TAIL: usize = 25;

impl Reporter {
    pub fn new(platform: Platform, quiet: bool, timings: Option<Arc<Timings>>) -> Self {
        Self {
            platform,
            quiet,
            tail: Arc::default(),
            timings,
        }
    }

    pub fn line(&self, text: impl Display) {
        let text = text.to_string();
        let text = text.trim_end();
        if text.is_empty() {
            return;
        }
        if self.quiet {
            let mut tail = self.tail.lock().unwrap();
            if tail.len() == TAIL {
                tail.pop_front();
            }
            tail.push_back(text.to_owned());
        } else {
            say!("[{}] {text}", self.platform);
        }
    }

    /// A line that matters even in a passing smoke test.
    pub fn note(&self, text: impl Display) {
        say!("[{}] {text}", self.platform);
    }

    pub fn mark(&self, step: &'static str) {
        if let Some(timings) = &self.timings {
            timings.mark(step);
        }
    }

    pub fn failed(&self, error: &anyhow::Error) {
        for line in self.tail.lock().unwrap().drain(..) {
            say!("[{}] {line}", self.platform);
        }
        self.note(format!("Stopped: {error:#}"));
    }
}
