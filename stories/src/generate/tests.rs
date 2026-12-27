use super::*;
use crate::testing::Tools;
use whit_story::{
    Action, Arg, Component, story,
    wire::{Platform as Only, Story},
};

#[derive(Arg)]
enum Tone {
    VeryLoud,
}

#[derive(Arg)]
enum Size {
    ExtraLarge,
}

#[derive(Arg)]
struct Item {
    id: i64,
    label: String,
}

#[derive(Component)]
struct Notice {
    #[bind]
    text: &'static str,
    #[bind]
    tone: Tone,
    size: Size,
    items: Vec<Item>,
    ratio: f32,
    r#in: Option<bool>,
    #[bind]
    chosen: Option<u32>,
    on_close: Action,
}

#[derive(Component)]
struct Plain;

fn entries(stories: Vec<Story>) -> Vec<Entry> {
    stories
        .into_iter()
        .enumerate()
        .map(|(i, story)| Entry {
            id: format!("story-{i}"),
            story,
        })
        .collect()
}

fn notice() -> Story {
    story(
        "Costs $5",
        Notice {
            text: "“$a” \"b\"\n\\",
            tone: Tone::VeryLoud,
            size: Size::ExtraLarge,
            items: vec![Item {
                id: 1,
                label: "One".into(),
            }],
            ratio: 0.5,
            r#in: Some(true),
            chosen: None,
            on_close: Action,
        },
    )
}

fn app() -> Tools {
    let tools = Tools::new();
    tools.write(
        "ui/Notice.kt",
        "package kit.notice\n\nenum class Tone { VeryLoud }\n\n@Composable\nfun Notice() {}\n",
    );
    tools.write(
        "ui/Models.kt",
        "package kit\ndata class Item(val id: Long)\nenum class Size { SMALL, EXTRA_LARGE }\n",
    );
    // An extension and a test for another component have the name in them.
    tools.write(
        "ui/Other.kt",
        "package kit.other\nfun Row.Notice() {}\nfun NoticeTest() = Notice()\nfun <T> Plain() {}\n",
    );
    tools.write("stories/Cargo.toml", "");
    tools
}

#[test]
fn swift_takes_the_types_from_the_component() {
    let tools = app();
    let modules = [Module {
        name: "Kit".into(),
        source: true,
    }];
    let write = |stories| swift(&entries(stories), &modules, &tools.path("stories"));
    assert_eq!(
        write(vec![notice()]),
        r#"// Written by `whit stories` from the stories in Rust.
@testable import Kit

@MainActor let stories: [Story] = [
    Story("story-0", "Costs $5") { StoryState("“$a” \"b\"\n\\") { text in StoryState(.veryLoud) { tone in StoryState(nil) { chosen in Notice(text: text, tone: tone, size: .extraLarge, items: [.init(id: 1, label: "One")], ratio: 0.5, in: true, chosen: chosen, onClose: {}) } } } },
]
"#
    );
    tools.write("stories/Stage.swift", "");
    let staged = write(vec![story("Plain", Plain)]);
    assert!(staged.contains("{ Stage { Plain() } }"), "{staged}");
}

#[test]
fn kotlin_imports_what_the_stories_name() {
    let tools = app();
    let write = |stories| {
        kotlin(
            &entries(stories),
            &[&tools.path("ui")],
            &tools.path("stories"),
        )
    };
    assert_eq!(
        write(vec![notice()]).unwrap(),
        r#"// Written by `whit stories` from the stories in Rust.
package stories

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import dev.whit.stories.Story
import kit.Item
import kit.Size
import kit.notice.Notice
import kit.notice.Tone

val stories = listOf<Story>(
    Story("story-0", "Costs \$5") {
        var text by remember { mutableStateOf<String>("“\$a” \"b\"\n\\") }
        var tone by remember { mutableStateOf<Tone>(Tone.VeryLoud) }
        var chosen by remember { mutableStateOf<UInt?>(null) }
        Notice(text = text, onTextChange = { text = it }, tone = tone, onToneChange = { tone = it }, size = Size.EXTRA_LARGE, items = listOf<Item>(Item(id = 1L, label = "One")), ratio = 0.5f, `in` = true, chosen = chosen, onChosenChange = { chosen = it }, onClose = {})
    },
)
"#
    );
    // The stories can have components and a stage of their own.
    tools.write(
        "stories/Stage.kt",
        "package mine\n@Composable fun Stage() {}",
    );
    let staged = write(vec![story("Plain", Plain)]).unwrap();
    assert!(staged.contains("Stage { Plain() }"), "{staged}");
    assert!(staged.contains("import mine.Stage\n"), "{staged}");
    assert!(staged.contains("import kit.other.Plain\n"), "{staged}");
}

#[test]
fn a_stage_in_the_components_is_an_ordinary_component() {
    let tools = app();
    tools.write("ui/Stage.kt", "package kit\nfun Stage() {}");
    let plain = kotlin(
        &entries(vec![story("Plain", Plain)]),
        &[&tools.path("ui")],
        &tools.path("stories"),
    );
    assert!(!plain.unwrap().contains("Stage"));
}

#[test]
fn a_missing_or_ambiguous_component_is_reported_before_the_build() {
    let tools = app();
    let write = |stories| {
        kotlin(
            &entries(stories),
            &[&tools.path("ui")],
            &tools.path("stories"),
        )
    };
    let mut missing = story("Plain", Plain);
    missing.component = "Rating".into();
    let error = write(vec![missing.clone()]).unwrap_err().to_string();
    assert!(error.contains("no Kotlin `fun Rating`"), "{error}");
    // It needs no counterpart if the story is for iOS.
    missing.only = Some(Only::Ios);
    assert!(!write(vec![missing.clone()]).unwrap().contains("Rating"));
    let modules = [Module {
        name: "Kit".into(),
        source: true,
    }];
    let own = |stories| swift(&entries(stories), &modules, &tools.path("stories"));
    assert!(own(vec![missing.clone()]).contains("Rating()"));
    missing.only = Some(Only::Android);
    assert!(!own(vec![missing]).contains("Rating"));

    tools.write("ui/Copy.kt", "package copy\nfun Plain() {}");
    let error = write(vec![story("Plain", Plain)]).unwrap_err().to_string();
    assert!(error.contains("copy, kit.other"), "{error}");

    tools.write("ui/Copy.kt", "fun Rating() {}");
    let mut loose = story("Plain", Plain);
    loose.component = "Rating".into();
    let error = write(vec![loose]).unwrap_err().to_string();
    assert!(error.contains("Rating has no `package` line"), "{error}");
}

#[test]
fn tests_beside_the_components_do_not_declare_them() {
    let tools = app();
    let write = || {
        let stories = entries(vec![story("Plain", Plain)]);
        kotlin(&stories, &[&tools.path("ui")], &tools.path("stories"))
    };
    for set in [
        "test",
        "testDebug",
        "androidTest",
        "commonTest",
        "testFixtures",
    ] {
        tools.write(
            &format!("ui/src/{set}/kotlin/Fake.kt"),
            "package fake\nfun Plain() {}",
        );
    }
    assert!(write().unwrap().contains("import kit.other.Plain\n"));
    // A flavor can have a name that only begins in the same way.
    tools.write(
        "ui/src/testing/kotlin/Fake.kt",
        "package flavor\nfun Plain() {}",
    );
    let error = write().unwrap_err().to_string();
    assert!(error.contains("flavor, kit.other"), "{error}");
}

#[test]
fn the_lowest_long_is_named() {
    #[derive(Component)]
    struct Plain {
        low: i32,
        lowest: i64,
        near: i64,
    }
    let tools = app();
    let low = Plain {
        low: i32::MIN,
        lowest: i64::MIN,
        near: i64::MIN + 1,
    };
    let text = kotlin(
        &entries(vec![story("Low", low)]),
        &[&tools.path("ui")],
        &tools.path("stories"),
    );
    let text = text.unwrap();
    let call = "Plain(low = -2147483648, lowest = Long.MIN_VALUE, near = -9223372036854775807L)";
    assert!(text.contains(call), "{text}");
}

/// Each number, enum and record takes the type that the component wants.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "needs Xcode 26 or newer"]
fn xcode_accepts_every_kind_of_argument() {
    let tools = app();
    tools.write(
        "Kit.swift",
        r"import SwiftUI
enum Tone { case veryLoud }
enum Size { case extraLarge }
struct Item { let id: Int32; let label: String }
struct Notice: View {
    init(text: Binding<String>, tone: Binding<Tone>, size: Size, items: [Item], ratio: CGFloat,
         in: Bool?, chosen: Binding<UInt8?>, onClose: @escaping () -> Void) {}
    var body: some View { EmptyView() }
}
struct Fader: View {
    init(level: Binding<Double>) {}
    var body: some View { EmptyView() }
}
",
    );
    tools.write(
        "stories/Stage.swift",
        "import SwiftUI\nstruct Stage<Content: View>: View {\n    \
         @ViewBuilder let content: Content\n    var body: some View { content }\n}\n",
    );
    #[derive(Component)]
    struct Fader {
        #[bind]
        level: i32,
    }
    let entries = entries(vec![notice(), story("Low", Fader { level: 1 })]);
    tools.write(
        "Stories.swift",
        swift(&entries, &[], &tools.path("stories")),
    );
    let output = std::process::Command::new("xcrun")
        .args(["--sdk", "iphonesimulator", "swiftc", "-typecheck"])
        .args(["-target", "arm64-apple-ios26.0-simulator"])
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("ios/Story.swift"))
        .args(["Kit.swift", "stories/Stage.swift", "Stories.swift"].map(|name| tools.path(name)))
        .output()
        .unwrap();
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{errors}");
}

#[test]
fn an_enum_constant_takes_the_style_of_its_own_enum() {
    let tools = app();
    // Another enum and a member in the same file use the shouted name.
    tools.write(
        "ui/Notice.kt",
        "package kit.notice\n\nenum class Level { VERY_LOUD }\n\n\
         enum class Tone(val code: Int) {\n    VeryLoud(1);\n    val VERY_LOUD get() = code\n}\n\n\
         @Composable\nfun Notice() {}\n",
    );
    let text = kotlin(
        &entries(vec![notice()]),
        &[&tools.path("ui")],
        &tools.path("stories"),
    );
    let text = text.unwrap();
    assert!(
        text.contains("mutableStateOf<Tone>(Tone.VeryLoud)"),
        "{text}"
    );
    assert!(text.contains("size = Size.EXTRA_LARGE"), "{text}");
}

#[test]
fn comments_and_strings_do_not_end_or_name_the_entries() {
    let tools = app();
    // A `;` or `}` in a comment or a string is not the end of the entries,
    // and a name in them, in a constructor or in the body of an entry is not
    // an entry.
    tools.write(
        "ui/Notice.kt",
        "package kit.notice\n\n\
         enum class Tone(val label: String, val f: () -> Unit = { VERY_LOUD }) {\n    \
         Quiet(\"}; VERY_LOUD\") { val VERY_LOUD = 1 },\n    VeryLoud('}'),\n}\n\n\
         @Composable\nfun Notice() {}\n",
    );
    tools.write(
        "ui/Models.kt",
        "package kit\ndata class Item(val id: Long)\n\
         enum class Size {\n    // Small; or } large\n    /* } /* ; */ } */\n    SMALL, EXTRA_LARGE\n}\n",
    );
    let text = kotlin(
        &entries(vec![notice()]),
        &[&tools.path("ui")],
        &tools.path("stories"),
    );
    let text = text.unwrap();
    assert!(
        text.contains("mutableStateOf<Tone>(Tone.VeryLoud)"),
        "{text}"
    );
    assert!(text.contains("size = Size.EXTRA_LARGE"), "{text}");
}

#[test]
fn code_leaves_out_comments_strings_and_characters() {
    let words = |text| {
        let code = code(text);
        words(&code)
            .map(|(_, word)| word.to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(words("a /* b /* c */ d */ e // f\ng"), ["a", "e", "g"]);
    assert_eq!(words(r#"a "b \" c ${d["e"]} f" g"#), ["a", "g"]);
    assert_eq!(words(r#"a """b " c""" d 'e' '\'' f"#), ["a", "d", "f"]);
    // Text that ends early, and other scripts.
    assert_eq!(words("α 'β' \"γ"), ["α"]);
    assert_eq!(words("a /* b"), ["a"]);
    assert_eq!(words("a '"), ["a"]);
    // A `\u` escape, and an escaped or a plain character of several bytes.
    assert_eq!(words(r"a '\あ' b 'あ' c"), ["a", "b", "c"]);
    // Not Kotlin, but it must not stop the generator.
    assert_eq!(words(r"a '\éé' b"), ["a", "b"]);
    assert_eq!(words(r"a '\u3000' b"), ["a", "b"]);
}
