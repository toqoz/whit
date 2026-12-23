use whit_story::{Component, Story, story};

#[derive(Component)]
struct Badge {
    count: i32,
}

pub fn stories() -> Vec<Story> {
    [1, 12, 1000]
        .map(|count| story(count.to_string(), Badge { count }))
        .into()
}
