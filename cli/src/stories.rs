//! Run the embedded Stories viewer from a per-user cache directory.
use anyhow::{Context, Result, bail};
use std::{
    collections::BTreeSet,
    env,
    ffi::OsString,
    fs::{self, DirBuilder, File, Permissions},
    io::{self, Write},
    os::unix::{
        fs::{DirBuilderExt, PermissionsExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::Command,
};

type Files = &'static [(&'static str, bool, &'static [u8])];
static FILES: Files = include!(concat!(env!("OUT_DIR"), "/stories.rs"));

// Paths written by the version of whit that last used the directory.
const INSTALLED: &str = ".whit-files";

pub fn run(args: Vec<OsString>) -> Result<()> {
    let dir = cache()?;
    install(&dir, FILES).with_context(|| format!("preparing Stories in {}", dir.display()))?;
    // Replace this process, so that signals reach the viewer directly.
    let error = Command::new("python3")
        .arg(dir.join("stories.py"))
        .args(args)
        .env("WHIT_STORIES_COMMAND", "whit stories")
        .exec();
    if error.kind() == io::ErrorKind::NotFound {
        bail!("Stories needs Python 3.9 or newer as python3 on PATH");
    }
    Err(error).context("starting python3")
}

fn cache() -> Result<PathBuf> {
    let home = || env::home_dir().filter(|path| path.is_absolute());
    let base = if cfg!(target_os = "macos") {
        home().map(|path| path.join("Library/Caches"))
    } else {
        env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| home().map(|path| path.join(".cache")))
    };
    Ok(base.context("no home directory")?.join("whit/stories"))
}

/// Bring the sources up to date and leave everything else alone. Unchanged
/// files keep their times, so Cargo and Gradle can reuse earlier builds.
fn install(dir: &Path, files: Files) -> Result<()> {
    let private = |path: &Path| DirBuilder::new().recursive(true).mode(0o700).create(path);
    private(dir)?;
    // Two terminals can start different versions. Never interleave their files.
    let lock = File::create(dir.with_extension("lock"))?;
    lock.lock()?;
    let record = dir.join(INSTALLED);
    let previous = fs::read_to_string(&record).unwrap_or_default();
    let current: BTreeSet<&str> = files.iter().map(|(name, ..)| *name).collect();
    // List both sets first. An interrupted update can then finish later.
    let all: BTreeSet<&str> = previous.lines().chain(current.iter().copied()).collect();
    write(&record, lines(&all).as_bytes(), false)?;
    for &(name, executable, data) in files {
        let path = dir.join(name);
        private(path.parent().unwrap())?;
        write(&path, data, executable)?;
    }
    for name in all.difference(&current) {
        match fs::remove_file(dir.join(name)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
    }
    write(&record, lines(&current).as_bytes(), false)
}

fn lines(names: &BTreeSet<&str>) -> String {
    names.iter().map(|name| format!("{name}\n")).collect()
}

fn write(path: &Path, data: &[u8], executable: bool) -> Result<()> {
    let mode = if executable { 0o700 } else { 0o600 };
    if fs::read(path).is_ok_and(|existing| existing == data) {
        if fs::metadata(path)?.permissions().mode() & 0o777 != mode {
            fs::set_permissions(path, Permissions::from_mode(mode))?;
        }
        return Ok(());
    }
    let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    file.write_all(data)?;
    file.as_file()
        .set_permissions(Permissions::from_mode(mode))?;
    file.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn update_keeps_builds_and_removes_only_its_own_old_files() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("whit/stories");
        let old: Files = &[
            ("run.sh", true, b"one"),
            ("ios/Old.m", false, b"old"),
            ("web/app.js", false, b"same"),
        ];
        install(&dir, old).unwrap();
        fs::create_dir_all(dir.join("bridge/target")).unwrap();
        fs::write(dir.join("bridge/target/built"), "kept").unwrap();
        let before = fs::metadata(dir.join("web/app.js"))
            .unwrap()
            .modified()
            .unwrap();
        std::thread::sleep(Duration::from_millis(20));

        let new: Files = &[("run.sh", true, b"two"), ("web/app.js", false, b"same")];
        install(&dir, new).unwrap();
        assert_eq!(fs::read(dir.join("run.sh")).unwrap(), b"two");
        let mode = |name: &str| fs::metadata(dir.join(name)).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            (mode("run.sh"), mode("web/app.js"), mode(".")),
            (0o700, 0o600, 0o700)
        );
        assert!(!dir.join("ios/Old.m").exists());
        assert_eq!(fs::read(dir.join("bridge/target/built")).unwrap(), b"kept");
        let after = fs::metadata(dir.join("web/app.js"))
            .unwrap()
            .modified()
            .unwrap();
        assert_eq!(before, after);

        // An edited or deleted source is restored.
        fs::write(dir.join("web/app.js"), "edited").unwrap();
        fs::remove_file(dir.join("run.sh")).unwrap();
        install(&dir, new).unwrap();
        assert_eq!(fs::read(dir.join("web/app.js")).unwrap(), b"same");
        assert_eq!(fs::read(dir.join("run.sh")).unwrap(), b"two");
    }

    #[test]
    fn embeds_what_the_viewer_needs_and_no_build_products() {
        let names: BTreeSet<&str> = FILES.iter().map(|(name, ..)| *name).collect();
        for name in [
            "stories.py",
            "smoke.mjs",
            "web/app.js",
            "bridge/Cargo.lock",
            "ios/run.sh",
            "ios/SimDeck-LICENSE",
            "android/gradlew",
            "android/gradle/wrapper/gradle-wrapper.jar",
        ] {
            assert!(names.contains(name), "{name}");
        }
        for (name, executable, _) in FILES {
            let parts: Vec<_> = name.split('/').collect();
            assert!(
                !parts
                    .iter()
                    .any(|part| ["target", "build", ".gradle"].contains(part)),
                "{name}"
            );
            assert!(!parts.last().unwrap().starts_with("test_"), "{name}");
            let script = ["ios/run.sh", "android/run.sh", "android/gradlew"].contains(name);
            assert_eq!(*executable, script, "{name}");
        }
    }
}
