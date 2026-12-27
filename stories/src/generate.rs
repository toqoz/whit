//! Write the Swift and Kotlin code that shows each story.
use crate::{definitions::Entry, project, report::Platform};
use anyhow::{Result, bail, ensure};
use heck::{ToLowerCamelCase, ToShoutySnakeCase, ToUpperCamelCase};
use std::{collections::BTreeSet, ffi::OsStr, fmt::Write, fs, path::Path};
use whit_story::wire::{Field, Type, Value};

/// Wraps every story, if the stories have a native file for it.
const STAGE: &str = "Stage";
const NOTE: &str = "// Written by `whit stories` from the stories in Rust.\n";

/// A Swift module that the stories import.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Module {
    pub name: String,
    /// Built from source, not a binary target, which cannot be testable.
    pub source: bool,
}

/// `modules` have the components. This does not import SwiftUI, so that a
/// component can have the name of one of its views.
pub fn swift(entries: &[Entry], modules: &[Module], stories: &Path) -> String {
    let staged = stories.join("Stage.swift").is_file();
    let mut out = NOTE.to_owned();
    for Module { name, source } in modules {
        // As in tests: Stories builds Debug, which compiles a source module
        // for testing, so the stories reach its internal declarations.
        let testable = if *source { "@testable " } else { "" };
        writeln!(out, "{testable}import {name}").unwrap();
    }
    out += "\n@MainActor let stories: [Story] = [\n";
    for Entry { id, story } in entries.iter().filter(|entry| entry.is_on(Platform::Ios)) {
        let args = story.args.iter().map(|field| {
            let name = field.name.to_lower_camel_case();
            let value = if field.bind {
                quoted(&name, SWIFT)
            } else {
                swift_value(&field.value)
            };
            format!("{name}: {value}")
        });
        let args: Vec<_> = args.collect();
        let mut view = format!("{}({})", story.component, args.join(", "));
        // The value takes its type from the component. Swift infers that only
        // through closures with a single expression.
        for field in story.args.iter().rev().filter(|field| field.bind) {
            let name = quoted(&field.name.to_lower_camel_case(), SWIFT);
            let value = swift_value(&field.value);
            view = format!("StoryState({value}) {{ {name} in {view} }}");
        }
        if staged {
            view = format!("{STAGE} {{ {view} }}");
        }
        let title = text(&story.title, swift_escape);
        writeln!(out, "    Story(\"{id}\", {title}) {{ {view} }},").unwrap();
    }
    out + "]\n"
}

fn swift_value(value: &Value) -> String {
    match value {
        Value::Bool(value) => value.to_string(),
        Value::Number(literal) => literal.clone(),
        Value::String(value) => text(value, swift_escape),
        Value::None => "nil".into(),
        Value::List(items) => {
            let items: Vec<_> = items.iter().map(swift_value).collect();
            format!("[{}]", items.join(", "))
        }
        Value::Case(name) => format!(".{}", quoted(&name.to_lower_camel_case(), SWIFT)),
        // Swift can leave out the type wherever it knows it.
        Value::Record(fields) => {
            let fields: Vec<_> = fields
                .iter()
                .map(|field| {
                    let name = field.name.to_lower_camel_case();
                    format!("{name}: {}", swift_value(&field.value))
                })
                .collect();
            format!(".init({})", fields.join(", "))
        }
        Value::Action => "{}".into(),
    }
}

/// `sources` have the components and the types of their arguments: the
/// module and any `kotlin_sources`.
pub fn kotlin(entries: &[Entry], sources: &[&Path], stories: &Path) -> Result<String> {
    let mut code = Kotlin::read(&[sources, &[stories]].concat());
    let own = Kotlin::read(&[stories]);
    let staged = own.package(&["fun"], STAGE)?.is_some();
    if staged {
        code.import(&["fun"], STAGE)?;
    }
    let mut body = String::new();
    for Entry { id, story } in entries
        .iter()
        .filter(|entry| entry.is_on(Platform::Android))
    {
        code.import(&["fun"], &story.component)?;
        let (mut states, mut args) = (vec![], vec![]);
        for field in &story.args {
            let name = field.name.to_lower_camel_case();
            let safe = quoted(&name, KOTLIN);
            let value = code.value(&field.value, &field.kind)?;
            if field.bind {
                let kind = code.kind(&field.kind)?;
                states.push(format!(
                    "var {safe} by remember {{ mutableStateOf<{kind}>({value}) }}\n"
                ));
                args.push(format!("{safe} = {safe}"));
                let change = format!("on_{}_change", field.name).to_lower_camel_case();
                args.push(format!("{change} = {{ {safe} = it }}"));
            } else {
                args.push(format!("{safe} = {value}"));
            }
        }
        let title = text(&story.title, kotlin_escape);
        writeln!(body, "    Story(\"{id}\", {title}) {{").unwrap();
        for state in states {
            write!(body, "        {state}").unwrap();
        }
        let view = format!("{}({})", story.component, args.join(", "));
        if staged {
            writeln!(body, "        {STAGE} {{ {view} }}\n    }},").unwrap();
        } else {
            writeln!(body, "        {view}\n    }},").unwrap();
        }
    }
    let mut out = format!("{NOTE}package stories\n\n");
    code.imports.extend(
        [
            "androidx.compose.runtime.getValue",
            "androidx.compose.runtime.mutableStateOf",
            "androidx.compose.runtime.remember",
            "androidx.compose.runtime.setValue",
            "dev.whit.stories.Story",
        ]
        .map(String::from),
    );
    for name in &code.imports {
        writeln!(out, "import {name}").unwrap();
    }
    write!(out, "\nval stories = listOf<Story>(\n{body})\n").unwrap();
    Ok(out)
}

/// The Kotlin sources that can declare what a story names. Kotlin imports
/// need the package, and only the sources know it.
struct Kotlin {
    dirs: String,
    files: Vec<String>,
    imports: BTreeSet<String>,
}

impl Kotlin {
    fn read(dirs: &[&Path]) -> Self {
        let paths: BTreeSet<_> = dirs
            .iter()
            .flat_map(|dir| {
                let files = project::files(dir, "kt").into_iter();
                files.filter(move |file| !is_test(file.strip_prefix(dir).unwrap()))
            })
            .collect();
        let names: Vec<_> = dirs.iter().map(|dir| dir.display().to_string()).collect();
        Self {
            dirs: names.join(" or "),
            files: paths
                .iter()
                .filter_map(|path| fs::read_to_string(path).ok())
                .collect(),
            imports: BTreeSet::new(),
        }
    }

    /// The files that declare this name, with their packages.
    fn declaring(&self, keywords: &[&str], name: &str) -> impl Iterator<Item = (&str, &str)> {
        self.files
            .iter()
            .filter(move |text| declares(text, keywords, name))
            .map(|text| {
                let package = text
                    .lines()
                    .find_map(|line| line.trim().strip_prefix("package "));
                (
                    package.unwrap_or_default().trim_end_matches(';').trim(),
                    &**text,
                )
            })
    }

    fn package(&self, keywords: &[&str], name: &str) -> Result<Option<&str>> {
        let packages: BTreeSet<_> = self
            .declaring(keywords, name)
            .map(|(package, _)| package)
            .collect();
        ensure!(
            packages.len() < 2,
            "{name} is in several Kotlin packages: {}",
            Vec::from_iter(packages).join(", ")
        );
        Ok(packages.first().copied())
    }

    fn import(&mut self, keywords: &[&str], name: &str) -> Result<()> {
        let Some(package) = self.package(keywords, name)? else {
            bail!("found no Kotlin `{} {name}` in {}", keywords[0], self.dirs);
        };
        ensure!(
            !package.is_empty(),
            "the Kotlin file that declares {name} has no `package` line. \
             Add one, because no other package can import {name} without it"
        );
        if package != "stories" {
            self.imports.insert(format!("{package}.{name}"));
        }
        Ok(())
    }

    fn kind(&mut self, kind: &Type) -> Result<String> {
        Ok(match kind {
            Type::Bool => "Boolean".into(),
            Type::I32 => "Int".into(),
            Type::U32 => "UInt".into(),
            Type::I64 => "Long".into(),
            Type::U64 => "ULong".into(),
            Type::F32 => "Float".into(),
            Type::F64 => "Double".into(),
            Type::String => "String".into(),
            Type::Option(kind) => format!("{}?", self.kind(kind)?),
            Type::List(kind) => format!("List<{}>", self.kind(kind)?),
            Type::Named(name) => {
                self.import(&["class"], name)?;
                name.clone()
            }
            Type::Action => "() -> Unit".into(),
        })
    }

    fn value(&mut self, value: &Value, kind: &Type) -> Result<String> {
        Ok(match (value, kind) {
            (Value::None, _) => "null".into(),
            (value, Type::Option(kind)) => self.value(value, kind)?,
            (Value::Bool(value), _) => value.to_string(),
            // Kotlin reads the digits first, and without their sign they are out
            // of range.
            (Value::Number(literal), Type::I64) if *literal == i64::MIN.to_string() => {
                "Long.MIN_VALUE".into()
            }
            (Value::Number(literal), kind) => {
                let suffix = match kind {
                    Type::U32 => "u",
                    Type::I64 => "L",
                    Type::U64 => "uL",
                    Type::F32 => "f",
                    _ => "",
                };
                format!("{literal}{suffix}")
            }
            (Value::String(value), _) => text(value, kotlin_escape),
            (Value::List(items), Type::List(kind)) => {
                let items: Result<Vec<_>> =
                    items.iter().map(|item| self.value(item, kind)).collect();
                format!("listOf<{}>({})", self.kind(kind)?, items?.join(", "))
            }
            (Value::Case(case), Type::Named(name)) => {
                self.import(&["class"], name)?;
                // Kotlin has two styles for the names of enum constants.
                let shouted = case.to_shouty_snake_case();
                let is_shouted = self
                    .declaring(&["class"], name)
                    .filter_map(|(_, text)| enum_entries(text, name))
                    .any(|entries| words(&entries).any(|(_, word)| word == shouted));
                let case = case.to_upper_camel_case();
                format!("{name}.{}", if is_shouted { shouted } else { case })
            }
            (Value::Record(fields), Type::Named(name)) => {
                self.import(&["class"], name)?;
                let mut args = vec![];
                for Field {
                    name, kind, value, ..
                } in fields
                {
                    let name = quoted(&name.to_lower_camel_case(), KOTLIN);
                    args.push(format!("{name} = {}", self.value(value, kind)?));
                }
                format!("{name}({})", args.join(", "))
            }
            (Value::Action, _) => "{}".into(),
            (value, kind) => bail!("{value:?} is no {kind:?}"),
        })
    }
}

/// Whether the file is in a Gradle source set for tests, such as `src/test`,
/// `src/androidTest` or `src/commonTest`. The app does not compile those.
fn is_test(file: &Path) -> bool {
    let mut dirs = file.iter().filter_map(OsStr::to_str);
    let Some(set) = dirs.find(|dir| *dir == "src").and_then(|_| dirs.next()) else {
        return false;
    };
    let variant = set.strip_prefix("test").or(set.strip_prefix("androidTest"));
    let starts = |rest: &str| !rest.starts_with(|c: char| c.is_lowercase());
    set.ends_with("Test") || variant.is_some_and(starts)
}

fn words(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    text.split(move |c| !is_word(c))
        .filter(|word| !word.is_empty())
        .map(|word| (word.as_ptr() as usize - text.as_ptr() as usize, word))
}

/// Whether the text has `fun Name` or `fun <T> Name`, or `class Name`. An
/// extension such as `fun Row.Name` needs a receiver, so it does not count.
fn declares(text: &str, keywords: &[&str], name: &str) -> bool {
    declarations(text, keywords, name).next().is_some()
}

/// The entries of `enum class Name`, with their arguments and bodies left
/// out: the top level of its body, up to the first `;` or the end. Other
/// enums, the members, comments and strings are not part of them.
fn enum_entries(text: &str, name: &str) -> Option<String> {
    let at = declarations(text, &["class"], name).next()? + name.len();
    let code = code(&text[at..]);
    // Skip the constructor, whose defaults can have braces.
    let mut depth = 0;
    let mut chars = code.chars();
    for c in chars.by_ref() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            '{' if depth == 0 => break,
            _ => {}
        }
    }
    let mut entries = String::new();
    for c in chars {
        match c {
            '}' | ';' if depth == 0 => return Some(entries),
            '{' | '(' | '[' => depth += 1,
            '}' | ')' | ']' => depth -= 1,
            c if depth == 0 => entries.push(c),
            _ => {}
        }
        if depth > 0 {
            // Keep the words on both sides apart.
            entries.push(' ');
        }
    }
    Some(entries)
}

/// The Kotlin text with each comment, string and character replaced by a
/// space.
fn code(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut start = 0;
    let mut chars = text.char_indices();
    while let Some((i, c)) = chars.next() {
        let rest = &text[i..];
        let end = if rest.starts_with("//") {
            rest.find('\n').map_or(text.len(), |n| i + n)
        } else if rest.starts_with("/*") {
            comment_end(text, i)
        } else if let Some(raw) = rest.strip_prefix("\"\"\"") {
            raw.find("\"\"\"").map_or(text.len(), |n| i + 3 + n + 3)
        } else if c == '"' {
            string_end(text, i + 1)
        } else if c == '\'' {
            // The character, or a `\` and the one after it, then the next `'`.
            // That also passes over the rest of `'\u3000'`.
            let body = &rest[1..];
            let mut inside = body.chars();
            let mut skip = inside.next().map_or(0, char::len_utf8);
            if body.starts_with('\\') {
                skip += inside.next().map_or(0, char::len_utf8);
            }
            body[skip..]
                .find('\'')
                .map_or(text.len(), |n| i + 1 + skip + n + 1)
        } else {
            continue;
        };
        out.push_str(&text[start..i]);
        out.push(' ');
        start = end;
        // Go on after the end.
        while chars.clone().next().is_some_and(|(n, _)| n < end) {
            chars.next();
        }
    }
    out.push_str(&text[start..]);
    out
}

/// Where the block comment at `at` ends. Kotlin nests them.
fn comment_end(text: &str, at: usize) -> usize {
    let mut depth = 0;
    let mut i = at;
    while i < text.len() {
        if text[i..].starts_with("/*") {
            depth += 1;
            i += 2;
        } else if text[i..].starts_with("*/") {
            depth -= 1;
            i += 2;
            if depth == 0 {
                return i;
            }
        } else {
            i += text[i..].chars().next().unwrap().len_utf8();
        }
    }
    text.len()
}

/// Where the string whose text starts at `at` ends, after its quote. A
/// template such as `${a["b"]}` is part of it.
fn string_end(text: &str, at: usize) -> usize {
    let mut chars = text[at..].char_indices();
    let mut braces = 0;
    while let Some((n, c)) = chars.next() {
        match c {
            '\\' if braces == 0 => {
                chars.next();
            }
            '"' if braces == 0 => return at + n + 1,
            '\n' if braces == 0 => return at + n,
            '$' if braces == 0 && text[at + n..].starts_with("${") => {
                chars.next();
                braces = 1;
            }
            '{' if braces > 0 => braces += 1,
            '}' if braces > 0 => braces -= 1,
            _ => {}
        }
    }
    text.len()
}

/// Where each declaration that `declares` looks for starts.
fn declarations<'a>(
    text: &'a str,
    keywords: &'a [&str],
    name: &'a str,
) -> impl Iterator<Item = usize> + 'a {
    words(text)
        .filter(move |(_, word)| *word == name)
        .map(|(at, _)| at)
        .filter(move |&at| {
            let mut before = text[..at].trim_end();
            if before.ends_with('>') {
                before = before[..before.rfind("fun").map_or(0, |at| at + 3)].trim_end();
            }
            keywords.iter().any(|keyword| {
                before.strip_suffix(keyword).is_some_and(|rest| {
                    !rest.ends_with(|c: char| c.is_alphanumeric() || c == '_' || c == '.')
                })
            })
        })
}

// Only words that Rust would let you use for a field or a variant.
const SWIFT: &[&str] = &[
    "case", "class", "default", "defer", "do", "func", "guard", "import", "init", "internal", "is",
    "nil", "operator", "private", "protocol", "public", "repeat", "switch", "throws", "var",
];
const KOTLIN: &[&str] = &[
    "class",
    "fun",
    "interface",
    "is",
    "null",
    "object",
    "package",
    "throw",
    "typealias",
    "val",
    "var",
    "when",
];

fn quoted(name: &str, keywords: &[&str]) -> String {
    // Raw identifiers in Rust can also have the words that both languages
    // reserve.
    let shared = [
        "as", "break", "continue", "do", "else", "false", "for", "if", "in", "return", "super",
        "this", "true", "try", "typeof", "while",
    ];
    if keywords.contains(&name) || shared.contains(&name) {
        format!("`{name}`")
    } else {
        name.to_owned()
    }
}

/// A string literal.
fn text(value: &str, escape: fn(char) -> Option<String>) -> String {
    let mut out = String::from("\"");
    for c in value.chars() {
        match c {
            '\\' => out += "\\\\",
            '"' => out += "\\\"",
            '\n' => out += "\\n",
            '\t' => out += "\\t",
            '\r' => out += "\\r",
            _ => match escape(c) {
                Some(text) => out += &text,
                None => out.push(c),
            },
        }
    }
    out + "\""
}

fn swift_escape(c: char) -> Option<String> {
    c.is_control().then(|| format!("\\u{{{:x}}}", c as u32))
}

fn kotlin_escape(c: char) -> Option<String> {
    if c == '$' {
        return Some("\\$".into());
    }
    c.is_control().then(|| format!("\\u{:04x}", c as u32))
}

#[cfg(test)]
mod tests;
