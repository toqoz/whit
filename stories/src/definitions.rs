//! The stories that the Rust package of your app describes.
use crate::{
    process::{Cancel, Env, Group},
    project::Project,
    report::Platform,
};
use anyhow::{Context, Result, bail, ensure};
use heck::ToKebabCase;
use sha2::{Digest, Sha256};
use std::process::Stdio;
use tokio::io::AsyncReadExt;
use whit_story::wire::{self, Stories, Story};

#[derive(Clone, Debug)]
pub struct Entry {
    /// The same in both apps and in the address of the page.
    pub id: String,
    pub story: Story,
}

impl Entry {
    pub fn is_on(&self, platform: Platform) -> bool {
        self.story.only.is_none_or(|only| {
            only == match platform {
                Platform::Ios => wire::Platform::Ios,
                Platform::Android => wire::Platform::Android,
            }
        })
    }
}

/// Build the package and let it list its stories.
pub async fn load(env: &Env, cancel: &Cancel, project: &Project) -> Result<Vec<Entry>> {
    say!("[stories] Reading {}", project.stories.display());
    let mut command = env.command("cargo");
    command
        .args(["run", "--quiet", "--manifest-path"])
        .arg(project.stories.join("Cargo.toml"))
        .current_dir(&project.stories)
        .stdout(Stdio::piped())
        // Cargo shows its own progress and errors.
        .stderr(Stdio::inherit());
    let mut cargo = Group::spawn(&mut command).context("starting Cargo")?;
    let mut stdout = cargo.child.stdout.take().unwrap();
    let run = async {
        let mut text = String::new();
        stdout.read_to_string(&mut text).await?;
        Ok((cargo.wait().await?, text))
    };
    let result = cancel.guard(run).await;
    cargo.stop().await;
    let (status, text) = result?;
    ensure!(
        status.success(),
        "Cargo could not run the stories ({status})"
    );
    read(&text)
}

fn read(text: &str) -> Result<Vec<Entry>> {
    #[derive(serde::Deserialize)]
    struct Version {
        version: u32,
    }
    let Version { version } = serde_json::from_str(text)
        .context("the stories printed something else. End `main` with `whit_story::export`")?;
    ensure!(
        version == wire::VERSION,
        "this whit reads version {} of whit-story's format, not {version}",
        wire::VERSION
    );
    let Stories { stories, .. } = serde_json::from_str(text)?;
    ensure!(!stories.is_empty(), "there are no stories");
    let mut entries: Vec<Entry> = vec![];
    for story in stories {
        let id = id(&story);
        if let Some(Entry { story: other, .. }) = entries.iter().find(|other| other.id == id) {
            bail!(
                "the stories {:?} of {} and {:?} of {} would have the same address #{id}. \
                 Change one title",
                other.title,
                other.component,
                story.title,
                story.component
            );
        }
        ensure!(
            !story.title.trim().is_empty() && story.title.chars().count() <= 48,
            "the title {:?} is empty or longer than 48 characters",
            story.title
        );
        entries.push(Entry { id, story });
    }
    Ok(entries)
}

/// The screen that both apps start on. No story can have its ID.
pub const PAD: &str = "position-pad";

/// Readable where possible, and always valid. It stays the same when other
/// stories come and go.
fn id(story: &Story) -> String {
    let component = story.component.to_kebab_case();
    let title: Vec<_> = story
        .title
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    let id = format!("{component}-{}", title.join("-"));
    let plain = story
        .title
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || " -'.,".contains(c));
    if plain && !title.is_empty() && id != PAD && crate::bridge::is_id(&id) {
        return id;
    }
    let hash = format!(
        "{:x}",
        Sha256::digest(format!("{} {}", story.component, story.title))
    );
    let short: String = component.chars().filter(char::is_ascii).take(32).collect();
    let short = short.trim_matches('-');
    format!(
        "{}-{}",
        if short.is_empty() { "story" } else { short },
        &hash[..8]
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{process::cancellation, testing::Tools};
    use whit_story::wire::VERSION;

    fn story(component: &str, title: &str) -> Story {
        Story {
            component: component.into(),
            title: title.into(),
            only: None,
            args: vec![],
        }
    }

    fn print(version: u32, stories: Vec<Story>) -> String {
        serde_json::to_string(&Stories { version, stories }).unwrap()
    }

    #[test]
    fn an_id_is_readable_or_at_least_unique() {
        assert_eq!(id(&story("Rating", "Three stars")), "rating-three-stars");
        assert_eq!(id(&story("SearchField", "Don't")), "search-field-don-t");
        let long = "a very long title that says everything there is";
        let ids = [
            ("Rating", "未評価"),
            ("Rating", "3つ星"),
            ("Rating", "5つ星"),
            ("Rating", "5 / 5"),
            ("Rating", "5 * 5"),
            ("Rating", long),
            ("評価", "Empty"),
            ("AComponentWithAnExtremelyLongNameThatGoesOn", "Empty"),
            ("Position", "Pad"),
        ]
        .map(|(component, title)| id(&story(component, title)));
        for (i, id) in ids.iter().enumerate() {
            assert!(crate::bridge::is_id(id) && id != PAD, "{id}");
            assert!(!ids[..i].contains(id), "{id}");
        }
    }

    #[test]
    fn rejects_what_it_cannot_show() {
        for (text, problem) in [
            ("hello".into(), "whit_story::export"),
            (print(VERSION + 1, vec![]), "version"),
            (print(VERSION, vec![]), "no stories"),
            (
                print(VERSION, vec![story("A", "One"), story("A", "one")]),
                "\"One\" of A and \"one\" of A",
            ),
            (
                print(VERSION, vec![story("A", "Don't"), story("A", "Don t")]),
                "\"Don't\" of A and \"Don t\" of A",
            ),
            (
                print(
                    VERSION,
                    vec![story("Chip", "Big one"), story("ChipBig", "One")],
                ),
                "\"Big one\" of Chip and \"One\" of ChipBig",
            ),
            (print(VERSION, vec![story("A", " ")]), "title"),
        ] {
            let error = format!("{:#}", read(&text).unwrap_err());
            assert!(error.contains(problem), "{error}");
        }
    }

    #[tokio::test]
    async fn runs_the_package_of_the_app() {
        let tools = Tools::new();
        tools.write("app/stories/Cargo.toml", "");
        tools.write("app/Package.swift", "");
        tools.write("app/stories.toml", "stories = \"stories\"\nios = \".\"\n");
        tools.write("printed", print(VERSION, vec![story("Badge", "12")]));
        tools.script(
            "cargo",
            r#"[[ $1 == run && $4 == */app/stories/Cargo.toml && $PWD == */app/stories ]] || exit 1
cat "$TEST/printed""#,
        );
        let project = Project::find(&tools.path("app")).unwrap().unwrap();
        let (canceller, cancel) = cancellation();
        let entries = load(&tools.env, &cancel, &project).await.unwrap();
        assert_eq!(entries[0].id, "badge-12");

        tools.script("cargo", "exit 101");
        let failed = load(&tools.env, &cancel, &project).await.unwrap_err();
        assert!(failed.to_string().contains("Cargo could not"), "{failed}");
        // A build can take long. A signal must not wait for it.
        tools.script("cargo", "exec sleep 60");
        canceller.cancel();
        assert!(load(&tools.env, &cancel, &project).await.is_err());
    }
}
