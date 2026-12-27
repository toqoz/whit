//! Your own app, as `stories.toml` describes it.
use crate::{
    definitions::Entry,
    process::{Cancel, Env, Group},
    report::Platform,
    stage::Stage,
};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
};

const FILE: &str = "stories.toml";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    stories: PathBuf,
    ios: Option<PathBuf>,
    android: Option<PathBuf>,
    gradle: Option<PathBuf>,
    kotlin_sources: Option<Vec<PathBuf>>,
    stage: Option<Vec<u32>>,
    #[serde(default)]
    prebuild: Prebuild,
    #[serde(default)]
    device: Settings,
}

/// What `[device]` sets. More settings of the device can join it.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    locale: Option<String>,
    timezone: Option<String>,
}

/// The settings that every platform starts its app with, so that both sides
/// show the same text and dates. They can only be set at startup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    /// A language tag, such as `en-US`.
    pub locale: String,
    /// A name from the time zone database, such as `UTC`.
    pub timezone: String,
}

impl Default for Device {
    fn default() -> Self {
        Self {
            locale: "en-US".into(),
            timezone: "UTC".into(),
        }
    }
}

impl Device {
    fn read(settings: Settings) -> Result<Self> {
        let mut device = Self::default();
        if let Some(locale) = settings.locale {
            let mut parts = locale.split('-');
            let language = parts.next().unwrap_or_default();
            let valid = (2..=3).contains(&language.len())
                && language.bytes().all(|b| b.is_ascii_alphabetic())
                && parts.all(|part| {
                    (2..=8).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_alphanumeric())
                });
            ensure!(
                valid,
                "`device.locale` is {locale:?}. Use a language tag, such as \"en-US\" or \"ja\""
            );
            device.locale = locale;
        }
        if let Some(timezone) = settings.timezone {
            // A wrong name does not fail: Android silently uses GMT and iOS
            // the zone of the Mac.
            ensure!(
                is_zone(&timezone),
                "`device.timezone` is {timezone:?}, which is not in {ZONES}. Use a name \
                 such as \"UTC\" or \"Asia/Tokyo\""
            );
            device.timezone = timezone;
        }
        Ok(device)
    }

    /// The same locale as iOS names it, such as `en_US`.
    pub fn apple_locale(&self) -> String {
        self.locale.replace('-', "_")
    }
}

const ZONES: &str = "/usr/share/zoneinfo";

/// Whether the time zone database has exactly this name. Each part must be
/// an entry with the same case, because the disk of a Mac ignores case and
/// the devices do not, and the file must be a zone, not a table such as
/// `zone.tab`.
fn is_zone(name: &str) -> bool {
    let mut path = PathBuf::from(ZONES);
    for part in name.split('/') {
        let listed = fs::read_dir(&path)
            .into_iter()
            .flatten()
            .flatten()
            .any(|entry| entry.file_name() == part);
        if !listed || part.is_empty() || part == "." || part == ".." {
            return false;
        }
        path.push(part);
    }
    let mut magic = [0; 4];
    fs::File::open(&path)
        .and_then(|mut file| io::Read::read_exact(&mut file, &mut magic))
        .is_ok_and(|()| &magic == b"TZif")
}

/// A command for each platform that runs before Stories builds it, such as
/// one that generates sources. Each is a program and its arguments.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Prebuild {
    ios: Option<Vec<String>>,
    android: Option<Vec<String>>,
}

#[derive(Debug)]
pub struct Project {
    pub file: PathBuf,
    /// The Rust package that describes the stories. Swift and Kotlin files
    /// beside it become part of the Stories app.
    pub stories: PathBuf,
    /// The Swift package that has the components.
    pub ios: Option<PathBuf>,
    pub android: Option<Android>,
    prebuild: Prebuild,
    pub device: Device,
    pub stage: Stage,
}

#[derive(Debug)]
pub struct Android {
    /// The Gradle module that has the components.
    pub module: PathBuf,
    /// The build that includes it.
    pub root: PathBuf,
    /// More Kotlin sources to find the types of arguments in, such as those
    /// that a build generates. They may not exist until `prebuild` has run.
    pub sources: Vec<PathBuf>,
}

impl Android {
    /// The module and the other sources, each of which must exist by now.
    pub fn sources(&self) -> Result<Vec<&Path>> {
        for dir in &self.sources {
            ensure!(
                dir.is_dir(),
                "`kotlin_sources` names {}, which is not a directory. If a build \
                 generates it, add that step to [prebuild]",
                dir.display()
            );
        }
        let extra = self.sources.iter().map(PathBuf::as_path);
        Ok(std::iter::once(self.module.as_path())
            .chain(extra)
            .collect())
    }
}

/// What the session builds.
#[derive(Clone, Debug)]
pub struct Sources {
    /// The unpacked `ios`, `android` and `smoke.mjs`.
    pub dir: PathBuf,
    /// Your app. Without it, the Stories app shows its sample components.
    pub project: Option<Arc<Project>>,
    /// The stories of your app.
    pub stories: Arc<[Entry]>,
    /// The stage of every story, from `stories.toml` for your app.
    pub stage: Stage,
}

impl Sources {
    /// What `stories.toml` sets, or the defaults for the samples.
    pub fn device(&self) -> Device {
        let project = self.project.as_ref();
        project.map_or_else(Device::default, |project| project.device.clone())
    }
}

fn has_any(dir: &Path, names: &[&str]) -> bool {
    names.iter().any(|name| dir.join(name).is_file())
}

fn is_gradle_root(dir: &Path) -> bool {
    has_any(dir, &["settings.gradle.kts", "settings.gradle"])
}

/// The build that includes a module is above it. A module that both apps
/// share can also be beside the build, as in `ui` and `android`.
fn gradle_root(module: &Path, app: &Path) -> Result<PathBuf> {
    if let Some(root) = module.ancestors().find(|dir| is_gradle_root(dir)) {
        return Ok(root.to_owned());
    }
    let mut beside: Vec<_> = fs::read_dir(app)?
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|dir| is_gradle_root(dir))
        .collect();
    match beside.len() {
        1 => Ok(beside.remove(0)),
        0 => bail!(
            "found no settings.gradle above {}. Name its directory with `gradle`",
            module.display()
        ),
        _ => bail!("several directories have a settings.gradle. Name one with `gradle`"),
    }
}

impl Project {
    /// Look for the file here and in every directory above, like Cargo.
    pub fn find(start: &Path) -> Result<Option<Self>> {
        let file = start
            .ancestors()
            .map(|dir| dir.join(FILE))
            .find(|path| path.is_file());
        file.map(|file| Self::read(&file).with_context(|| format!("in {}", file.display())))
            .transpose()
    }

    /// Which platforms the file describes.
    pub fn platforms(&self) -> Vec<Platform> {
        let ios = self.ios.is_some().then_some(Platform::Ios);
        ios.into_iter()
            .chain(self.android.is_some().then_some(Platform::Android))
            .collect()
    }

    fn read(file: &Path) -> Result<Self> {
        let file = file.canonicalize()?;
        let manifest: Manifest = toml::from_str(&fs::read_to_string(&file)?)?;
        let app = file.parent().unwrap();
        let locate = |path: PathBuf, names: &[&str]| -> Result<PathBuf> {
            let full = app.join(path);
            ensure!(
                has_any(&full, names),
                "expected {} in {}",
                names[0],
                full.display()
            );
            Ok(full.canonicalize()?)
        };
        ensure!(
            manifest.ios.is_some() || manifest.android.is_some(),
            "add `ios`, `android` or both"
        );
        ensure!(
            manifest.gradle.is_none() || manifest.android.is_some(),
            "`gradle` is only for `android`"
        );
        ensure!(
            manifest.kotlin_sources.is_none() || manifest.android.is_some(),
            "`kotlin_sources` is only for `android`"
        );
        ensure!(
            manifest.kotlin_sources.iter().flatten().all(|dir| !dir
                .as_os_str()
                .to_string_lossy()
                .trim()
                .is_empty()),
            "`kotlin_sources` has an empty path"
        );
        for (platform, command, named) in [
            ("ios", &manifest.prebuild.ios, manifest.ios.is_some()),
            (
                "android",
                &manifest.prebuild.android,
                manifest.android.is_some(),
            ),
        ] {
            let Some(command) = command else { continue };
            ensure!(named, "`prebuild.{platform}` is only for `{platform}`");
            ensure!(
                command.first().is_some_and(|program| !program.is_empty()),
                "`prebuild.{platform}` needs a program, as in [\"make\", \"generate\"]"
            );
        }
        let stories = locate(manifest.stories, &["Cargo.toml"])?;
        let ios = manifest.ios.map(|path| locate(path, &["Package.swift"]));
        let gradle = manifest
            .gradle
            .map(|path| locate(path, &["settings.gradle.kts", "settings.gradle"]))
            .transpose()?;
        let android = manifest.android.map(|path| {
            let module = locate(path, &["build.gradle.kts", "build.gradle"])?;
            let root = gradle.map_or_else(|| gradle_root(&module, app), Ok)?;
            // Only the build creates generated sources, so check them later.
            let sources = manifest.kotlin_sources.into_iter().flatten();
            let sources = sources.map(|dir| app.join(dir)).collect();
            Ok::<_, anyhow::Error>(Android {
                module,
                root,
                sources,
            })
        });
        Ok(Self {
            stories,
            ios: ios.transpose()?,
            android: android.transpose()?,
            prebuild: manifest.prebuild,
            device: Device::read(manifest.device)?,
            stage: match manifest.stage.as_deref() {
                None => Stage::default(),
                Some(&[width, height]) => Stage::new(width, height).context("in `stage`")?,
                Some(size) => bail!("`stage` is [width, height], not {size:?}"),
            },
            file,
        })
    }

    /// Run the `prebuild` command of a platform, if any, in the directory of
    /// `stories.toml`. It runs directly, without a shell.
    pub async fn prebuild(&self, env: &Env, cancel: &Cancel, platform: Platform) -> Result<()> {
        let command = match platform {
            Platform::Ios => &self.prebuild.ios,
            Platform::Android => &self.prebuild.android,
        };
        let Some([program, args @ ..]) = command.as_deref() else {
            return Ok(());
        };
        say!(
            "[{platform}] Running {}",
            command.as_deref().unwrap().join(" ")
        );
        let dir = self.file.parent().unwrap();
        let program = program_in(dir, program);
        let mut command = env.command(&program);
        // Its output is for the person waiting, as with Cargo and Gradle.
        command
            .args(args)
            .current_dir(dir)
            .stdout(Stdio::from(io::stderr()))
            .stderr(Stdio::inherit());
        let mut group = Group::spawn(&mut command)
            .with_context(|| format!("starting `prebuild.{platform}` ({})", program.display()))?;
        let result = cancel.guard(async { Ok(group.wait().await?) }).await;
        // Anything that it started in the background ends with it.
        group.stop().await;
        let status = result?;
        ensure!(status.success(), "`prebuild.{platform}` failed ({status})");
        Ok(())
    }

    /// Where the Stories app for this project is built. Your directories only
    /// get what a normal build of your own app writes there.
    pub fn build_dir(&self, sources: &Sources) -> PathBuf {
        let id = format!(
            "{:x}",
            Sha256::digest(self.file.as_os_str().as_encoded_bytes())
        );
        sources.dir.join("projects").join(&id[..16])
    }
}

/// A path such as `./gen.sh` is in the directory of stories.toml, not
/// wherever Stories started, and the standard library leaves a relative
/// path to the platform. A bare name is looked up on PATH.
fn program_in(dir: &Path, program: &str) -> PathBuf {
    match Path::new(program) {
        path if path.is_relative() && program.contains('/') => dir.join(path),
        path => path.to_owned(),
    }
}

/// Every source file of this type, in a stable order.
pub fn files(dir: &Path, extension: &str) -> Vec<PathBuf> {
    let mut found = vec![];
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let built = ["build", "target"].iter().any(|dir| name == *dir);
        if path.is_dir() {
            if !built && !name.as_encoded_bytes().starts_with(b".") {
                found.extend(files(&path, extension));
            }
        } else if path.extension().is_some_and(|end| end == extension) {
            found.push(path);
        }
    }
    found.sort();
    found
}

/// Keep the time of an unchanged file, so that a build repeats only what
/// changed.
pub fn write(path: &Path, text: &str) -> Result<()> {
    if fs::read_to_string(path).is_ok_and(|current| current == text) {
        return Ok(());
    }
    fs::create_dir_all(path.parent().unwrap())?;
    fs::write(path, text).with_context(|| format!("writing {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Tools;

    const COMPLETE: &str = r#"
stories = "ui/stories"
ios = "ui"
android = "ui"
"#;

    fn setup(text: &str) -> Tools {
        let tools = Tools::new();
        for name in [
            "app/ui/stories/Cargo.toml",
            "app/ui/Package.swift",
            "app/ui/build.gradle.kts",
            "app/android/settings.gradle.kts",
            "app/android/kit/build.gradle",
            "app/src/deep/file",
        ] {
            tools.write(name, "");
        }
        tools.write("app/stories.toml", text);
        tools
    }

    #[test]
    fn is_found_from_any_directory_of_the_app() {
        let tools = setup(COMPLETE);
        for start in ["app", "app/src/deep"] {
            let project = Project::find(&tools.path(start)).unwrap().unwrap();
            assert_eq!(project.stories, tools.path("app/ui/stories"));
            assert_eq!(project.ios.unwrap(), tools.path("app/ui"));
            assert_eq!(project.android.unwrap().module, tools.path("app/ui"));
        }
        assert!(Project::find(&tools.path("")).unwrap().is_none());
    }

    #[test]
    fn the_gradle_build_is_above_the_module_or_beside_it() {
        let root = |tools: &Tools| -> Result<PathBuf> {
            let project = Project::find(&tools.path("app"))?.unwrap();
            Ok(project.android.unwrap().root)
        };
        let tools = setup(COMPLETE);
        let android = tools.path("app/android");
        assert_eq!(root(&tools).unwrap(), android);
        let inside = COMPLETE.replace("android = \"ui\"", "android = \"android/kit\"");
        tools.write("app/stories.toml", &inside);
        tools.write("app/other/settings.gradle", "");
        assert_eq!(root(&tools).unwrap(), android);
        // Now two builds are beside the shared module.
        tools.write("app/stories.toml", COMPLETE);
        let error = format!("{:#}", root(&tools).unwrap_err());
        assert!(error.contains("several"), "{error}");
        tools.write("app/stories.toml", format!("{COMPLETE}gradle = \"other\""));
        assert_eq!(root(&tools).unwrap(), tools.path("app/other"));
    }

    #[test]
    fn a_mistake_names_the_file_and_the_problem() {
        for (from, to, problem) in [
            ("ios = \"ui\"", "ios = \"android\"", "Package.swift"),
            ("ui/stories", "ui", "Cargo.toml"),
            ("android = \"ui\"", "android = \"src\"", "build.gradle"),
            ("ios = ", "iOS = ", "iOS"),
            ("android = \"ui\"", "gradle = \"android\"", "only for"),
            ("android = \"ui\"", "kotlin_sources = [\"gen\"]", "only for"),
            (
                "android = \"ui\"",
                "android = \"ui\"\nkotlin_sources = [\"\"]",
                "empty path",
            ),
            (
                "android = \"ui\"",
                "android = \"ui\"\nkotlin_sources = [\"gen\", \" \"]",
                "empty path",
            ),
            (
                "android = \"ui\"",
                "[prebuild]\nandroid = [\"make\"]",
                "only for",
            ),
            (
                "android = \"ui\"",
                "android = \"ui\"\n[prebuild]\nios = []",
                "needs a program",
            ),
            (
                "android = \"ui\"",
                "android = \"ui\"\n[prebuild]\nios = \"make\"",
                "sequence",
            ),
            (
                "android = \"ui\"",
                "android = \"ui\"\n[prebuild]\nweb = [\"make\"]",
                "web",
            ),
        ] {
            assert!(COMPLETE.contains(from), "{from}");
            let tools = setup(&COMPLETE.replace(from, to));
            let error = format!("{:#}", Project::find(&tools.path("app")).unwrap_err());
            assert!(
                error.contains("stories.toml") && error.contains(problem),
                "{error}"
            );
        }
        let tools = setup("stories = \"ui/stories\"");
        assert!(Project::find(&tools.path("app")).is_err());
    }

    #[test]
    fn a_prebuild_path_is_in_the_directory_of_the_file() {
        let dir = Path::new("/app");
        assert_eq!(program_in(dir, "./gen.sh"), Path::new("/app/./gen.sh"));
        assert_eq!(program_in(dir, "tools/gen"), Path::new("/app/tools/gen"));
        assert_eq!(program_in(dir, "/usr/bin/make"), Path::new("/usr/bin/make"));
        assert_eq!(program_in(dir, "make"), Path::new("make"));
    }

    #[tokio::test]
    async fn a_prebuild_runs_in_the_directory_of_the_file_and_ends_with_stories() {
        use crate::process::{Cancelled, cancellation};
        let tools = setup(&format!(
            "{COMPLETE}[prebuild]\nios = [\"./gen.sh\", \"one\"]\nandroid = [\"tools/slow.sh\"]\n"
        ));
        tools.script("app/gen.sh", r#"echo "$PWD $1" >> "$TEST/ran""#);
        tools.script(
            "app/tools/slow.sh",
            r#"sleep 300 & echo $! > "$TEST/child"; touch "$TEST/started"; sleep 300"#,
        );
        // Stories may start anywhere in the app.
        let project = Project::find(&tools.path("app/src/deep")).unwrap().unwrap();
        let (canceller, cancel) = cancellation();
        project
            .prebuild(&tools.env, &cancel, Platform::Ios)
            .await
            .unwrap();
        assert_eq!(
            tools.read("ran"),
            format!("{} one\n", tools.path("app").display())
        );
        // Ctrl+C ends the command and what it started in the background.
        let cancelled = async {
            while !tools.path("started").exists() {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            canceller.cancel();
        };
        let (result, ()) = tokio::join!(
            project.prebuild(&tools.env, &cancel, Platform::Android),
            cancelled
        );
        assert!(result.unwrap_err().is::<Cancelled>());
        let child = tools.read("child").trim().parse().unwrap();
        let child = rustix::process::Pid::from_raw(child).unwrap();
        assert!(rustix::process::test_kill_process(child).is_err());
    }

    #[test]
    fn the_device_has_defaults_and_checks_what_you_set() {
        let device = |text: &str| -> Result<Device> {
            let tools = setup(&format!("{COMPLETE}{text}"));
            Ok(Project::find(&tools.path("app"))?.unwrap().device.clone())
        };
        assert_eq!(device("").unwrap(), Device::default());
        assert_eq!(device("").unwrap().apple_locale(), "en_US");
        let tokyo = device("[device]\nlocale = \"ja-JP\"\ntimezone = \"Asia/Tokyo\"\n").unwrap();
        assert_eq!((&*tokyo.locale, &*tokyo.timezone), ("ja-JP", "Asia/Tokyo"));
        assert_eq!(
            device("[device]\nlocale = \"ja\"\n").unwrap().timezone,
            "UTC"
        );
        let deep = device("[device]\ntimezone = \"America/Argentina/Buenos_Aires\"\n");
        assert_eq!(deep.unwrap().timezone, "America/Argentina/Buenos_Aires");
        for (text, problem) in [
            ("locale = \"ja_JP\"", "language tag"),
            ("locale = \"en-US; rm\"", "language tag"),
            ("locale = \"\"", "language tag"),
            ("timezone = \"Mars/Base\"", "zoneinfo"),
            ("timezone = \"../../etc/passwd\"", "zoneinfo"),
            ("timezone = \"/usr/share/zoneinfo/UTC\"", "zoneinfo"),
            ("timezone = \"Asia\"", "zoneinfo"),
            ("timezone = \"utc\"", "zoneinfo"),
            ("timezone = \"asia/tokyo\"", "zoneinfo"),
            ("timezone = \"Asia/./Tokyo\"", "zoneinfo"),
            ("timezone = \"Asia//Tokyo\"", "zoneinfo"),
            ("timezone = \"zone.tab\"", "zoneinfo"),
            ("night = true", "night"),
        ] {
            let error = format!("{:#}", device(&format!("[device]\n{text}\n")).unwrap_err());
            assert!(
                error.contains("stories.toml") && error.contains(problem),
                "{error}"
            );
        }
    }

    #[test]
    fn the_stage_has_a_default_and_limits() {
        let stage = |text: &str| -> Result<Stage> {
            let tools = setup(&format!("{text}\n{COMPLETE}"));
            Ok(Project::find(&tools.path("app"))?.unwrap().stage)
        };
        assert_eq!(stage("").unwrap(), Stage::default());
        assert_eq!(
            stage("stage = [240, 400]").unwrap(),
            Stage::new(240, 400).unwrap()
        );
        for text in [
            "stage = [400, 240]",
            "stage = [240]",
            "stage = [240, 400, 1]",
            "stage = \"240x400\"",
        ] {
            let error = format!("{:#}", stage(text).unwrap_err());
            assert!(
                error.contains("stories.toml") && error.contains("stage"),
                "{error}"
            );
        }
    }

    #[test]
    fn one_platform_is_enough() {
        let tools = setup("stories = \"ui/stories\"\nios = \"ui\"\n");
        let project = Project::find(&tools.path("app")).unwrap().unwrap();
        assert_eq!(project.platforms(), [Platform::Ios]);
    }

    #[test]
    fn build_products_are_not_sources() {
        let tools = Tools::new();
        for name in ["B.kt", "a/A.kt", "a/A.swift", "target/T.kt", ".gradle/G.kt"] {
            tools.write(&format!("ui/{name}"), "");
        }
        let expected = ["ui/B.kt", "ui/a/A.kt"].map(|name| tools.path(name));
        assert_eq!(files(&tools.path("ui"), "kt"), expected);
    }
}
