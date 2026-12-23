//! Describe the stories of your components once, for SwiftUI and Compose.
//!
//! ```
//! use whit_story::{Component, Story, story};
//!
//! /// `Rating(value:)` in Swift, `Rating(value, onValueChange)` in Kotlin.
//! #[derive(Component)]
//! struct Rating {
//!     #[bind]
//!     value: i32,
//! }
//!
//! pub fn stories() -> Vec<Story> {
//!     vec![
//!         story("Unrated", Rating { value: 0 }),
//!         story("Three stars", Rating { value: 3 }),
//!     ]
//! }
//! ```
// The derive macros name this crate.
#[cfg(test)]
extern crate self as whit_story;

pub mod wire;

pub use whit_story_derive::{Arg, Component};
pub use wire::Story;

use wire::{Field, Platform, Type, Value};

/// A native view with this name takes the fields as its arguments.
///
/// The fields follow the order of the Swift initializer. A field name in
/// `snake_case` is the same name in `camelCase` there. A `#[bind]` field is
/// state that the component changes: a `Binding` in Swift, and a value with
/// an `on…Change` callback in Kotlin.
///
/// `#[component(ios)]` or `#[component(android)]` is for a component that
/// only one of them has.
pub trait Component {
    const NAME: &'static str;
    const ONLY: Option<Platform> = None;
    fn args(&self) -> Vec<Field>;
}

/// A value that a component can take. Derive it for an enum without fields
/// or for a struct that both apps have under the same name.
#[diagnostic::on_unimplemented(
    message = "a component cannot take a `{Self}`",
    note = "use bool, i32, u32, i64, u64, f32, f64, a string, an Option or a Vec of them, \
            `Action`, or a type that derives `Arg`"
)]
pub trait Arg {
    fn describe() -> Type;
    fn value(&self) -> Value;
}

/// A callback without arguments. A story does nothing when it is called.
#[derive(Clone, Copy, Debug)]
pub struct Action;

impl Arg for Action {
    fn describe() -> Type {
        Type::Action
    }
    fn value(&self) -> Value {
        Value::Action
    }
}

macro_rules! numbers {
    ($($type:ident $name:ident),*) => {$(
        impl Arg for $type {
            fn describe() -> Type {
                Type::$name
            }
            fn value(&self) -> Value {
                // Debug keeps the point of a float. Swift and Kotlin read
                // all of its forms, but have no literal for these two.
                let text = format!("{self:?}");
                assert!(!text.contains(['N', 'n']), "a story cannot use {text}");
                Value::Number(text)
            }
        }
    )*};
}
numbers!(i32 I32, u32 U32, i64 I64, u64 U64, f32 F32, f64 F64);

impl Arg for bool {
    fn describe() -> Type {
        Type::Bool
    }
    fn value(&self) -> Value {
        Value::Bool(*self)
    }
}

impl Arg for String {
    fn describe() -> Type {
        Type::String
    }
    fn value(&self) -> Value {
        Value::String(self.clone())
    }
}

impl Arg for &str {
    fn describe() -> Type {
        Type::String
    }
    fn value(&self) -> Value {
        Value::String((*self).into())
    }
}

impl<T: Arg> Arg for Option<T> {
    fn describe() -> Type {
        Type::Option(T::describe().into())
    }
    fn value(&self) -> Value {
        self.as_ref().map_or(Value::None, T::value)
    }
}

impl<T: Arg> Arg for Vec<T> {
    fn describe() -> Type {
        Type::List(T::describe().into())
    }
    fn value(&self) -> Value {
        Value::List(self.iter().map(T::value).collect())
    }
}

/// Show a component in one state. The title says what is special about it.
pub fn story<C: Component>(title: impl Into<String>, component: C) -> Story {
    Story {
        component: C::NAME.into(),
        title: title.into(),
        only: C::ONLY,
        args: component.args(),
    }
}

/// Hand the stories to `whit stories`, in the order of its list. Call this
/// from `main`.
pub fn export(components: impl IntoIterator<Item = Vec<Story>>) {
    let stories = wire::Stories {
        version: wire::VERSION,
        stories: components.into_iter().flatten().collect(),
    };
    serde_json::to_writer(std::io::stdout().lock(), &stories).expect("writing the stories");
}

#[cfg(test)]
mod tests;
