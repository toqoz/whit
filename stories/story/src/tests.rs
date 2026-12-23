use crate::{
    Action, Arg, Component, story,
    wire::{Field, Platform, Type, Value},
};

#[derive(Arg)]
enum Tone {
    Neutral,
    VeryLoud,
}

#[derive(Arg)]
struct Item {
    id: i64,
    label: &'static str,
}

#[derive(Component)]
struct Notice {
    #[bind]
    tone: Tone,
    items: Vec<Item>,
    r#type: Option<f32>,
    on_close: Action,
}

#[derive(Component)]
#[component(ios)]
struct Blur;

#[test]
fn a_story_names_the_component_and_its_arguments() {
    let made = story(
        "Loud",
        Notice {
            tone: Tone::VeryLoud,
            items: vec![Item {
                id: -7,
                label: "One",
            }],
            r#type: None,
            on_close: Action,
        },
    );
    assert_eq!((&*made.component, &*made.title), ("Notice", "Loud"));
    assert_eq!(made.only, None);
    let field = |name: &str, bind, kind, value| Field {
        name: name.into(),
        bind,
        kind,
        value,
    };
    let item = vec![
        field("id", false, Type::I64, Value::Number("-7".into())),
        field("label", false, Type::String, Value::String("One".into())),
    ];
    assert_eq!(
        made.args,
        [
            field(
                "tone",
                true,
                Type::Named("Tone".into()),
                Value::Case("VeryLoud".into())
            ),
            field(
                "items",
                false,
                Type::List(Type::Named("Item".into()).into()),
                Value::List(vec![Value::Record(item)])
            ),
            field("type", false, Type::Option(Type::F32.into()), Value::None),
            field("on_close", false, Type::Action, Value::Action),
        ]
    );
    assert_eq!(Tone::Neutral.value(), Value::Case("Neutral".into()));
}

#[test]
fn a_component_can_be_on_one_platform() {
    let made = story("Blur", Blur);
    assert_eq!(
        (made.only, made.args.is_empty()),
        (Some(Platform::Ios), true)
    );
}

#[test]
fn a_float_keeps_its_point() {
    assert_eq!(2.0_f64.value(), Value::Number("2.0".into()));
    assert_eq!((-0.25_f32).value(), Value::Number("-0.25".into()));
    for bad in [f64::NAN, f64::INFINITY] {
        assert!(std::panic::catch_unwind(|| bad.value()).is_err());
    }
}
