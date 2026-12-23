//! The models generated for `#[whit_query_uniffi::live_model]`.
use crate::{Action, Language, blocks, config::View};
use anyhow::{Context, Result, bail};
use heck::{ToLowerCamelCase, ToUpperCamelCase};
use uniffi_meta::{Metadata, MetadataGroup, MethodMetadata, Type};

/// An application's object that one model per key shows.
pub(crate) struct Live<'a> {
    pub(crate) name: &'a str,
    pub(crate) source: &'a str,
    /// The record `state` returns.
    pub(crate) state: &'a str,
    /// The fields `edit` takes. The model holds what is typed into them.
    pub(crate) inputs: Vec<(&'a str, Input)>,
    pub(crate) flush: bool,
    pub(crate) closed: bool,
    pub(crate) command: Option<Command<'a>>,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Input {
    Text,
    Flag,
}

pub(crate) struct Command<'a> {
    name: &'a str,
    input: &'a Type,
    /// The crate that must define the types in input.
    krate: &'a str,
}

/// The mark leaves `add_model_listener` with a listener named after the model.
pub(crate) fn lives<'a>(group: &'a MetadataGroup, actions: &[Action<'a>]) -> Result<Vec<Live<'a>>> {
    let method = |ty: &str, name: &str| -> Option<&'a MethodMetadata> {
        group.items.iter().find_map(|i| match i {
            Metadata::Method(m) if m.self_name == ty && m.name == name => Some(m),
            _ => None,
        })
    };
    let mut lives = vec![];
    for item in &group.items {
        let Metadata::Method(add) = item else {
            continue;
        };
        if add.name != "add_model_listener" {
            continue;
        }
        let Some(Type::CallbackInterface { name, .. }) = add.inputs.first().map(|p| &p.ty) else {
            continue;
        };
        let Some(name) = name.strip_suffix("ModelListener") else {
            continue;
        };
        let source = add.self_name.as_str();
        let state = match method(source, "state").and_then(|m| m.return_type.as_ref()) {
            Some(Type::Record { name, module_path })
                if local(&group.namespace.crate_name, module_path) =>
            {
                name
            }
            _ => bail!("{source}.state must return a record defined in this crate"),
        };
        let inputs = method(source, "edit").map_or(&[][..], |m| &m.inputs);
        let inputs = inputs
            .iter()
            .map(|p| match p.ty {
                Type::String => Ok((p.name.as_str(), Input::Text)),
                Type::Boolean => Ok((p.name.as_str(), Input::Flag)),
                _ => bail!("{source}.edit {} must be String or bool", p.name),
            })
            .collect::<Result<_>>()?;
        let command =
            match method(source, "command") {
                None => None,
                Some(m) => {
                    let name = match &m.return_type {
                        Some(Type::Object { name, .. }) => name.strip_suffix("Command"),
                        _ => None,
                    };
                    let action = actions.iter().find(|a| Some(a.name) == name).with_context(|| {
                    format!("{source}.command must return the handle of a #[command] in this crate")
                })?;
                    let run = method(&format!("{}Command", action.name), "run_command");
                    Some(Command {
                        name: action.name,
                        krate: &group.namespace.crate_name,
                        input: &run
                            .and_then(|m| m.inputs.first())
                            .context("missing command input")?
                            .ty,
                    })
                }
            };
        if let Some(command) = &command {
            kotlin_type(command.input, command.krate, &View::plain(Language::Kotlin))
                .with_context(|| format!("{source}.command"))?;
        }
        lives.push(Live {
            name,
            source,
            state,
            inputs,
            flush: method(source, "flush").is_some(),
            closed: method(source, "is_closed").is_some(),
            command,
        });
    }
    lives.sort_by_key(|l| l.name);
    Ok(lives)
}

fn local(krate: &str, module_path: &str) -> bool {
    module_path.split("::").next() == Some(krate)
}

/// Kotlin cannot infer the parameter of a method it declares, so the file
/// spells these types under the names UniFFI gives them.
fn kotlin_type(ty: &Type, krate: &str, view: &View) -> Result<String> {
    let inner = |ty: &Type| kotlin_type(ty, krate, view);
    Ok(match ty {
        Type::String => "kotlin.String".into(),
        Type::Boolean => "kotlin.Boolean".into(),
        Type::Int8 => "kotlin.Byte".into(),
        Type::Int16 => "kotlin.Short".into(),
        Type::Int32 => "kotlin.Int".into(),
        Type::Int64 => "kotlin.Long".into(),
        Type::UInt8 => "kotlin.UByte".into(),
        Type::UInt16 => "kotlin.UShort".into(),
        Type::UInt32 => "kotlin.UInt".into(),
        Type::UInt64 => "kotlin.ULong".into(),
        Type::Float32 => "kotlin.Float".into(),
        Type::Float64 => "kotlin.Double".into(),
        Type::Optional { inner_type } => format!("{}?", inner(inner_type)?),
        Type::Sequence { inner_type } => format!("kotlin.collections.List<{}>", inner(inner_type)?),
        Type::Record { name, module_path }
        | Type::Enum { name, module_path }
        | Type::Object {
            name, module_path, ..
        }
        | Type::Custom {
            name, module_path, ..
        } if local(krate, module_path) => view.type_label(name),
        _ => bail!(
            "a live model's command cannot take {ty:?}. Wrap the input in a record of this crate"
        ),
    })
}

/// The component's types a Kotlin file spells for these models.
pub(crate) fn spelled(lives: &[Live<'_>], view: &View) -> Vec<String> {
    fn names(ty: &Type, view: &View, out: &mut Vec<String>) {
        match ty {
            Type::Optional { inner_type } | Type::Sequence { inner_type } => {
                names(inner_type, view, out);
            }
            Type::Record { name, .. }
            | Type::Enum { name, .. }
            | Type::Object { name, .. }
            | Type::Custom { name, .. } => out.push(view.type_label(name)),
            _ => {}
        }
    }
    let mut out = vec![];
    for live in lives {
        out.push(view.type_label(live.state));
        if let Some(command) = &live.command {
            names(command.input, view, &mut out);
        }
    }
    out
}

impl Live<'_> {
    pub(crate) fn input_names(&self) -> Vec<&str> {
        self.inputs.iter().map(|(name, _)| *name).collect()
    }

    pub(crate) fn render(&self, view: &View, template: &str) -> Result<String> {
        let swift = view.language == Language::Swift;
        let mut storage = String::new();
        let mut show = String::new();
        let mut inputs = String::new();
        // What the model holds for each field. A setter replaces its own.
        let names: Vec<_> = self
            .inputs
            .iter()
            .map(|(name, kind)| (name.to_lower_camel_case(), *kind))
            .collect();
        let edited = |field: &str, value: &str| {
            names
                .iter()
                .map(|(n, _)| {
                    if n == field {
                        value.to_owned()
                    } else {
                        format!("typed_{n}")
                    }
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        for (name, kind) in &names {
            let text = *kind == Input::Text;
            let empty = if text { "\"\"" } else { "false" };
            if swift {
                let ty = if text { "Swift.String" } else { "Swift.Bool" };
                storage += &format!("    private var typed_{name} = {empty}\n");
                // == treats a composed and a decomposed character as equal.
                show += &if text {
                    format!(
                        "        if !typed_{name}.utf8.elementsEqual(next.`{name}`.utf8) {{ typed_{name} = next.`{name}` }}\n"
                    )
                } else {
                    format!(
                        "        if typed_{name} != next.`{name}` {{ typed_{name} = next.`{name}` }}\n"
                    )
                };
                inputs += &format!(
                    "    public var `{name}`: {ty} {{\n        get {{ typed_{name} }}\n        set {{ edit({}) }}\n    }}\n",
                    edited(name, "newValue")
                );
            } else {
                let ty = if text { "String" } else { "Boolean" };
                storage += &format!("    private var typed_{name} by mutableStateOf({empty})\n");
                show += &format!(
                    "        if (typed_{name} != next.`{name}`) typed_{name} = next.`{name}`\n"
                );
                inputs += &format!(
                    "    var `{name}`: {ty}\n        get() = typed_{name}\n        set(value) = edit({})\n",
                    edited(name, "value")
                );
            }
        }
        if !names.is_empty() {
            let join = |f: &dyn Fn(&str, bool) -> String| {
                names
                    .iter()
                    .map(|(n, k)| f(n, *k == Input::Text))
                    .collect::<Vec<_>>()
            };
            let assign = join(&|n, _| format!("        typed_{n} = new_{n}\n")).concat();
            // The field keeps what was typed. A refusal comes back as the old state.
            inputs = if swift {
                let params = join(&|n, text| {
                    format!(
                        "_ new_{n}: {}",
                        if text { "Swift.String" } else { "Swift.Bool" }
                    )
                });
                let args = join(&|n, _| format!("⟨{n}: ⟩new_{n}"));
                format!(
                    "\n    // The field keeps its text and selection. Rust's reply replaces it only if\n    // it differs, such as when Rust refuses the edit.\n{inputs}\n    private func edit({}) {{\n        guard let source, let snapshots else {{ return }}\n{assign}        snapshots.accept(source.edit({}))\n    }}\n",
                    params.join(", "),
                    args.join(", ")
                )
            } else {
                let params = join(&|n, text| {
                    format!("new_{n}: {}", if text { "String" } else { "Boolean" })
                });
                let args = join(&|n, _| format!("new_{n}"));
                format!(
                    "\n    // The field keeps its text and selection. Rust's reply replaces it only if\n    // it differs, such as when Rust refuses the edit.\n{inputs}\n    private fun edit({}) {{\n        val source = source ?: return\n{assign}        snapshots.accept(source.edit({}))\n    }}\n",
                    params.join(", "),
                    args.join(", ")
                )
            };
        }
        let reusable = match (swift, self.closed) {
            (true, true) => "openError == nil && source?.isClosed() != true",
            (true, false) => "openError == nil",
            (false, true) => "!closed && openError == null && source?.isClosed() != true",
            (false, false) => "!closed && openError == null",
        };
        let mut out = blocks(template, "FLUSH", self.flush);
        out = blocks(&out, "COMMAND", self.command.is_some());
        if let Some(command) = &self.command {
            out = out.replace("@COMMAND@", &command.name.to_upper_camel_case());
            if !swift {
                out = out.replace("@INPUT@", &kotlin_type(command.input, command.krate, view)?);
            }
        }
        Ok(out
            .replace("@INPUT_STORAGE@\n", &storage)
            .replace("@SHOW_INPUTS@\n", &show)
            .replace("@INPUTS@\n", &inputs)
            .replace("@REUSABLE@", reusable)
            .replace("@STATE@", &view.type_label(self.state))
            .replace("@SOURCE@", &self.source.to_upper_camel_case())
            .replace("@NAME@", &self.name.to_upper_camel_case()))
    }
}
