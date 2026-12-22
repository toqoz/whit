//! The components of your own app, as `stories.toml` describes them.
use crate::report::Platform;
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

const FILE: &str = "stories.toml";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    ios: Option<Ios>,
    android: Option<Android>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ios {
    /// A directory of Swift files that register the stories.
    pub stories: PathBuf,
    /// The Swift package that has the components.
    pub package: PathBuf,
    pub products: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Android {
    /// A directory of Kotlin files that register the stories.
    pub stories: PathBuf,
    /// The Gradle build that has the components.
    pub project: PathBuf,
    pub modules: Vec<String>,
}

#[derive(Debug)]
pub struct Project {
    pub file: PathBuf,
    pub ios: Option<Ios>,
    pub android: Option<Android>,
}

/// What the session builds.
#[derive(Clone, Debug)]
pub struct Sources {
    /// The unpacked `ios`, `android` and `smoke.mjs`.
    pub dir: PathBuf,
    /// Your app. Without it, the Stories app shows its sample components.
    pub project: Option<Arc<Project>>,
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
        let mut manifest: Manifest = toml::from_str(&fs::read_to_string(&file)?)?;
        let root = file.parent().unwrap();
        let locate =
            |path: &mut PathBuf, needs: &str, found: &dyn Fn(&Path) -> bool| -> Result<()> {
                let full = root.join(&*path);
                ensure!(found(&full), "expected {needs} in {}", full.display());
                *path = full.canonicalize()?;
                Ok(())
            };
        if let Some(ios) = &mut manifest.ios {
            locate(&mut ios.stories, "Swift files", &|dir| {
                !files(dir, "swift").is_empty()
            })?;
            locate(&mut ios.package, "Package.swift", &|dir| {
                dir.join("Package.swift").is_file()
            })?;
            ensure!(
                !ios.products.is_empty(),
                "name the products of the Swift package"
            );
        }
        if let Some(android) = &mut manifest.android {
            locate(&mut android.stories, "Kotlin files", &|dir| {
                !files(dir, "kt").is_empty()
            })?;
            locate(&mut android.project, "a Gradle settings file", &|dir| {
                ["settings.gradle.kts", "settings.gradle"]
                    .iter()
                    .any(|name| dir.join(name).is_file())
            })?;
            ensure!(
                !android.modules.is_empty(),
                "name the Gradle modules that have the components"
            );
            for module in &android.modules {
                let valid = module.strip_prefix(':').is_some_and(|path| {
                    path.split(':').all(|name| {
                        !name.is_empty()
                            && name
                                .chars()
                                .all(|c| c.is_alphanumeric() || "-_.".contains(c))
                    })
                });
                ensure!(
                    valid,
                    "expected a Gradle module like \":components\", not {module:?}"
                );
            }
        }
        ensure!(
            manifest.ios.is_some() || manifest.android.is_some(),
            "add [ios], [android] or both"
        );
        Ok(Self {
            file,
            ios: manifest.ios,
            android: manifest.android,
        })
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

/// Every file of this type, in a stable order.
pub fn files(dir: &Path, extension: &str) -> Vec<PathBuf> {
    let mut found = vec![];
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(files(&path, extension));
        } else if path.extension().is_some_and(|end| end == extension) {
            found.push(path);
        }
    }
    found.sort();
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Tools;

    const COMPLETE: &str = r#"
[ios]
stories = "ios/Stories"
package = "ios/Kit"
products = ["Kit"]

[android]
stories = "android/stories"
project = "android"
modules = [":kit", ":ui:cards"]
"#;

    fn setup(text: &str) -> Tools {
        let tools = Tools::new();
        for name in [
            "app/ios/Stories/More/B.swift",
            "app/ios/Stories/A.swift",
            "app/ios/Kit/Package.swift",
            "app/android/stories/Stories.kt",
            "app/android/settings.gradle.kts",
            "app/src/deep/file",
        ] {
            tools.write(name, "");
        }
        tools.write("app/stories.toml", text);
        tools
    }

    fn read(text: &str) -> Result<Option<Project>> {
        Project::find(&setup(text).path("app"))
    }

    #[test]
    fn is_found_from_any_directory_of_the_app() {
        let tools = setup(COMPLETE);
        for start in ["app", "app/src/deep"] {
            let project = Project::find(&tools.path(start)).unwrap().unwrap();
            assert_eq!(project.ios.unwrap().package, tools.path("app/ios/Kit"));
            assert_eq!(project.android.unwrap().modules, [":kit", ":ui:cards"]);
        }
        assert!(Project::find(&tools.path("")).unwrap().is_none());
        let swift = files(&tools.path("app/ios/Stories"), "swift");
        assert_eq!(
            swift,
            [
                tools.path("app/ios/Stories/A.swift"),
                tools.path("app/ios/Stories/More/B.swift")
            ]
        );
    }

    #[test]
    fn one_platform_is_enough() {
        let android = &COMPLETE[COMPLETE.find("[android]").unwrap()..];
        assert!(read(android).unwrap().unwrap().ios.is_none());
        let ios = &COMPLETE[..COMPLETE.find("[android]").unwrap()];
        assert!(read(ios).unwrap().unwrap().android.is_none());
    }

    #[test]
    fn a_mistake_names_the_file_and_the_problem() {
        for (from, to, problem) in [
            ("ios/Kit", "ios/Other", "Package.swift"),
            ("ios/Stories", "android/stories", "Swift files"),
            ("android/stories", "ios/Stories", "Kotlin files"),
            (
                "project = \"android\"",
                "project = \"ios\"",
                "Gradle settings file",
            ),
            ("\":kit\"", "\"kit\"", "\"kit\""),
            ("\":kit\"", "\":kit,:other\"", ":kit,:other"),
            ("[\"Kit\"]", "[]", "products"),
            ("products", "product", "product"),
        ] {
            assert!(COMPLETE.contains(from), "{from}");
            let error = format!("{:#}", read(&COMPLETE.replace(from, to)).unwrap_err());
            assert!(
                error.contains("stories.toml") && error.contains(problem),
                "{error}"
            );
        }
        assert!(read("").is_err());
    }
}
