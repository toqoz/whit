//! What a stories program tells `whit stories`. Not a stable format. Both
//! sides check the version.
use serde::{Deserialize, Serialize};

pub const VERSION: u32 = 1;

#[derive(Debug, Serialize, Deserialize)]
pub struct Stories {
    pub version: u32,
    pub stories: Vec<Story>,
}

/// One component in one state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Story {
    pub component: String,
    pub title: String,
    pub only: Option<Platform>,
    pub args: Vec<Field>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Platform {
    Ios,
    Android,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Field {
    /// As in Rust.
    pub name: String,
    pub bind: bool,
    pub kind: Type,
    pub value: Value,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Type {
    Bool,
    I32,
    U32,
    I64,
    U64,
    F32,
    F64,
    String,
    Option(Box<Type>),
    List(Box<Type>),
    /// An enum or a record with this name.
    Named(String),
    Action,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Value {
    Bool(bool),
    /// Its literal.
    Number(String),
    String(String),
    None,
    List(Vec<Value>),
    /// A variant, as in Rust.
    Case(String),
    Record(Vec<Field>),
    Action,
}
