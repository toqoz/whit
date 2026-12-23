//! Read compiled metadata without executing application code.
use anyhow::{Context, Result, bail, ensure};
use camino::{Utf8Path, Utf8PathBuf};
use config::View;
use heck::ToUpperCamelCase;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;

mod config;
mod live;
mod manifest;
use live::{Live, lives};
use uniffi_meta::{Metadata, MetadataGroup, Type};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Language {
    #[default]
    Swift,
    Kotlin,
}

/// A query. The application's types are never spelled in the generated
/// files: they are inferred from UniFFI's declarations of the Whit types.
#[derive(Clone, Copy)]
struct Model<'a> {
    name: &'a str,
    /// Whether the value is a list, so rows can be reconciled by key.
    list: bool,
    paged: bool,
    position: bool,
}

fn models(group: &MetadataGroup) -> Result<Vec<Model<'_>>> {
    let mut result = vec![];
    for item in &group.items {
        let Metadata::Method(m) = item else { continue };
        let Some(name) = m.self_name.strip_suffix("Store") else {
            continue;
        };
        if m.name!="observe" || !group.items.iter().any(|i|matches!(i,Metadata::Method(f) if f.self_name==m.self_name && f.name=="take_changed")) {continue;}
        m.inputs.first().context("missing observer key")?;
        let field = |record: &str, field: &str| {
            group
                .items
                .iter()
                .find_map(|i| match i {
                    Metadata::Record(r) if r.name == record => {
                        r.fields.iter().find(|f| f.name == field).map(|f| &f.ty)
                    }
                    _ => None,
                })
                .with_context(|| format!("missing {record}.{field}"))
        };
        let Type::Optional { .. } = field(&format!("{name}Snapshot"), "error")? else {
            bail!("expected optional error for {name}")
        };
        let paged = group
            .items
            .iter()
            .any(|i| matches!(i,Metadata::Method(f) if f.self_name==name && f.name=="visible"));
        let value = if paged {
            let Type::Sequence { inner_type } = field(&format!("{name}Rows"), "items")? else {
                bail!("expected row sequence for {name}")
            };
            inner_type.as_ref()
        } else {
            group
                .items
                .iter()
                .find_map(|i| match i {
                    Metadata::Enum(e) if e.name == format!("{name}Payload") => e
                        .variants
                        .iter()
                        .find(|v| v.name == "Updated")?
                        .fields
                        .first()
                        .map(|f| &f.ty),
                    _ => None,
                })
                .with_context(|| format!("missing {name}Payload.Updated"))?
        };
        if paged {
            group
                .items
                .iter()
                .find_map(|i| match i {
                    Metadata::Method(f) if f.self_name == m.self_name && f.name == "observe_at" => {
                        f.inputs.get(1).map(|p| &p.ty)
                    }
                    _ => None,
                })
                .context("missing observe_at anchor")?;
        }
        let position = group.items.iter().any(
            |i| matches!(i, Metadata::Method(f) if f.self_name == name && f.name == "position_at"),
        );
        result.push(Model {
            name,
            list: !paged && matches!(value, Type::Sequence { .. }),
            paged,
            position,
        });
    }
    result.sort_by_key(|m| m.name);
    Ok(result)
}

/// Keep the text between `@IF_name@` and `@END_name@` if enabled, or the
/// alternative after `@ELSE_name@` if not.
fn blocks(mut template: &str, name: &str, enabled: bool) -> String {
    let mut result = String::new();
    while let Some((before, rest)) = template.split_once(&format!("@IF_{name}@\n")) {
        result.push_str(before);
        let (block, after) = rest
            .split_once(&format!("@END_{name}@\n"))
            .expect("template block end");
        let (yes, no) = block
            .split_once(&format!("@ELSE_{name}@\n"))
            .unwrap_or((block, ""));
        result.push_str(if enabled { yes } else { no });
        template = after;
    }
    result.push_str(template);
    result
}

// Keep the seekable and ordinary pager factories in the same templates.
fn position_blocks(template: &str, enabled: bool) -> String {
    blocks(template, "POSITION", enabled)
}

impl Model<'_> {
    fn render(&self, view: &View, ns: &str, template: &str) -> Result<String> {
        let name = self.name.to_upper_camel_case();
        // Kotlin imports the handle under another name: a type parameter
        // such as K, or an import such as Flow, would otherwise hide it.
        let handle = format!("{name}Handle");
        let swift = view.language == Language::Swift;
        // Swift reads the types from associated types of the Whit protocols,
        // Kotlin from type parameters inferred by the factory function.
        let (types, key, anchor, value, error) = match (swift, self.paged) {
            (true, false) => (
                "",
                "@NAME@Store.WhitKey",
                "",
                "@NAME@Payload.WhitValue",
                "@NAME@Snapshot.WhitFailure",
            ),
            (true, true) => (
                "",
                "@NAME@Store.WhitFilter",
                "@NAME@Store.WhitAnchor?",
                "@NAME@Rows.WhitRow",
                "@NAME@Snapshot.WhitFailure",
            ),
            (false, false) if self.list => ("K, R, E", "K", "", "List<R>", "E"),
            (false, false) => ("K, V, E", "K", "", "V", "E"),
            (false, true) => ("F, A, R, E", "F", "A?", "R", "E"),
        };
        let item_key = if self.list {
            "itemKey: ((R) -> Any)? = null,"
        } else {
            ""
        };
        let updated = if self.list {
            "itemKey?.let { updated(payload).reuseRows(old?.data, it) } ?: updated(payload)"
        } else {
            "updated(payload)"
        };
        Ok(position_blocks(template, self.position)
            .replace("@TYPES@", types)
            .replace("@ANCHOR@", anchor)
            .replace("@ITEM_KEY@", item_key)
            .replace("@PASS_KEY@", if self.list { ", itemKey" } else { "" })
            .replace("@UPDATED@", updated)
            .replace("@KEY@", key)
            .replace("@PLACEHOLDER@", &format!("{value}?"))
            .replace("@VALUE@", value)
            .replace("@ERROR@", error)
            .replace("@HANDLE@", &handle)
            .replace("@PACKAGE@", &view.package(ns))
            .replace("@NAME@", &name))
    }
}

#[derive(Clone, Copy)]
struct Action<'a> {
    traced: bool,
    name: &'a str,
    /// Whether Success carries a value.
    output: bool,
}

fn actions(group: &MetadataGroup) -> Result<Vec<Action<'_>>> {
    let mut actions = vec![];
    for item in &group.items {
        let Metadata::Method(m) = item else { continue };
        let Some(name) = m.self_name.strip_suffix("Command") else {
            continue;
        };
        if m.name != "run_command" {
            continue;
        }
        let Some(outcome) = group.items.iter().find_map(|i| match i {
            Metadata::Enum(e) if e.name == format!("{name}Outcome") => Some(e),
            _ => None,
        }) else {
            continue;
        };
        let variant = |v: &str| {
            outcome
                .variants
                .iter()
                .find(|x| x.name == v)
                .with_context(|| format!("missing {name}Outcome.{v}"))
        };
        let invocation = format!("{name}Invocation");
        actions.push(Action {
            traced: group.items.iter().any(|item| {
                matches!(item, Metadata::Method(method)
                if method.self_name == invocation && method.name == "execute_traced")
            }),
            name,
            output: !variant("Success")?.fields.is_empty(),
        });
        m.inputs.first().context("missing command input")?;
        variant("Indeterminate")?;
        variant("Failed")?
            .fields
            .first()
            .context("missing failure reason")?;
    }
    actions.sort_by_key(|a| a.name);
    Ok(actions)
}

impl Action<'_> {
    fn render(&self, view: &View, template: &str) -> Result<String> {
        let swift = view.language == Language::Swift;
        let (capture, call) = match (swift, self.traced) {
            (_, false) => ("", "invocation.execute()"),
            (true, true) => (
                "let parent = WhitTracing.current\n        ",
                "parent.map { invocation.executeTraced(⟨parent: ⟩$0) } ?? invocation.execute()",
            ),
            (false, true) => (
                "val parent = currentWhitTrace()\n                ",
                "if (parent == null) invocation.execute() else invocation.executeTraced(parent)",
            ),
        };
        let (types, input, error, output) = if swift {
            let output = if self.output {
                "@NAME@Outcome.WhitOutput"
            } else {
                "Swift.Void"
            };
            (
                "",
                "@NAME@Command.WhitInput",
                "@NAME@Outcome.WhitFailure",
                output,
            )
        } else {
            ("I, E", "I", "E", "")
        };
        let requirement = if self.output {
            "        associatedtype WhitOutput\n        static func success(value: WhitOutput) -> Self\n"
        } else {
            ""
        };
        Ok(template
            .replace("@CAPTURE@", capture)
            .replace("@CALL@", call)
            .replace("@TYPES@", types)
            .replace("@OUTPUT_REQUIREMENT@", requirement)
            .replace("@INPUT@", input)
            .replace("@ERROR@", error)
            .replace("@OUTPUT@", output)
            .replace(
                "@SUCCESS@",
                if self.output {
                    "case .success(let value): return value"
                } else {
                    "case .success: return ()"
                },
            )
            .replace("@NAME@", &self.name.to_upper_camel_case()))
    }
}

/// Generate the model layer for a single component from its compiled metadata.
/// The caller chooses a fresh directory when publishing a new set of bindings.
/// `config` maps a crate name to its uniffi.toml, as UniFFI resolves it.
pub fn generate(
    library: &Utf8Path,
    out: &Utf8Path,
    component: Option<&str>,
    config: &dyn Fn(&str) -> Option<Utf8PathBuf>,
) -> Result<()> {
    let metadata = uniffi_bindgen::macro_metadata::extract_from_library(library)?;
    let files = render(
        metadata,
        component,
        &[Language::Swift, Language::Kotlin],
        config,
    )?;
    fs::create_dir_all(out)?;
    for (_, name, contents) in files {
        fs::write(out.join(name), contents)?;
    }
    Ok(())
}

/// Render only the requested clients, using the records already read by Whit Build.
/// `config` maps a crate name to its uniffi.toml, as UniFFI resolves it.
pub fn render(
    metadata: Vec<Metadata>,
    component: Option<&str>,
    languages: &[Language],
    config: &dyn Fn(&str) -> Option<Utf8PathBuf>,
) -> Result<Vec<(Language, &'static str, String)>> {
    let mut groups = uniffi_meta::create_metadata_groups(&metadata);
    uniffi_meta::group_metadata(&mut groups, metadata)?;
    let mut selected = vec![];
    let mut tracing_only = vec![];
    for (name, group) in &groups {
        if component.is_some_and(|n| n != name) {
            continue;
        }
        let found = models(group)?;
        let writes = actions(group)?;
        let marked = lives(group, &writes)?;
        for live in &marked {
            // Swift names a query's models after the query in the same way.
            ensure!(
                found.iter().all(|m| m.name != live.name),
                "the query and the live model named {0} both generate {0}Model. Rename one",
                live.name
            );
        }
        if !found.is_empty() || !writes.is_empty() || !marked.is_empty() {
            selected.push((group, found, writes, marked));
        } else if exports_whit_trace(group) {
            tracing_only.push((group, found, writes, marked));
        }
    }
    // A component with only whit_tracing::export!() still gets the helpers.
    if selected.is_empty() {
        selected = tracing_only;
    }
    ensure!(
        selected.len() == 1,
        "expected one Whit component, found {}. Check the library or specify a crate name",
        selected.len()
    );
    let (group, found, writes, marked) = selected.pop().unwrap();
    let ns = &group.namespace.name;
    let trace = exports_whit_trace(group);
    if !trace && groups.values().any(exports_whit_trace) {
        eprintln!(
            "warning: whit_tracing::export!() is in another crate. Move it next to the models to generate the native tracing helpers"
        );
    }
    let settings = config::Settings::read(config(&group.namespace.crate_name).as_deref())?;
    let others = others(&groups, group, config);
    let mut files = Vec::new();
    for &language in languages {
        let view = settings.view(language)?;
        let checked = checked(group, &others, &view, &found, &writes, &marked, trace)?;
        if !checked.settings.is_empty() {
            bail!(
                "uniffi.toml does not fit the generated Whit files:\n  {}",
                checked.settings.join("\n  ")
            );
        }
        if !checked.clashes.is_empty() {
            bail!(
                "the generated Whit files clash with the component's type names:\n  {}",
                checked.clashes.join("\n  ")
            );
        }
        files.extend(checked.files);
    }
    println!(
        "Generated {} query models, {} actions and {} live models for {ns}",
        found.len(),
        writes.len(),
        marked.len()
    );
    Ok(files)
}

/// Render only the native tracing helpers, for builds without query models.
/// Returns nothing unless exactly one selected component exports WhitTrace.
/// A language whose uniffi.toml changes what the helpers call is skipped
/// with a warning.
pub fn render_tracing(
    metadata: Vec<Metadata>,
    component: Option<&str>,
    languages: &[Language],
    config: &dyn Fn(&str) -> Option<Utf8PathBuf>,
) -> Result<Vec<(Language, &'static str, String)>> {
    let mut groups = uniffi_meta::create_metadata_groups(&metadata);
    uniffi_meta::group_metadata(&mut groups, metadata)?;
    let mut traced = groups
        .iter()
        .filter(|(name, group)| component.is_none_or(|n| n == *name) && exports_whit_trace(group));
    let (Some((_, group)), None) = (traced.next(), traced.next()) else {
        return Ok(Vec::new());
    };
    let settings = match config::Settings::read(config(&group.namespace.crate_name).as_deref()) {
        Ok(settings) => settings,
        Err(error) => {
            eprintln!("warning: skipping the native tracing helpers: {error:#}");
            return Ok(Vec::new());
        }
    };
    let others = others(&groups, group, config);
    let mut files = Vec::new();
    for &language in languages {
        let checked = settings
            .view(language)
            .and_then(|view| checked(group, &others, &view, &[], &[], &[], true));
        match checked {
            Ok(checked) if !checked.settings.is_empty() => eprintln!(
                "warning: skipping the {language:?} tracing helpers because uniffi.toml does not fit them:\n  {}",
                checked.settings.join("\n  ")
            ),
            Ok(checked) if !checked.clashes.is_empty() => eprintln!(
                "warning: skipping the {language:?} tracing helpers because they clash with the component's type names:\n  {}",
                checked.clashes.join("\n  ")
            ),
            Ok(checked) => files.extend(checked.files),
            Err(error) => {
                eprintln!("warning: skipping the {language:?} tracing helpers: {error:#}")
            }
        }
    }
    Ok(files)
}

fn file_name(language: Language) -> &'static str {
    match language {
        Language::Swift => "WhitModels.swift",
        Language::Kotlin => "WhitModels.kt",
    }
}

/// The other crates in the library, with their settings. A crate whose
/// uniffi.toml cannot be read counts as having none: UniFFI reports it.
fn others<'a>(
    groups: &'a std::collections::HashMap<String, MetadataGroup>,
    group: &MetadataGroup,
    config: &dyn Fn(&str) -> Option<Utf8PathBuf>,
) -> Vec<(&'a MetadataGroup, config::Settings)> {
    groups
        .values()
        .filter(|other| other.namespace != group.namespace)
        .map(|other| {
            let path = config(&other.namespace.crate_name);
            let settings = config::Settings::read(path.as_deref()).unwrap_or_default();
            (other, settings)
        })
        .collect()
}

type Files = Vec<(Language, &'static str, String)>;

/// One language's files, with what would break them.
struct Checked {
    files: Files,
    /// Keys Whit does not know, and renames or exclusions of what the
    /// files use.
    settings: Vec<String>,
    /// Names the files declare or use that the component's types take.
    clashes: Vec<String>,
}

fn checked(
    group: &MetadataGroup,
    others: &[(&MetadataGroup, config::Settings)],
    view: &View,
    models: &[Model<'_>],
    actions: &[Action<'_>],
    lives: &[Live<'_>],
    trace: bool,
) -> Result<Checked> {
    let reserved = manifest::reserved(
        view.language,
        view.omit_labels(),
        models,
        actions,
        lives,
        trace,
    );
    ensure_present(group, &reserved)?;
    let settings = view.problems(&reserved, file_name(view.language));
    let ns = &group.namespace.name;
    let files = sources(
        ns,
        std::slice::from_ref(view),
        models,
        actions,
        lives,
        trace,
    )?;
    let mut clashes = Vec::new();
    if settings.is_empty() {
        // Swift puts every crate of the library in one module; Kotlin gives
        // each crate its own package.
        let mut types = type_names(group, view);
        if view.language == Language::Swift {
            for (other, settings) in others {
                let view = settings
                    .view(view.language)
                    .unwrap_or_else(|_| View::plain(view.language));
                types.extend(type_names(other, &view));
            }
        }
        let handles: BTreeSet<_> = models.iter().map(|m| m.name).collect();
        let types_named = live::spelled(lives, view);
        let spelled: BTreeSet<_> = reserved
            .spelled
            .iter()
            .filter(|n| !handles.contains(n.as_str()))
            .chain(&types_named)
            .collect();
        let query = !models.is_empty() || !actions.is_empty() || !lives.is_empty();
        clashes = clashes_in(view.language, &files, &types, &spelled, query);
    }
    Ok(Checked {
        files,
        settings,
        clashes,
    })
}

/// The names UniFFI gives a crate's types in one language, each with the
/// name in Rust.
fn type_names(group: &MetadataGroup, view: &View) -> BTreeMap<String, String> {
    let mut names = BTreeMap::new();
    for item in &group.items {
        let name = match item {
            Metadata::Object(o) => &o.name,
            Metadata::Record(r) => &r.name,
            Metadata::Enum(e) => &e.name,
            Metadata::CallbackInterface(c) => &c.name,
            Metadata::CustomType(c) => &c.name,
            _ => continue,
        };
        if !view.excludes(name) {
            let crate_name = &group.namespace.crate_name;
            names.insert(view.type_label(name), format!("{name} in {crate_name}"));
        }
    }
    names
}

/// The Swift runtime, which apps build as the WhitQuery module or compile
/// into the bindings' module.
const SWIFT_RUNTIME: [&str; 7] = [
    include_str!("../../../swift/ObservedQuery.swift"),
    include_str!("../../../swift/QueryDriver.swift"),
    include_str!("../../../swift/QueryModel.swift"),
    include_str!("../../../swift/QueryPosition.swift"),
    include_str!("../../../swift/SharedPool.swift"),
    include_str!("../../../swift/SnapshotObserver.swift"),
    include_str!("../../../swift/SwiftUI.swift"),
];

/// Swift files list names they reach without a module name. Keep conditional
/// references in the same template block as the code that uses them.
const PLAIN: &str = "// Reached without a module name: ";

fn plain_names(source: &str) -> impl Iterator<Item = &str> {
    source
        .lines()
        .filter_map(|line| line.strip_prefix(PLAIN))
        .flat_map(str::split_whitespace)
}

/// The generated files name everything from outside their package or
/// module unambiguously: Swift qualifies it with its module, and Kotlin
/// imports it by name. What remains are the top-level names the files
/// declare, the names Swift reaches without a module name, and in Kotlin
/// the names the files import.
fn clashes_in(
    language: Language,
    files: &Files,
    types: &BTreeMap<String, String>,
    spelled: &BTreeSet<&String>,
    query: bool,
) -> Vec<String> {
    let fix = |orig: &str| {
        let name = orig.split(' ').next().unwrap_or(orig);
        format!("Rename {name} in Rust, or give it another name with rename in uniffi.toml")
    };
    let mut found = Vec::new();
    let mut declared = Vec::new();
    for (_, file, contents) in files {
        declared.extend(top_level(contents).into_iter().map(|n| (*file, n)));
    }
    for (file, name) in &declared {
        if let Some(orig) = types.get(name) {
            found.push(format!(
                "{file} declares {name}, and so does {orig}. {}",
                fix(orig)
            ));
        }
    }
    if language == Language::Swift {
        let mut plain: BTreeSet<_> = files
            .iter()
            .flat_map(|(_, file, contents)| plain_names(contents).map(move |n| (*file, n)))
            .collect();
        // The runtime may share the module, where its own names count too.
        if query {
            plain.extend(
                SWIFT_RUNTIME
                    .iter()
                    .flat_map(|source| plain_names(source))
                    .map(|n| ("Whit's Swift runtime", n)),
            );
        }
        for (file, name) in plain {
            // A generated alias can hide its own target, as in
            // `typealias QueryPosition = QueryPosition` for a pager named Query.
            if declared.iter().any(|(_, n)| n == name) {
                found.push(format!(
                    "{file} refers to {name} without a module name, but Whit also declares {name}. Rename the query or action that generates {name}"
                ));
            }
            if let Some(orig) = types.get(name) {
                found.push(format!(
                    "{file} refers to {name} without a module name, but {orig} takes that name. {}",
                    fix(orig)
                ));
            }
        }
    }
    if language == Language::Kotlin {
        for (_, file, contents) in files {
            let mut imported = BTreeMap::new();
            for (path, name) in imports(contents) {
                if let Some(other) = imported.insert(name, path)
                    && other != path
                {
                    found.push(format!(
                        "{file} imports both {other} and {path} as {name}. Rename the query or action that leads to one of them"
                    ));
                }
            }
            for (name, path) in &imported {
                if spelled.contains(&name.to_string()) {
                    found.push(format!(
                        "{file} imports {path}, which hides the component's {name} that the file uses. Rename {name} in Rust"
                    ));
                }
                if declared.iter().any(|(_, n)| n == name) {
                    found.push(format!(
                        "{file} imports {path}, which hides {name} that Whit generates. Rename the query or action that leads to {name}"
                    ));
                }
            }
        }
    }
    found.sort();
    found.dedup();
    found
}

/// Names declared at the top level: lines that start at the first column
/// with modifiers and a declaration keyword.
fn top_level(source: &str) -> Vec<String> {
    const MODIFIERS: &[&str] = &[
        "public",
        "private",
        "internal",
        "fileprivate",
        "open",
        "final",
        "data",
        "sealed",
        "abstract",
        "fun",
        "value",
        "@unchecked",
    ];
    const KEYWORDS: &[&str] = &[
        "class",
        "struct",
        "enum",
        "protocol",
        "typealias",
        "actor",
        "interface",
        "object",
    ];
    let mut names = Vec::new();
    for line in source.lines() {
        if line.starts_with(char::is_whitespace) {
            continue;
        }
        let mut words = line.split_whitespace();
        while let Some(word) = words.next() {
            if word.starts_with('@') || MODIFIERS.contains(&word) {
                continue;
            }
            if KEYWORDS.contains(&word)
                && let Some(name) = words.next()
            {
                let end = name
                    .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                    .unwrap_or(name.len());
                if end > 0 {
                    names.push(name[..end].to_owned());
                }
            }
            break;
        }
    }
    names
}

/// A Kotlin file's imports, each with the name it binds.
fn imports(source: &str) -> Vec<(&str, &str)> {
    source
        .lines()
        .filter_map(|line| line.strip_prefix("import "))
        .map(|rest| match rest.split_once(" as ") {
            Some((path, alias)) => (path.trim(), alias.trim()),
            None => (rest.trim(), rest.trim().rsplit('.').next().unwrap_or(rest)),
        })
        .collect()
}

fn model_templates(language: Language, paged: bool) -> &'static [&'static str] {
    match (language, paged) {
        (Language::Swift, false) => &[include_str!("query.swift")],
        (Language::Swift, true) => &[include_str!("pages.swift")],
        (Language::Kotlin, false) => &[include_str!("query.kt"), include_str!("state.kt")],
        (Language::Kotlin, true) => &[include_str!("pages.kt"), include_str!("lazy.kt")],
    }
}

fn action_templates(language: Language) -> &'static [&'static str] {
    match language {
        Language::Swift => &[include_str!("action.swift")],
        Language::Kotlin => &[include_str!("action.kt"), include_str!("remember.kt")],
    }
}

/// Fail when the macros' metadata lacks something the manifest lists,
/// which means the manifest and the templates have drifted apart.
fn ensure_present(group: &MetadataGroup, reserved: &config::Reserved) -> Result<()> {
    let exists = |ty: &str, path: &str| {
        let (member, inner) = path.split_once('.').unwrap_or((path, ""));
        let args = |inputs: &[uniffi_meta::FnParamMetadata]| {
            inner.is_empty() || inputs.iter().any(|p| p.name == inner)
        };
        let fields = |fields: &[uniffi_meta::FieldMetadata]| {
            inner.is_empty() || fields.iter().any(|f| f.name == inner)
        };
        group.items.iter().any(|item| match item {
            _ if path.is_empty() => {
                matches!(item,
                Metadata::Object(o) if o.name == ty)
                    || matches!(item, Metadata::Record(r) if r.name == ty)
                    || matches!(item, Metadata::Enum(e) if e.name == ty)
                    || matches!(item, Metadata::CallbackInterface(c) if c.name == ty)
            }
            Metadata::Method(m) => m.self_name == ty && m.name == member && args(&m.inputs),
            Metadata::Constructor(c) => c.self_name == ty && c.name == member && args(&c.inputs),
            Metadata::TraitMethod(m) => m.trait_name == ty && m.name == member && args(&m.inputs),
            Metadata::Record(r) => r.name == ty && r.fields.iter().any(|f| f.name == path),
            Metadata::Enum(e) => {
                e.name == ty
                    && e.variants
                        .iter()
                        .any(|v| v.name == member && fields(&v.fields))
            }
            _ => false,
        })
    };
    for (ty, paths) in &reserved.types {
        for path in std::iter::once("").chain(paths.iter().map(String::as_str)) {
            ensure!(
                exists(ty, path),
                "Whit expected {ty} {path} in the component's API"
            );
        }
    }
    Ok(())
}

/// Resolve the label markers in Swift templates. `⟨label: ⟩` is an
/// argument label at a call. `⟪_ ⟫` drops a parameter's label in a
/// conformance. UniFFI omits both with omit_argument_labels.
fn swift_labels(source: &str, omit: bool) -> String {
    let mut out = String::with_capacity(source.len());
    let mut rest = source;
    while let Some(i) = rest.find(['⟨', '⟪']) {
        out.push_str(&rest[..i]);
        let call = rest[i..].starts_with('⟨');
        let close = if call { '⟩' } else { '⟫' };
        let body = &rest[i + '⟨'.len_utf8()..];
        let end = body.find(close).expect("unclosed label marker");
        if call != omit {
            out.push_str(&body[..end]);
        }
        rest = &body[end + close.len_utf8()..];
    }
    out.push_str(rest);
    out
}

/// Match the bridge from whit_tracing::export!() by the shape the helpers
/// call, not by its name alone.
fn exports_whit_trace(group: &MetadataGroup) -> bool {
    let trace = |ty: &Type| matches!(ty, Type::Object { name, .. } if name == "WhitTrace");
    let mut object = false;
    let mut constructor = false;
    let mut event = false;
    let mut sink = false;
    for item in &group.items {
        match item {
            Metadata::Object(o) if o.name == "WhitTrace" => object = true,
            Metadata::Constructor(c) if c.self_name == "WhitTrace" && c.name == "new" => {
                constructor = matches!(c.inputs.as_slice(), [operation, parent]
                    if operation.ty == Type::String
                        && matches!(&parent.ty, Type::Optional { inner_type } if trace(inner_type)));
            }
            Metadata::Method(m) if m.self_name == "WhitTrace" && m.name == "event" => {
                event = matches!(m.inputs.as_slice(), [name] if name.ty == Type::String);
            }
            Metadata::TraitMethod(m) if m.trait_name == "WhitLogSink" && m.name == "write_line" => {
                sink = matches!(m.inputs.as_slice(), [line] if line.ty == Type::String);
            }
            _ => {}
        }
    }
    object && constructor && event && sink
}

fn sources(
    ns: &str,
    views: &[View],
    models: &[Model<'_>],
    actions: &[Action<'_>],
    lives: &[Live<'_>],
    trace: bool,
) -> Result<Vec<(Language, &'static str, String)>> {
    let mut files = Vec::new();
    let header = "// Generated by whit-query-bindgen. Regenerate after changing the Rust API.\n";
    // Without models or actions, skip the WhitQuery import and Compose file.
    let query = !models.is_empty() || !actions.is_empty() || !lives.is_empty();
    // Helpers depend only on WhitTrace, so custom exports can use them too.
    let trace = trace || actions.iter().any(|action| action.traced);
    for view in views {
        let language = view.language;
        match language {
            Language::Swift => {
                let mut swift = format!("{header}import Foundation\n");
                if query {
                    swift += "#if canImport(SwiftUI) || WHIT_OBSERVATION\nimport Observation\n#endif\n#if canImport(WhitQuery)\nimport WhitQuery\n#endif\n";
                }
                if trace {
                    swift += include_str!("trace.swift");
                }
                for model in models {
                    for template in model_templates(language, model.paged) {
                        swift += &model.render(view, ns, template)?;
                    }
                }
                for action in actions {
                    for template in action_templates(language) {
                        swift += &action.render(view, template)?;
                    }
                }
                for live in lives {
                    swift += &live.render(view, include_str!("live.swift"))?;
                }
                let swift = swift_labels(&swift, view.omit_labels());
                files.push((language, file_name(language), swift));
            }
            Language::Kotlin => {
                let package = view.package(ns);
                let mut kotlin = String::new();
                let mut compose = String::new();
                if trace {
                    kotlin += include_str!("trace.kt");
                }
                if !actions.is_empty() {
                    kotlin += include_str!("action-state.kt");
                }
                // The first template goes to the plain Kotlin file, the second
                // to the Compose file.
                for model in models {
                    let [flow, state] = model_templates(language, model.paged) else {
                        unreachable!("Kotlin models have two templates")
                    };
                    kotlin += &model.render(view, ns, flow)?;
                    compose += &model.render(view, ns, state)?;
                }
                for action in actions {
                    let [flow, state] = action_templates(language) else {
                        unreachable!("Kotlin actions have two templates")
                    };
                    kotlin += &action.render(view, flow)?;
                    compose += &action.render(view, state)?;
                }
                // The inputs are Compose state: a text field needs its own
                // edits back in the same frame.
                for live in lives {
                    compose += &live.render(view, include_str!("live.kt"))?;
                }
                let file = |body: &str| kotlin_file(header, &package, body);
                files.push((language, file_name(language), file(&kotlin)));
                if query {
                    files.push((language, "WhitCompose.kt", file(&compose)));
                }
            }
        }
    }
    Ok(files)
}

/// Each Kotlin template imports every name it uses from outside its
/// package by its own name. Explicit imports win over the package's own
/// declarations, so the component's types cannot hide them.
fn kotlin_file(header: &str, package: &str, body: &str) -> String {
    let (imports, rest): (Vec<_>, Vec<_>) = body
        .split_inclusive('\n')
        .partition(|line| line.starts_with("import "));
    let imports: BTreeSet<_> = imports.into_iter().collect();
    format!(
        "{header}package {package}\n\n{}{}",
        imports.into_iter().collect::<String>(),
        rest.concat()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Check the names each rendered variant uses, including optional blocks.
    #[test]
    fn swift_files_list_what_they_reach_without_a_module() {
        let runtime: BTreeSet<String> = SWIFT_RUNTIME.iter().flat_map(|s| top_level(s)).collect();
        let modules = [
            "Swift",
            "_Concurrency",
            "Foundation",
            "Observation",
            "SwiftUI",
            "os",
        ];
        let pages = include_str!("pages.swift");
        let templates = [
            include_str!("query.swift"),
            &position_blocks(pages, false),
            &position_blocks(pages, true),
            include_str!("action.swift"),
            include_str!("trace.swift"),
            include_str!("live.swift"),
        ];
        for (source, template) in SWIFT_RUNTIME
            .iter()
            .map(|s| (s, false))
            .chain(templates.iter().map(|s| (s, true)))
        {
            let code: String = source
                .lines()
                .filter(|l| !l.trim_start().starts_with("//"))
                .collect::<Vec<_>>()
                .join("\n");
            let words: BTreeSet<&str> = code
                .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.'))
                .flat_map(|w| w.split('.').next())
                .collect();
            let mut used: BTreeSet<&str> = modules
                .iter()
                .copied()
                .filter(|m| code.contains(&format!("{m}.")) && words.contains(m))
                .collect();
            if template {
                used.extend(
                    runtime
                        .iter()
                        .map(String::as_str)
                        .filter(|n| words.contains(n)),
                );
            }
            if code.contains("@TaskLocal") {
                used.insert("TaskLocal");
            }
            let listed: BTreeSet<&str> = plain_names(source).collect();
            assert_eq!(listed, used, "{}", source.lines().next().unwrap());
        }
    }

    #[test]
    fn swift_pagers_only_reserve_query_position_when_saving_positions() {
        let types = BTreeMap::from([("QueryPosition".into(), "QueryPosition in app".into())]);
        assert!(swift_pager_clashes("Feed", false, &types).is_empty());
        let clashes = swift_pager_clashes("Feed", true, &types);
        assert!(clashes.iter().any(|s| s.contains("QueryPosition in app")));
    }

    #[test]
    fn swift_pagers_reject_a_self_referential_position_alias() {
        let types = BTreeMap::new();
        assert!(swift_pager_clashes("Query", false, &types).is_empty());
        let clashes = swift_pager_clashes("Query", true, &types);
        assert!(clashes.iter().any(|s| s.contains("QueryPosition")));
    }

    fn swift_pager_clashes(
        name: &str,
        position: bool,
        types: &BTreeMap<String, String>,
    ) -> Vec<String> {
        let pager = Model {
            name,
            list: false,
            paged: true,
            position,
        };
        let swift = Language::Swift;
        let files = sources("app", &[View::plain(swift)], &[pager], &[], &[], false).unwrap();
        clashes_in(swift, &files, types, &BTreeSet::new(), true)
    }

    #[test]
    fn generated_declarations_and_imports_are_read() {
        let model = Model {
            name: "Search",
            list: false,
            paged: true,
            position: true,
        };
        let render = |language| {
            sources("demo", &[View::plain(language)], &[model], &[], &[], true)
                .unwrap()
                .into_iter()
                .map(|(_, name, contents)| (name, contents))
                .collect::<Vec<_>>()
        };
        let swift = render(Language::Swift);
        assert_eq!(
            top_level(&swift[0].1),
            [
                "WhitTracing",
                "WhitSystemLog",
                "SearchDriverWake",
                "SearchPosition",
                "SearchModel",
                "SearchQueries",
            ]
        );
        let kotlin = render(Language::Kotlin);
        assert_eq!(
            top_level(&kotlin[0].1),
            [
                "WhitTraceElement",
                "SearchDriverWake",
                "SearchPosition",
                "SearchQueries",
            ]
        );
        let imports = imports(&kotlin[0].1);
        assert!(imports.contains(&("uniffi.demo.Search", "SearchHandle")));
        assert!(imports.contains(&("kotlinx.coroutines.flow.Flow", "Flow")));
        // Nothing reaches the file through a star import.
        assert!(kotlin.iter().all(|(_, c)| !c.contains(".*\n")));
    }
    #[test]
    fn single_language_output_matches_the_combined_build() {
        let model = Model {
            name: "Find",
            list: false,
            paged: false,
            position: false,
        };
        let render = |languages: &[Language]| {
            let views: Vec<_> = languages.iter().map(|&l| View::plain(l)).collect();
            sources(
                "demo",
                &views,
                std::slice::from_ref(&model),
                &[],
                &[],
                false,
            )
            .unwrap()
            .into_iter()
            .map(|(_, name, contents)| (name, contents))
            .collect::<Vec<_>>()
        };
        let mut files = render(&[Language::Swift]);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].0, "WhitModels.swift");
        let kotlin = render(&[Language::Kotlin]);
        assert_eq!(kotlin.len(), 2);
        assert_eq!(kotlin[0].0, "WhitModels.kt");
        assert_eq!(kotlin[1].0, "WhitCompose.kt");
        files.extend(kotlin);
        assert_eq!(files, render(&[Language::Swift, Language::Kotlin]));
    }

    fn param(name: &str, ty: Type) -> uniffi_meta::FnParamMetadata {
        uniffi_meta::FnParamMetadata {
            name: name.into(),
            ty,
            pass_by: uniffi_meta::PassBy::Value,
            optional: false,
            default: None,
        }
    }

    /// The records whit_tracing::export!() produces, or only the object.
    fn tracing_only(crate_name: &str, complete: bool) -> Vec<Metadata> {
        let object = Type::Object {
            module_path: crate_name.into(),
            name: "WhitTrace".into(),
            imp: uniffi_meta::ObjectImpl::Struct,
        };
        let mut items = vec![
            Metadata::Namespace(uniffi_meta::NamespaceMetadata {
                crate_name: crate_name.into(),
                name: crate_name.into(),
            }),
            Metadata::Object(uniffi_meta::ObjectMetadata {
                module_path: crate_name.into(),
                name: "WhitTrace".into(),
                orig_name: None,
                remote: false,
                imp: uniffi_meta::ObjectImpl::Struct,
                docstring: None,
            }),
        ];
        if complete {
            items.push(Metadata::Constructor(uniffi_meta::ConstructorMetadata {
                module_path: crate_name.into(),
                self_name: "WhitTrace".into(),
                name: "new".into(),
                orig_name: None,
                is_async: false,
                inputs: vec![
                    param("operation", Type::String),
                    param(
                        "parent",
                        Type::Optional {
                            inner_type: Box::new(object),
                        },
                    ),
                ],
                throws: None,
                checksum: None,
                docstring: None,
            }));
            items.push(Metadata::Method(uniffi_meta::MethodMetadata {
                module_path: crate_name.into(),
                self_name: "WhitTrace".into(),
                name: "event".into(),
                orig_name: None,
                is_async: false,
                inputs: vec![param("name", Type::String)],
                return_type: None,
                throws: None,
                takes_self_by_arc: false,
                checksum: None,
                docstring: None,
            }));
            items.push(Metadata::CallbackInterface(
                uniffi_meta::CallbackInterfaceMetadata {
                    module_path: crate_name.into(),
                    name: "WhitLogSink".into(),
                    docstring: None,
                },
            ));
            items.push(Metadata::TraitMethod(uniffi_meta::TraitMethodMetadata {
                module_path: crate_name.into(),
                trait_name: "WhitLogSink".into(),
                index: 0,
                name: "write_line".into(),
                orig_name: None,
                is_async: false,
                inputs: vec![param("line", Type::String)],
                return_type: None,
                throws: None,
                takes_self_by_arc: false,
                checksum: None,
                docstring: None,
            }));
        }
        items
    }

    fn no_config(_: &str) -> Option<Utf8PathBuf> {
        None
    }

    #[test]
    fn a_component_with_only_tracing_gets_helpers() {
        let both = [Language::Swift, Language::Kotlin];
        let files = render(tracing_only("app", true), None, &both, &no_config).unwrap();
        let names: Vec<_> = files.iter().map(|(_, name, _)| *name).collect();
        // No query models, so no Compose adapters or WhitQuery imports.
        assert_eq!(names, ["WhitModels.swift", "WhitModels.kt"]);
        assert!(files[0].2.contains("enum WhitTracing"));
        assert!(!files[0].2.contains("WhitQuery"));
        assert!(files[1].2.contains("package uniffi.app\n"));
        assert!(files[1].2.contains("fun currentWhitTrace"));
        assert!(!files[1].2.contains("import whit.query"));
        let named = render(
            tracing_only("app", true),
            Some("app"),
            &[Language::Swift],
            &no_config,
        );
        assert_eq!(named.unwrap().len(), 1);
        let plain = render_tracing(tracing_only("app", true), None, &both, &no_config).unwrap();
        assert_eq!(plain, files);
        let other = render_tracing(tracing_only("app", true), Some("other"), &both, &no_config);
        assert!(other.unwrap().is_empty());
    }

    #[test]
    fn a_type_named_whit_trace_is_not_the_bridge() {
        let both = [Language::Swift, Language::Kotlin];
        assert!(render(tracing_only("app", false), None, &both, &no_config).is_err());
        let plain = render_tracing(tracing_only("app", false), None, &both, &no_config);
        assert!(plain.unwrap().is_empty());
    }

    #[test]
    fn helpers_follow_the_uniffi_configuration() {
        let dir = std::env::temp_dir().join(format!("whit-bindgen-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = Utf8PathBuf::from_path_buf(dir.join("uniffi.toml")).unwrap();
        let config = |_: &str| Some(path.clone());
        let both = [Language::Swift, Language::Kotlin];

        fs::write(
            &path,
            "[bindings.kotlin]\npackage_name = \"com.example.editor\"\n",
        )
        .unwrap();
        let files = render_tracing(tracing_only("app", true), None, &both, &config).unwrap();
        assert!(
            files[1].2.starts_with("// Generated")
                && files[1].2.contains("\npackage com.example.editor\n")
        );

        // Renaming what the helpers call breaks them, so skip or refuse.
        fs::write(
            &path,
            "[bindings.kotlin.rename]\n\"WhitTrace.event\" = \"mark\"\n",
        )
        .unwrap();
        let files = render_tracing(tracing_only("app", true), None, &both, &config).unwrap();
        assert_eq!(
            files.iter().map(|f| f.1).collect::<Vec<_>>(),
            ["WhitModels.swift"]
        );
        let error = render(tracing_only("app", true), None, &both, &config).unwrap_err();
        assert!(error.to_string().contains("WhitTrace.event"), "{error}");

        fs::write(
            &path,
            "[bindings.swift]\nexclude = [\"install_whit_tracing\"]\n",
        )
        .unwrap();
        let files = render_tracing(tracing_only("app", true), None, &both, &config).unwrap();
        assert_eq!(
            files.iter().map(|f| f.1).collect::<Vec<_>>(),
            ["WhitModels.swift", "WhitModels.kt"]
        );

        // Unrelated renames keep working.
        fs::write(&path, "[bindings.swift.rename]\n\"Other\" = \"Renamed\"\n").unwrap();
        assert_eq!(
            render(tracing_only("app", true), None, &both, &config)
                .unwrap()
                .len(),
            2
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn swift_label_markers_follow_omit_argument_labels() {
        let source = "f(⟨key: ⟩key) func g(⟪_ ⟫line: String)";
        assert_eq!(
            swift_labels(source, false),
            "f(key: key) func g(line: String)"
        );
        assert_eq!(swift_labels(source, true), "f(key) func g(_ line: String)");
    }

    #[test]
    fn exported_trace_emits_helpers_without_traced_commands() {
        let helpers = |trace| {
            let views = [View::plain(Language::Swift), View::plain(Language::Kotlin)];
            sources("demo", &views, &[], &[], &[], trace)
                .unwrap()
                .into_iter()
                .map(|(_, _, contents)| {
                    contents.contains("enum WhitTracing")
                        || contents.contains("fun currentWhitTrace")
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(helpers(true), [true, true]);
        assert_eq!(helpers(false), [false, false]);
    }

    #[test]
    fn only_list_queries_offer_row_reconciliation() {
        for list in [false, true] {
            let model = Model {
                name: "Find",
                list,
                paged: false,
                position: false,
            };
            let flow = model
                .render(
                    &View::plain(Language::Kotlin),
                    "demo",
                    include_str!("query.kt"),
                )
                .unwrap();
            let compose = model
                .render(
                    &View::plain(Language::Kotlin),
                    "demo",
                    include_str!("state.kt"),
                )
                .unwrap();
            assert_eq!(flow.contains(".reuseRows("), list);
            assert_eq!(compose.contains("itemKey"), list);
            assert!(!flow.contains('@'));
            assert!(!compose.contains("@ITEM_KEY@"));
        }
    }
    #[test]
    fn position_factories_are_generated_only_for_opted_in_pagers() {
        for position in [false, true] {
            let model = Model {
                name: "Feed",
                list: false,
                paged: true,
                position,
            };
            let swift = model
                .render(
                    &View::plain(Language::Swift),
                    "demo",
                    include_str!("pages.swift"),
                )
                .unwrap();
            let kotlin = model
                .render(
                    &View::plain(Language::Kotlin),
                    "demo",
                    include_str!("pages.kt"),
                )
                .unwrap();
            let compose = model
                .render(
                    &View::plain(Language::Kotlin),
                    "demo",
                    include_str!("lazy.kt"),
                )
                .unwrap();
            assert_eq!(swift.contains("store.positionAnchor"), position);
            assert_eq!(kotlin.contains("store::positionAnchor"), position);
            assert_eq!(compose.contains("FeedPositionSaver"), position);
            for output in [swift, kotlin, compose] {
                assert!(!output.contains("@IF_POSITION@"));
                assert!(!output.contains("@END_POSITION@"));
            }
        }
    }
}
