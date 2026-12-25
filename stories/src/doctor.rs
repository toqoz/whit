//! Check every tool that a session needs, without starting anything.
use crate::{Android, android, ios, process::Env, project::Sources, report::Platform};
use std::collections::BTreeMap;

/// Collects all problems instead of stopping at the first.
pub struct Report {
    group: &'static str,
    /// Set for the doctor command, which also has time for slower checks.
    pub verbose: bool,
    results: BTreeMap<String, (bool, String)>,
}

impl Report {
    pub fn new(group: &'static str, verbose: bool) -> Self {
        Self {
            group,
            verbose,
            results: BTreeMap::new(),
        }
    }

    pub fn check(&mut self, ok: bool, label: impl Into<String>, fix: impl Into<String>) {
        let (label, fix) = (label.into(), fix.into());
        if self.verbose || !ok {
            let mut text = format!(
                "[{}] {}  {label}",
                self.group,
                if ok { "OK" } else { "FAIL" }
            );
            if !ok && !fix.is_empty() {
                text += &format!("\n  Fix: {fix}");
            }
            if self.verbose {
                tell!("{text}");
            } else {
                say!("{text}");
            }
        }
        self.results.insert(label, (ok, fix));
    }

    pub fn ok(&self) -> bool {
        self.results.values().all(|(ok, _)| *ok)
    }

    #[cfg(test)]
    pub async fn collect(check: impl AsyncFnOnce(&mut Self)) -> BTreeMap<String, bool> {
        let mut report = Self::new("test", false);
        check(&mut report).await;
        report
            .results
            .into_iter()
            .map(|(label, (ok, _))| (label, ok))
            .collect()
    }

    #[cfg(test)]
    pub fn failures(&self) -> Vec<&str> {
        self.results
            .iter()
            .filter(|(_, (ok, _))| !ok)
            .map(|(label, _)| &**label)
            .collect()
    }

    #[cfg(test)]
    pub fn has(&self, label: &str) -> bool {
        self.results.contains_key(label)
    }

    #[cfg(test)]
    pub fn fix(&self, label: &str) -> &str {
        &self.results[label].1
    }
}

/// Find Chrome and the test driver's runtime. Returns the browser to use.
async fn browser(env: &mut Env, report: &mut Report) {
    let node = env.probe("node", &["--version"]).await;
    let major = node
        .as_deref()
        .and_then(|text| text.strip_prefix('v')?.split('.').next()?.parse().ok());
    report.check(
        major.is_some_and(|major: u32| major >= 22),
        format!("Node {}", node.as_deref().unwrap_or("missing")),
        "Install Node.js 22+ with npm for --smoke",
    );
    report.check(
        env.which("npm").is_some(),
        "npm",
        "Install npm for the temporary Playwright driver",
    );
    let chrome = env.path("CHROMIUM_PATH").or_else(|| {
        [
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            "google-chrome",
            "chromium",
            "chromium-browser",
        ]
        .iter()
        .find_map(|name| env.which(name))
    });
    let label = chrome
        .as_ref()
        .map_or_else(String::new, |path| format!(" ({})", path.display()));
    report.check(
        chrome.as_deref().is_some_and(crate::process::executable),
        format!("Chrome / Chromium{label}"),
        "Install Chrome or set CHROMIUM_PATH to the browser executable",
    );
    if let Some(chrome) = chrome {
        env.set("CHROMIUM_PATH", chrome);
    }
}

/// Report all failures and return only the platforms that can start.
pub async fn diagnose(
    env: &mut Env,
    sources: &Sources,
    platforms: &[Platform],
    runtime: Android,
    verbose: bool,
    smoke: bool,
) -> Vec<Platform> {
    if smoke || sources.project.is_some() {
        let mut report = Report::new("shared", verbose);
        if sources.project.is_some() {
            report.check(
                env.which("cargo").is_some(),
                "Cargo",
                "Install Rust from https://rustup.rs to build your stories",
            );
        }
        if smoke {
            browser(env, &mut report).await;
        }
        if !report.ok() {
            // Still list every other problem before giving up.
            for &platform in platforms {
                check(env, sources, platform, runtime, verbose).await;
            }
            return vec![];
        }
    }
    let mut ready = vec![];
    for &platform in platforms {
        if check(env, sources, platform, runtime, verbose).await {
            ready.push(platform);
        }
    }
    ready
}

async fn check(
    env: &mut Env,
    sources: &Sources,
    platform: Platform,
    runtime: Android,
    verbose: bool,
) -> bool {
    let mut report = Report::new(platform.name(), verbose);
    match platform {
        Platform::Ios if !cfg!(target_os = "macos") => {
            report.check(
                false,
                "iOS requires macOS",
                "Use a Mac or pass --only android",
            );
        }
        Platform::Ios => ios::tools::check(env, &mut report).await,
        Platform::Android => android::tools::check(env, sources, runtime, &mut report).await,
    }
    report.ok()
}
