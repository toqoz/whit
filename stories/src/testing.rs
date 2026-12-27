//! Fake tools for tests. Real processes, but no SDK, device or network.
use crate::{
    definitions::Entry,
    process::{Env, cancellation},
    project::Sources,
    report::{Platform, Reporter},
    session::{Ending, Session},
    viewer::Viewer,
};
use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
    sync::Arc,
    time::Duration,
};
use tokio::time::sleep;

/// An Android CLI that offers apksim answers this way. Put it before anything
/// else the fake one does.
pub const APKSIM_HELP: &str = r#"
if [[ "$*" == "--no-metrics apksim --help" ]]; then
    [[ $ANDROID_CLI_APKSIM == 1 ]] || exit 1
    echo "Usage: android apksim [-h]"
    exit
fi"#;

pub struct Tools {
    dir: tempfile::TempDir,
    pub env: Env,
}

impl Tools {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let mut env = Env::default();
        env.set("PATH", format!("{}:/usr/bin:/bin", root.display()));
        env.set("TEST", &root);
        env.set("HOME", root.join("home"));
        Self { dir, env }
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.path().canonicalize().unwrap().join(name)
    }

    /// Unpacked sources, with no app of yours.
    pub fn sources(&self) -> Sources {
        Sources {
            dir: self.path("sources"),
            project: None,
            stories: Arc::new([]),
            stage: Default::default(),
        }
    }

    /// One story of a component without arguments.
    pub fn stories(&self, component: &str) -> Arc<[Entry]> {
        let story = whit_story::wire::Story {
            component: component.into(),
            title: "Default".into(),
            only: None,
            args: vec![],
        };
        let id = "default".into();
        Arc::new([Entry { id, story }])
    }

    pub fn write(&self, name: &str, text: impl AsRef<[u8]>) {
        let path = self.path(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    pub fn read(&self, name: &str) -> String {
        fs::read_to_string(self.path(name)).unwrap_or_default()
    }

    /// Install an executable that any session finds before the real tool. A
    /// child writes it, because another test could start a process while we
    /// have the file open, which would make the file busy.
    /// The Bash of macOS does not stop at a false `[[`, so add `|| exit 1`.
    pub fn script(&self, name: &str, body: &str) {
        self.write(name, "");
        let mut shell = Command::new("sh")
            .args(["-c", r#"cat > "$1" && chmod 755 "$1""#, "sh"])
            .arg(self.path(name))
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let text = format!("#!/bin/bash\nset -eu\n{body}\n");
        shell
            .stdin
            .take()
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap();
        assert!(shell.wait().unwrap().success());
    }

    /// Install a fake Simulator service, without any iPhone.
    pub fn simulator(&self) {
        self.script("xcrun", include_str!("testing/xcrun.sh"));
        self.write("devices", "");
    }

    /// The commands since the last call, without their arguments.
    pub fn calls(&self) -> Vec<String> {
        let calls = self.read("calls");
        self.write("calls", "");
        let name = |line: &str| match line.split_once(' ') {
            Some(("compile", _)) | None => line.to_owned(),
            Some((name, _)) => name.to_owned(),
        };
        calls.lines().map(name).collect()
    }
}

/// How often a command was called.
pub fn count(calls: &[String], name: &str) -> usize {
    calls.iter().filter(|call| *call == name).count()
}

/// One complete frame, as the native side sends it.
pub fn frame() -> Vec<u8> {
    let mut data = [960_u32, 576, 3, 0].map(u32::to_le_bytes).concat();
    data.extend([0; 24]);
    data.extend(b"RLE");
    data
}

/// Stop a session as soon as its preview is live, as a viewer or a smoke test
/// does. Returns its end and whether it was ever live.
pub async fn until_live(
    platform: Platform,
    env: &Env,
    smoke: bool,
    sources: &Sources,
    run: impl AsyncFnOnce(&Session<'_>) -> Ending,
    live: impl AsyncFnOnce(),
) -> (Ending, bool) {
    let serving = Viewer::serve(&[platform], sources.stage).await.unwrap();
    let viewer = &*serving.viewer;
    let (canceller, cancel) = cancellation();
    let log = &Reporter::new(platform, false, None);
    let session = Session {
        env,
        sources,
        cancel: &cancel,
        log,
        viewer,
        smoke,
    };
    let ready = async {
        while !viewer.is_live(platform) {
            sleep(Duration::from_millis(5)).await;
        }
    };
    let mut run = std::pin::pin!(run(&session));
    tokio::select! {
        ending = &mut run => return (ending, false),
        () = ready => {}
    }
    tokio::select! {
        ending = &mut run => return (ending, true),
        () = live() => canceller.cancel(),
    }
    (run.await, true)
}
