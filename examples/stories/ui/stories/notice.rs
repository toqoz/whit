use whit_story::{Action, Arg, Component, Story, story};

#[derive(Arg)]
enum Tone {
    Info,
    Danger,
}

#[derive(Component)]
struct Notice {
    text: &'static str,
    tone: Tone,
    on_close: Action,
}

pub fn stories() -> Vec<Story> {
    let notice = |text, tone| Notice {
        text,
        tone,
        on_close: Action,
    };
    vec![
        story("Info", notice("Saved to your list.", Tone::Info)),
        story(
            "Two lines",
            notice(
                "“Coffee” is not saved. Check your connection.",
                Tone::Danger,
            ),
        ),
    ]
}
