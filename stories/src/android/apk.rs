//! Build the debug APK. Reuse the sample while its sources match.
use crate::{
    generate,
    process::{Cancel, Env, Group},
    project::{self, Sources},
    report::Platform,
};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    env,
    ffi::{OsStr, OsString},
    fs, io,
    io::Write,
    path::{Path, PathBuf},
    process::Stdio,
};
use tokio::process::Command;

const APK: &str = "app/build/outputs/apk/debug/app-debug.apk";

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
        "build.gradle.kts",
        "settings.gradle.kts",
        "app/build.gradle.kts",
        "sample",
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

/// Whether the APK of the sample is up to date. Only Gradle can tell for the
/// APK of your app.
pub fn current(sources: &Sources) -> bool {
    let dir = &sources.dir.join("android");
    let expected = inputs(dir).and_then(|inputs| stamp(dir, &inputs));
    sources.project.is_none()
        && expected.is_ok_and(|expected| {
            fs::read_to_string(record(dir)).is_ok_and(|actual| actual == expected)
        })
}

pub fn path(sources: &Sources) -> PathBuf {
    match &sources.project {
        None => sources.dir.join("android").join(APK),
        Some(project) => project
            .build_dir(sources)
            .join("android/outputs/apk/debug/whit-stories-debug.apk"),
    }
}

/// Build the APK unless it is current.
pub async fn prepare(env: &Env, cancel: &Cancel, sources: &Sources) -> Result<()> {
    let dir = &sources.dir.join("android");
    let project = sources.project.as_ref();
    if let Some((project, app)) =
        project.and_then(|project| Some((project, project.android.as_ref()?)))
    {
        // It can write the sources that the stories are read from.
        project.prebuild(env, cancel, Platform::Android).await?;
        say!("[android] Building {}", app.module.display());
        let build = project.build_dir(sources);
        let list = build.join("stories/Stories.kt");
        let text = generate::kotlin(&sources.stories, &app.sources()?, &project.stories)?;
        project::write(&list, &text)?;
        let stories = env::join_paths([&*project.stories, list.parent().unwrap()])?;
        gradle(
            cancel,
            join(env, dir, app, &stories, &build.join("android")),
        )
        .await?;
        let apk = path(sources);
        ensure!(apk.is_file(), "Gradle did not write {}", apk.display());
        return Ok(());
    }
    if current(sources) {
        return Ok(());
    }
    let before = inputs(dir)?;
    say!("[android] Building the APK");
    let mut command = env.command(dir.join("gradlew"));
    command
        .args([":app:assembleDebug", "--no-daemon"])
        .current_dir(dir);
    gradle(cancel, command).await?;
    // Publish only what these inputs made.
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

/// Build the Stories app as one more module of your own build.
fn join(env: &Env, dir: &Path, app: &project::Android, stories: &OsStr, build: &Path) -> Command {
    let wrapper = Some(app.root.join("gradlew")).filter(|path| path.is_file());
    let mut command = env.command(wrapper.unwrap_or_else(|| dir.join("gradlew")));
    let option = |name: &str, value: &OsStr| {
        let mut option = OsString::from(format!("-Pwhit.{name}="));
        option.push(value);
        option
    };
    command
        .arg("-p")
        .arg(&app.root)
        .arg("--init-script")
        .arg(dir.join("project.gradle"))
        .arg(option("app", dir.join("app").as_ref()))
        .arg(option("build", build.as_ref()))
        .arg(option("stories", stories))
        .arg(option("module", app.module.as_ref()))
        .args([":whit-stories:assembleDebug", "--no-daemon"])
        .current_dir(&app.root);
    command
}

async fn gradle(cancel: &Cancel, mut command: Command) -> Result<()> {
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
    Ok(())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::{process::cancellation, project::Project, testing::Tools};
    use std::sync::Arc;

    fn unpack(tools: &Tools) -> (Sources, PathBuf) {
        let sources = tools.sources();
        let dir = sources.dir.join("android");
        for name in [
            "gradlew",
            "build.gradle.kts",
            "sample/Stories.kt",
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
        (sources, dir)
    }

    /// Leave a directory that looks as if Gradle had just built it.
    pub fn fake_build(tools: &Tools) {
        let (sources, dir) = unpack(tools);
        let dir = &dir;
        fs::create_dir_all(dir.join(APK).parent().unwrap()).unwrap();
        fs::write(dir.join(APK), "apk").unwrap();
        fs::write(record(dir), stamp(dir, &inputs(dir).unwrap()).unwrap()).unwrap();
        assert!(current(&sources));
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
        let (sources, dir) = unpack(&tools);
        tools.script("sources/android/gradlew", GRADLE);
        tools.write("during", "");
        let (_canceller, cancel) = cancellation();
        let builds = || tools.read("builds").lines().count();
        assert!(!current(&sources));
        prepare(&tools.env, &cancel, &sources).await.unwrap();
        // A new time alone changes nothing.
        fs::write(dir.join("app/src/main/Pad.kt"), "v1").unwrap();
        prepare(&tools.env, &cancel, &sources).await.unwrap();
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
            assert!(!current(&sources), "change {i}");
            prepare(&tools.env, &cancel, &sources).await.unwrap();
            assert!(current(&sources));
            assert_eq!(builds(), i + 2);
        }
    }

    #[tokio::test]
    async fn a_failed_build_or_an_edit_during_it_publishes_nothing() {
        let tools = Tools::new();
        let (sources, _) = unpack(&tools);
        tools.script("sources/android/gradlew", GRADLE);
        let (_canceller, cancel) = cancellation();
        for (during, message) in [
            ("exit 1", "Gradle failed"),
            ("rm app/src/main/Pad.kt", "changed"),
        ] {
            tools.write("during", during);
            let error = prepare(&tools.env, &cancel, &sources).await.unwrap_err();
            assert!(error.to_string().contains(message), "{error}");
            assert!(!current(&sources));
        }
    }

    #[tokio::test]
    async fn your_own_build_gets_the_app_as_one_more_module() {
        let tools = Tools::new();
        let (mut sources, dir) = unpack(&tools);
        for name in [
            "app/settings.gradle.kts",
            "app/kit/build.gradle.kts",
            "app/my stories/Cargo.toml",
        ] {
            tools.write(name, "");
        }
        tools.write(
            "app/stories.toml",
            "stories = \"my stories\"\nandroid = \"kit\"\n\
             [prebuild]\nandroid = [\"generate\", \"kit\"]\n",
        );
        // The component exists once the prebuild command has run, in the
        // directory of stories.toml.
        tools.script(
            "generate",
            r#"pwd >> "$TEST/prebuilds"
printf 'package kit\n@Composable fun Badge() {}' > "$1/Badge.kt""#,
        );
        sources.project = Project::find(&tools.path("app")).unwrap().map(Arc::new);
        sources.stories = tools.stories("Badge");
        let (_canceller, cancel) = cancellation();
        // Without a wrapper of its own, the build uses ours. It always runs,
        // because only Gradle knows what your modules depend on.
        for wrapper in ["sources/android/gradlew", "app/gradlew", "app/gradlew"] {
            tools.script(
                wrapper,
                r#"
echo "$0" > "$TEST/used"
printf '%s\n' "$@" > "$TEST/arguments"
apk="$(sed -n 's/^-Pwhit.build=//p' "$TEST/arguments")/outputs/apk/debug/whit-stories-debug.apk"
mkdir -p "$(dirname "$apk")"
touch "$apk""#,
            );
            prepare(&tools.env, &cancel, &sources).await.unwrap();
            assert_eq!(
                tools.read("used").trim(),
                tools.path(wrapper).to_str().unwrap()
            );
            fs::remove_file(tools.path("used")).unwrap();
        }
        let prebuilds = tools.read("prebuilds");
        assert_eq!(
            prebuilds.lines().collect::<Vec<_>>(),
            [tools.path("app").to_str().unwrap(); 3]
        );
        let arguments = tools.read("arguments");
        let has = |line: String| assert!(arguments.lines().any(|other| other == line), "{line}");
        has(format!("-Pwhit.app={}", dir.join("app").display()));
        has(format!("-Pwhit.module={}", tools.path("app/kit").display()));
        // Your own Kotlin files and the list of stories.
        let stories = arguments
            .lines()
            .find_map(|line| line.strip_prefix("-Pwhit.stories="))
            .unwrap();
        let (own, list) = stories.split_once(':').unwrap();
        assert_eq!(Path::new(own), tools.path("app/my stories"));
        let list = fs::read_to_string(Path::new(list).join("Stories.kt")).unwrap();
        assert!(list.contains("import kit.Badge\n"), "{list}");
        // The APK is where the build was told to put it, not in your project.
        let build = arguments
            .lines()
            .find_map(|line| line.strip_prefix("-Pwhit.build="))
            .unwrap();
        assert!(path(&sources).starts_with(build) && Path::new(build).starts_with(&sources.dir));
        assert!(!current(&sources));

        tools.script("app/gradlew", "exit 1");
        assert!(prepare(&tools.env, &cancel, &sources).await.is_err());
        // A failed prebuild stops before Gradle.
        tools.script("app/gradlew", r#"echo "$0" > "$TEST/used""#);
        tools.script("generate", "exit 3");
        let error = prepare(&tools.env, &cancel, &sources).await.unwrap_err();
        assert!(
            error.to_string().contains("`prebuild.android` failed"),
            "{error}"
        );
        assert_eq!(tools.read("used"), "");
        tools.script("generate", "true");
        // Without the component there is nothing to build.
        sources.stories = tools.stories("Rating");
        let error = prepare(&tools.env, &cancel, &sources).await.unwrap_err();
        assert!(error.to_string().contains("Rating"), "{error}");
        assert_eq!(tools.read("used"), "");
    }

    /// Apply project.gradle to a build with these settings and list its
    /// projects. Gradle evaluates no build script, so no Android plugin is
    /// needed.
    fn settings(text: &str) -> (bool, String, String) {
        let root = tempfile::tempdir().unwrap();
        for dir in ["ui", "other", "app"] {
            fs::create_dir(root.path().join(dir)).unwrap();
        }
        let text = format!("rootProject.name = 'app'\n{text}");
        fs::write(root.path().join("settings.gradle"), text).unwrap();
        let list = root.path().join("list.gradle");
        fs::write(
            &list,
            "gradle.projectsLoaded { g -> g.rootProject.allprojects.each { \
             println \"project ${it.path} ${it.projectDir.name}\" } }",
        )
        .unwrap();
        let android = Path::new(env!("CARGO_MANIFEST_DIR")).join("android");
        let path = |name: &str| root.path().join(name).canonicalize().unwrap();
        let output = std::process::Command::new(android.join("gradlew"))
            .arg("-p")
            .arg(root.path())
            .arg("--init-script")
            .arg(android.join("project.gradle"))
            .arg("--init-script")
            .arg(&list)
            .arg(format!("-Pwhit.app={}", path("app").display()))
            .arg(format!("-Pwhit.module={}", path("ui").display()))
            .args(["-q", "--no-daemon", "help"])
            .output()
            .unwrap();
        let text = |bytes| String::from_utf8_lossy(bytes).into_owned();
        (
            output.status.success(),
            text(&output.stdout),
            text(&output.stderr),
        )
    }

    #[test]
    #[ignore = "needs a JDK and network access"]
    fn adds_the_module_only_when_the_settings_leave_it_out() {
        let added = "Stories added";
        // Already there under another name, also nested.
        for text in [
            "include ':design'\nproject(':design').projectDir = file('ui')",
            "include ':libs:design'\nproject(':libs').projectDir = file('other')\n\
             project(':libs:design').projectDir = file('ui')",
        ] {
            let (ok, out, err) = settings(text);
            assert!(ok, "{err}");
            assert!(out.contains("design ui\n") && !out.contains(added), "{out}");
            assert!(!out.contains(":whit-components"), "{out}");
            assert!(out.contains("project :whit-stories app\n"), "{out}");
        }
        let (ok, out, err) = settings("");
        assert!(ok, "{err}");
        assert!(out.contains(&format!("{added} ")), "{out}");
        assert!(out.contains("project :whit-components ui\n"), "{out}");
        // A name in use for another directory stops the build before
        // anything is added.
        for name in [":whit-components", ":whit-stories"] {
            let (ok, out, err) = settings(&format!(
                "include '{name}'\nproject('{name}').projectDir = file('other')"
            ));
            assert!(!ok && !out.contains(added), "{out}");
            assert!(
                err.contains(&format!("Stories needs the project name {name} for ")),
                "{err}"
            );
        }
    }

    #[tokio::test]
    async fn generated_sources_join_the_lookup_once_they_exist() {
        let tools = Tools::new();
        let (mut sources, _) = unpack(&tools);
        for name in [
            "app/settings.gradle.kts",
            "app/kit/build.gradle.kts",
            "app/stories/Cargo.toml",
        ] {
            tools.write(name, "");
        }
        let manifest = "stories = \"stories\"\nandroid = \"kit\"\n";
        let generated = "kit/build/generated/kotlin";
        tools.script(
            "app/gradlew",
            r#"
apk="$(printf '%s\n' "$@" | sed -n 's/^-Pwhit.build=//p')/outputs/apk/debug/whit-stories-debug.apk"
mkdir -p "$(dirname "$apk")"
touch "$apk""#,
        );
        sources.stories = tools.stories("Badge");
        let (_canceller, cancel) = cancellation();
        let prepare = async |text: &str| {
            tools.write("app/stories.toml", text);
            let mut sources = sources.clone();
            sources.project = Project::find(&tools.path("app")).unwrap().map(Arc::new);
            prepare(&tools.env, &cancel, &sources).await
        };
        let listed = format!("{manifest}kotlin_sources = [\"{generated}\"]\n");
        // Before the build has generated them, the directory is missing.
        let error = format!("{:#}", prepare(&listed).await.unwrap_err());
        assert!(
            error.contains(&format!(
                "names {}",
                tools.path("app").join(generated).display()
            )),
            "{error}"
        );
        tools.write(
            &format!("app/{generated}/kit/Badge.kt"),
            "package kit\n@Composable fun Badge() {}",
        );
        // Under build/, it is found only when listed.
        let error = prepare(manifest).await.unwrap_err().to_string();
        assert!(error.contains("found no Kotlin `fun Badge`"), "{error}");
        prepare(&listed).await.unwrap();
        // From a clean state, a prebuild step creates the directory before
        // Stories reads it.
        fs::remove_dir_all(tools.path("app/kit/build")).unwrap();
        tools.script(
            "generate",
            r#"mkdir -p "$1/kit"
printf 'package kit\n@Composable fun Badge() {}' > "$1/kit/Badge.kt""#,
        );
        prepare(&format!(
            "{listed}[prebuild]\nandroid = [\"generate\", \"{generated}\"]\n"
        ))
        .await
        .unwrap();
        assert!(
            tools
                .path("app")
                .join(generated)
                .join("kit/Badge.kt")
                .is_file()
        );
        let list = fs::read_dir(sources.dir.join("projects"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let list = fs::read_to_string(list.join("stories/Stories.kt")).unwrap();
        assert!(list.contains("import kit.Badge\n"), "{list}");
    }
}
