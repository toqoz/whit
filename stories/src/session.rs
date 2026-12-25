//! One run of the viewer: what each preview gets and how it ends.
use crate::{
    bridge::Source,
    process::{Cancel, Cancelled, Env},
    project::Sources,
    report::Reporter,
    viewer::{Viewer, manifest},
};
use anyhow::{Context, Result, anyhow, ensure};
use futures_util::FutureExt;
use std::{panic::AssertUnwindSafe, sync::Arc};

/// What one platform needs to start its preview.
pub struct Session<'a> {
    pub env: &'a Env,
    pub sources: &'a Sources,
    pub cancel: &'a Cancel,
    pub log: &'a Reporter,
    pub viewer: &'a Viewer,
    pub smoke: bool,
}

impl Session<'_> {
    /// Show the component. The page needs the list before it connects.
    pub fn publish(&self, source: Arc<Source>, stories: std::io::Result<String>) -> Result<()> {
        let mut stories = manifest(&stories.context("the app listed no stories")?)?;
        // Both apps start on the pad, where the host can recognize them. It is
        // of no interest beside your own components.
        if self.sources.project.is_some() {
            stories.retain(|story| story.id != crate::definitions::PAD);
            ensure!(!stories.is_empty(), "no story is for this platform");
            for story in &mut stories {
                let mut entries = self.sources.stories.iter();
                let entry = entries.find(|entry| entry.id == story.id);
                story.component = entry.map(|entry| entry.story.component.clone());
            }
        }
        self.log.mark("ready");
        self.viewer.live(self.log.platform, source, stories);
        self.log.note("Ready");
        Ok(())
    }
}

/// Proof that a preview left nothing behind that it should not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cleanup {
    pub ok: bool,
    /// The device was kept on purpose.
    pub retained: bool,
}

/// What the native side recorded, for a smoke test to check.
#[derive(Default)]
pub struct Trace {
    /// UIKit touches and draws.
    pub guest: String,
    /// The Mac host's log.
    pub host: String,
    /// Android contacts.
    pub contacts: String,
}

pub struct Ending {
    pub result: Result<()>,
    /// None if the preview failed before it owned anything.
    pub cleanup: Option<Cleanup>,
    pub trace: Trace,
}

/// A bug in a session must not leave its device behind.
pub async fn caught(work: impl Future<Output = Result<()>>) -> Result<()> {
    let result = AssertUnwindSafe(work).catch_unwind().await;
    result.unwrap_or_else(|_| Err(anyhow!("the session panicked")))
}

impl Ending {
    /// The session was asked to stop, rather than failing on its own.
    pub fn cancelled(&self) -> bool {
        self.result
            .as_ref()
            .is_err_and(|error| error.is::<Cancelled>())
    }
}
