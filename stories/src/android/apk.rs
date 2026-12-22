//! Reuse the debug APK while its sources and build files match.
use crate::process::{Cancel, Env, Group};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs, io,
    io::Write,
    path::{Path, PathBuf},
    process::Stdio,
};

pub const APK: &str = "app/build/outputs/apk/debug/app-debug.apk";

fn collect(path: &Path, files: &mut Vec<PathBuf>) -> io::Result<()> {
    if path.is_dir() {
        for entry in fs::read_dir(path)? {
            collect(&entry?.path(), files)?;
        }
    } else {
        files.push(path.to_owned());
    }
    Ok(())
}

/// A hash over the names and contents of everything Gradle reads.
fn inputs(dir: &Path) -> io::Result<String> {
    let mut files = vec![];
    for name in [
        "app/build.gradle.kts",
        "settings.gradle.kts",
        "gradle.properties",
        "gradlew",
        "app/src",
        "gradle",
    ] {
        collect(&dir.join(name), &mut files)?;
    }
    files.sort();
    let mut hash = Sha256::new();
    for path in files {
        let name = path
            .strip_prefix(dir)
            .unwrap()
            .as_os_str()
            .as_encoded_bytes();
        hash.update(name);
        hash.update([0]);
        hash.update(Sha256::digest(fs::read(&path)?));
    }
    Ok(format!("{:x}", hash.finalize()))
}

fn stamp(dir: &Path, inputs: &str) -> io::Result<String> {
    Ok(format!(
        "{inputs} {:x}",
        Sha256::digest(fs::read(dir.join(APK))?)
    ))
}

/// Travels beside the APK, so that a cache can restore both together.
fn record(dir: &Path) -> PathBuf {
    dir.join(APK).with_extension("inputs")
}

pub fn current(dir: &Path) -> bool {
    let expected = inputs(dir).and_then(|inputs| stamp(dir, &inputs));
    expected.is_ok_and(|expected| {
        fs::read_to_string(record(dir)).is_ok_and(|actual| actual == expected)
    })
}

/// Build the APK unless it is current. Publish only what these inputs made.
pub async fn prepare(env: &Env, cancel: &Cancel, dir: &Path) -> Result<()> {
    if current(dir) {
        return Ok(());
    }
    let before = inputs(dir)?;
    eprintln!("[android] Building the APK");
    let mut command = env.command(dir.join("gradlew"));
    command
        .args([":app:assembleDebug", "--no-daemon"])
        .current_dir(dir);
    // Gradle's progress is for the person waiting, not for our output.
    command
        .stdout(Stdio::from(io::stderr()))
        .stderr(Stdio::inherit());
    let mut gradle = Group::spawn(&mut command).context("starting Gradle")?;
    let result = cancel.guard(async { Ok(gradle.wait().await?) }).await;
    // Its workers can outlive the wrapper that we started.
    gradle.stop().await;
    let status = result?;
    ensure!(status.success(), "Gradle failed ({status})");
    ensure!(
        before == inputs(dir)?,
        "the Android sources changed during the build. Start again"
    );
    let value = stamp(dir, &before)?;
    let record = record(dir);
    let mut file = tempfile::NamedTempFile::new_in(record.parent().unwrap())?;
    file.write_all(value.as_bytes())?;
    file.persist(record)?;
    Ok(())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::{process::cancellation, testing::Tools};

    fn sources(dir: &Path) {
        for name in [
            "gradlew",
            "app/build.gradle.kts",
            "settings.gradle.kts",
            "gradle.properties",
            "app/src/main/Pad.kt",
            "gradle/wrapper/gradle-wrapper.properties",
        ] {
            let path = dir.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "v1").unwrap();
        }
    }

    /// Leave a directory that looks as if Gradle had just built it.
    pub fn fake_build(dir: &Path) {
        sources(dir);
        fs::create_dir_all(dir.join(APK).parent().unwrap()).unwrap();
        fs::write(dir.join(APK), "apk").unwrap();
        fs::write(record(dir), stamp(dir, &inputs(dir).unwrap()).unwrap()).unwrap();
        assert!(current(dir));
    }

    const GRADLE: &str = r#"
[[ "$*" == ":app:assembleDebug --no-daemon" && "$PWD" == */android ]] || exit 1
echo build >> "$TEST/builds"
mkdir -p app/build/outputs/apk/debug
eval "$(cat "$TEST/during")"
echo apk > app/build/outputs/apk/debug/app-debug.apk"#;

    #[tokio::test]
    async fn reuses_only_matching_inputs_and_apk() {
        let tools = Tools::new();
        let dir = tools.path("android");
        sources(&dir);
        tools.script("android/gradlew", GRADLE);
        tools.write("during", "");
        let (_canceller, cancel) = cancellation();
        let builds = || tools.read("builds").lines().count();
        assert!(!current(&dir));
        prepare(&tools.env, &cancel, &dir).await.unwrap();
        // A new time alone changes nothing.
        fs::write(dir.join("app/src/main/Pad.kt"), "v1").unwrap();
        prepare(&tools.env, &cancel, &dir).await.unwrap();
        assert_eq!(builds(), 1);
        let source = dir.join("app/src/main/Pad.kt");
        let changes: [&dyn Fn(); 5] = [
            &|| fs::write(&source, "v2").unwrap(),
            &|| fs::remove_file(&source).unwrap(),
            &|| fs::write(dir.join("gradle.properties"), "v2").unwrap(),
            &|| fs::write(dir.join(APK), "other").unwrap(),
            &|| fs::remove_file(dir.join(APK)).unwrap(),
        ];
        for (i, change) in changes.iter().enumerate() {
            change();
            assert!(!current(&dir), "change {i}");
            prepare(&tools.env, &cancel, &dir).await.unwrap();
            assert!(current(&dir));
            assert_eq!(builds(), i + 2);
        }
    }

    #[tokio::test]
    async fn a_failed_build_or_an_edit_during_it_publishes_nothing() {
        let tools = Tools::new();
        let dir = tools.path("android");
        sources(&dir);
        tools.script("android/gradlew", GRADLE);
        let (_canceller, cancel) = cancellation();
        for (during, message) in [
            ("exit 1", "Gradle failed"),
            ("rm app/src/main/Pad.kt", "changed"),
        ] {
            tools.write("during", during);
            let error = prepare(&tools.env, &cancel, &dir).await.unwrap_err();
            assert!(error.to_string().contains(message), "{error}");
            assert!(!current(&dir));
        }
    }
}
