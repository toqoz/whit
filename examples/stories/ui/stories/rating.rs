use whit_story::{Component, Story, story};

#[derive(Component)]
struct Rating {
    #[bind]
    value: i32,
}

pub fn stories() -> Vec<Story> {
    vec![
        story("Unrated", Rating { value: 0 }),
        story("Three stars", Rating { value: 3 }),
    ]
}
