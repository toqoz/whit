//! Find the Android tools and image, and check them without starting any.
use crate::{
    Android,
    doctor::Report,
    process::{Env, executable},
    project::Sources,
};
use anyhow::{Result, ensure};
use std::path::{Path, PathBuf};

pub fn sdk(env: &Env) -> Option<PathBuf> {
    let root = env
        .path("ANDROID_HOME")
        .or_else(|| env.path("ANDROID_SDK_ROOT"))
        .or_else(|| {
            let default = env.home()?.join("Library/Android/sdk");
            (cfg!(target_os = "macos") && default.is_dir()).then_some(default)
        })?;
    Some(root.canonicalize().unwrap_or(root))
}

pub fn avdmanager(sdk: &Path) -> PathBuf {
    let tools = sdk.join("cmdline-tools");
    let latest = tools.join("latest/bin/avdmanager");
    if executable(&latest) {
        return latest;
    }
    let version = |path: &Path| -> Vec<u32> {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        name.split(|c: char| !c.is_ascii_digit())
            .filter_map(|part| part.parse().ok())
            .collect()
    };
    let installed = tools
        .read_dir()
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path());
    installed
        .filter(|path| executable(&path.join("bin/avdmanager")))
        .max_by_key(|path| version(path))
        .map_or(latest, |path| path.join("bin/avdmanager"))
}

#[derive(Debug, PartialEq)]
pub struct Virtual {
    pub api: String,
    pub abi: String,
    pub gpu: String,
}

impl Virtual {
    pub fn read(env: &Env) -> Result<Self> {
        let arch = if cfg!(target_arch = "aarch64") {
            "arm64-v8a"
        } else {
            "x86_64"
        };
        let device = Self {
            api: env.get("WHIT_ANDROID_API").unwrap_or("36").to_owned(),
            abi: env.get("WHIT_ABI").unwrap_or(arch).to_owned(),
            gpu: env.get("WHIT_GPU").unwrap_or("swiftshader").to_owned(),
        };
        let mut errors = vec![];
        if !["34", "35", "36"].contains(&&*device.api) {
            errors.push("WHIT_ANDROID_API=34, 35 or 36");
        }
        if !["arm64-v8a", "x86_64"].contains(&&*device.abi) {
            errors.push("WHIT_ABI=arm64-v8a or x86_64");
        }
        if !["host", "swiftshader"].contains(&&*device.gpu) {
            errors.push("WHIT_GPU=host or swiftshader");
        }
        ensure!(errors.is_empty(), "Expected {}", errors.join(", "));
        Ok(device)
    }

    pub fn image(&self) -> String {
        format!("system-images;android-{};default;{}", self.api, self.abi)
    }
}

/// Quote a path or package name for a shell only when it needs it.
fn quote(text: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-+:@%".contains(c);
    if !text.is_empty() && text.chars().all(plain) {
        text.to_owned()
    } else {
        format!("'{}'", text.replace('\'', r"'\''"))
    }
}

/// Ask for the help of the command, which does not download the apksim pack. A
/// CLI without the command prints its general help and succeeds as well.
async fn offers_apksim(env: &Env) -> bool {
    let mut env = env.clone();
    env.set("ANDROID_CLI_APKSIM", "1");
    env.probe("android", &["--no-metrics", "apksim", "--help"])
        .await
        .is_some_and(|help| help.contains("android apksim"))
}

pub async fn check(env: &mut Env, sources: &Sources, runtime: Android, report: &mut Report) {
    if runtime == Android::Apksim {
        let supported = cfg!(any(
            all(target_os = "linux", target_arch = "x86_64"),
            all(target_os = "macos", target_arch = "aarch64")
        ));
        report.check(
            supported,
            "apksim host",
            "Use Linux x86_64 or macOS arm64, or pass --emulator",
        );
        report.check(
            env.which("android").is_some(),
            "Android CLI on PATH",
            "Install Android CLI (https://github.com/toqoz/whit/tree/main/stories#setup) or pass --emulator",
        );
        // This takes most of a second. A launch reports the CLI's own error.
        if report.verbose && env.which("android").is_some() {
            report.check(
                offers_apksim(env).await,
                "Android CLI with apksim",
                "Update Android CLI (https://github.com/toqoz/whit/tree/main/stories#setup) or pass --emulator",
            );
        }
        if cfg!(target_os = "macos") {
            report.check(
                env.which("lsof").is_some(),
                "lsof",
                "Include /usr/sbin on PATH",
            );
        }
        if super::apk::current(sources) {
            report.check(true, "Android Stories APK up to date", "");
            return;
        }
        report.check(true, "Android Stories APK will be built on launch", "");
    }

    // Only Gradle needs the SDK. Give it a single canonical path even when
    // Home Manager exports both names through different symlinks.
    let sdk = sdk(env);
    let legacy = env
        .remove("ANDROID_SDK_ROOT")
        .filter(|path| !path.as_os_str().is_empty());
    if let Some(sdk) = &sdk {
        env.set("ANDROID_HOME", sdk);
    }
    if let (Some(legacy), Some(sdk)) = (legacy, &sdk) {
        report_conflict(&legacy, sdk, report);
    }

    // Follow gradlew's JAVA_HOME precedence. Running the wrapper itself can
    // download Gradle and populate a local cache, even for --version.
    let java = env
        .path("JAVA_HOME")
        .map_or("java".into(), |home| home.join("bin/java"));
    let settings = env
        .probe(&java, &["-XshowSettings:properties", "-version"])
        .await
        .unwrap_or_default();
    let setting = |name: &str| {
        settings
            .lines()
            .find_map(|line| line.trim().strip_prefix(name)?.strip_prefix(" = "))
    };
    let version = setting("java.version");
    let compiler =
        setting("java.home").is_some_and(|home| executable(&Path::new(home).join("bin/javac")));
    let major = version.and_then(|text| {
        text.split(|c: char| !c.is_ascii_digit())
            .next()?
            .parse::<u32>()
            .ok()
    });
    let mut label = format!("Java {}", version.unwrap_or("unavailable"));
    if version.is_some() && !compiler {
        label += " (javac missing)";
    }
    report.check(
        compiler && major.is_some_and(|major| (17..=25).contains(&major)),
        label,
        "Set JAVA_HOME to a JDK 17–25 installation",
    );

    let mut image = None;
    if runtime == Android::Emulator {
        match Virtual::read(env) {
            Ok(device) => image = Some(device.image()),
            Err(error) => report.check(false, "Emulator settings", error.to_string()),
        }
    }
    let label = sdk
        .as_ref()
        .map_or("unavailable".into(), |path| path.display().to_string());
    let sdk = sdk.filter(|path| path.is_dir());
    report.check(
        sdk.is_some(),
        format!("Android SDK {label}"),
        "Set ANDROID_HOME to your Android SDK directory",
    );
    let Some(sdk) = sdk else { return };

    let manager = avdmanager(&sdk);
    let installer = manager.with_file_name("sdkmanager");
    let mut package = |name: &str, present: bool, label: &str| {
        let fix = if executable(&installer) {
            format!("{} {}", quote(&installer.to_string_lossy()), quote(name))
        } else {
            format!("Install {name} in Android Studio SDK Manager")
        };
        report.check(present, label, fix);
    };
    // Your own build chooses these, and names what is missing.
    if sources.project.is_none() {
        let platform = "platforms;android-36";
        package(
            platform,
            sdk.join("platforms/android-36/android.jar").is_file(),
            platform,
        );
        let build_tools = "build-tools;36.0.0";
        package(
            build_tools,
            executable(&sdk.join("build-tools/36.0.0/aapt2")),
            build_tools,
        );
    }
    if runtime == Android::Apksim {
        return;
    }
    package(
        "cmdline-tools;latest",
        executable(&manager),
        "Command-line tools (avdmanager)",
    );
    package(
        "platform-tools",
        executable(&sdk.join("platform-tools/adb")),
        "Platform tools (adb)",
    );
    let emulator = sdk.join("emulator/emulator");
    package("emulator", executable(&emulator), "emulator");
    if let Some(image) = image {
        let directory = image
            .split(';')
            .fold(sdk.clone(), |path, part| path.join(part));
        package(&image, directory.join("system.img").is_file(), &image);
    }
    if executable(&emulator) {
        let result = env
            .probe(&emulator, &["-accel-check"])
            .await
            .unwrap_or_default();
        report.check(
            result.lines().any(|line| line.trim() == "0"),
            "Hardware acceleration",
            "Check access to KVM on Linux or Hypervisor.framework on macOS",
        );
    }
}

fn report_conflict(legacy: &Path, sdk: &Path, report: &mut Report) {
    if legacy.canonicalize().unwrap_or(legacy.to_owned()) != sdk {
        report.check(
            false,
            format!(
                "ANDROID_HOME={} conflicts with ANDROID_SDK_ROOT={}",
                sdk.display(),
                legacy.display()
            ),
            "Set ANDROID_HOME to the intended SDK and unset ANDROID_SDK_ROOT",
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{APKSIM_HELP, Tools};

    fn setup() -> (Tools, PathBuf) {
        let mut tools = Tools::new();
        let sdk = tools.path("Android SDK");
        for name in [
            "Android SDK/cmdline-tools/12.0/bin/avdmanager",
            "Android SDK/cmdline-tools/9.0/bin/avdmanager",
            "Android SDK/cmdline-tools/12.0/bin/sdkmanager",
            "Android SDK/system-images/android-36/default/x86_64/system.img",
            "Android SDK/platform-tools/adb",
            "Android SDK/platforms/android-36/android.jar",
            "Android SDK/build-tools/36.0.0/aapt2",
            "Java Home/bin/javac",
        ] {
            tools.script(name, "exit 1");
        }
        tools.script(
            "Android SDK/emulator/emulator",
            r#"[ "$1" = -accel-check ]; echo accel:; cat "$TEST/accel""#,
        );
        tools.script(
            "Java Home/bin/java",
            r#"echo "    java.home = $JAVA_HOME"; echo "    java.version = $(cat "$TEST/java")""#,
        );
        tools.write("java", "25.0.5.1");
        tools.write("accel", "0\naccel\n");
        tools.env.set("ANDROID_SDK_ROOT", &sdk);
        tools.env.set("JAVA_HOME", tools.path("Java Home"));
        tools.env.set("WHIT_ABI", "x86_64");
        (tools, sdk)
    }

    async fn results(tools: &Tools, runtime: Android) -> Report {
        let mut report = Report::new("test", true);
        check(
            &mut tools.env.clone(),
            &tools.sources(),
            runtime,
            &mut report,
        )
        .await;
        report
    }

    #[tokio::test]
    async fn accepts_jdk_25_and_the_newest_numbered_tools() {
        let (tools, sdk) = setup();
        assert_eq!(
            avdmanager(&sdk),
            sdk.join("cmdline-tools/12.0/bin/avdmanager")
        );
        let report = results(&tools, Android::Emulator).await;
        assert!(report.ok());
        assert_eq!(
            report.fix("Java 25.0.5.1"),
            "Set JAVA_HOME to a JDK 17–25 installation"
        );
        report.fix("system-images;android-36;default;x86_64");
    }

    #[tokio::test]
    async fn collects_errors_and_quotes_the_package_to_install() {
        let (mut tools, sdk) = setup();
        tools.env.set("WHIT_ANDROID_API", "34");
        tools.write("java", "26.0.1");
        tools.write("accel", "12\n");
        let report = results(&tools, Android::Emulator).await;
        let image = "system-images;android-34;default;x86_64";
        assert_eq!(
            report.failures(),
            ["Hardware acceleration", "Java 26.0.1", image]
        );
        let installer = sdk.join("cmdline-tools/12.0/bin/sdkmanager");
        assert_eq!(
            report.fix(image),
            format!("'{}' '{image}'", installer.display())
        );
    }

    #[tokio::test]
    async fn bad_settings_and_a_missing_sdk_do_not_hide_java_errors() {
        let (mut tools, sdk) = setup();
        let missing = sdk.join("missing");
        tools.env.set("ANDROID_HOME", &missing);
        tools.env.set("WHIT_ABI", "../bad");
        tools.env.set("WHIT_GPU", "invalid");
        std::fs::remove_file(tools.path("Java Home/bin/javac")).unwrap();
        tools.write("java", "17.0.1");
        let report = results(&tools, Android::Emulator).await;
        let failures = report.failures();
        assert!(failures.contains(&"Java 17.0.1 (javac missing)"));
        assert!(failures.contains(&&*format!("Android SDK {}", missing.display())));
        assert!(
            failures
                .iter()
                .any(|label| label.contains("conflicts with ANDROID_SDK_ROOT"))
        );
        assert!(report.fix("Emulator settings").contains("WHIT_ABI"));
        assert!(report.fix("Emulator settings").contains("WHIT_GPU"));
    }

    #[tokio::test]
    async fn gradle_gets_one_sdk_path_through_symlinks() {
        let (mut tools, sdk) = setup();
        let link = tools.path("link");
        std::os::unix::fs::symlink(&sdk, &link).unwrap();
        for home in [Some(&link), Some(&sdk), None] {
            tools.env.set("ANDROID_SDK_ROOT", &link);
            match home {
                Some(home) => tools.env.set("ANDROID_HOME", home),
                None => drop(tools.env.remove("ANDROID_HOME")),
            }
            let mut env = tools.env.clone();
            let mut report = Report::new("test", false);
            check(&mut env, &tools.sources(), Android::Emulator, &mut report).await;
            assert!(report.ok(), "{:?}", report.failures());
            assert_eq!(
                env.path("ANDROID_HOME").unwrap(),
                sdk.canonicalize().unwrap()
            );
            assert!(env.path("ANDROID_SDK_ROOT").is_none());
        }
    }

    #[tokio::test]
    async fn apksim_needs_build_tools_only_to_build() {
        let (mut tools, _) = setup();
        tools.env.set("WHIT_GPU", "invalid");
        tools.script("lsof", "exit 1");
        let report = results(&tools, Android::Apksim).await;
        assert_eq!(report.failures(), ["Android CLI on PATH"]);
        assert!(report.fix("Android CLI on PATH").contains("--emulator"));
        // A CLI without the command answers with its general help.
        tools.script("android", "echo 'Usage: android [COMMAND]'");
        let report = results(&tools, Android::Apksim).await;
        assert_eq!(report.failures(), ["Android CLI with apksim"]);
        assert!(report.fix("Android CLI with apksim").contains("--emulator"));
        tools.script("android", APKSIM_HELP);
        let report = results(&tools, Android::Apksim).await;
        assert!(report.ok(), "{:?}", report.failures());
        report.fix("platforms;android-36");
        assert!(!report.has("emulator") && !report.has("Hardware acceleration"));

        crate::android::apk::tests::fake_build(&tools);
        tools.env.set("ANDROID_HOME", "/missing");
        tools.env.set("JAVA_HOME", "/missing");
        let report = results(&tools, Android::Apksim).await;
        assert!(report.ok() && report.has("Android Stories APK up to date"));
    }
}
