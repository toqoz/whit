//! The parts of a component's uniffi.toml that matter to the generated
//! files. Those files never spell the application's types: they reach them
//! through the types Whit's macros generate, so only renames and
//! exclusions of those types can break them. See
//! query/README.md#uniffi-settings for the user-facing table. Update
//! `SWIFT_KEYS` and `KOTLIN_KEYS` with that table when UniFFI is upgraded.
use crate::Language;
use anyhow::{Context, Result};
use camino::{Utf8Path, Utf8PathBuf};
use heck::ToSnakeCase;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;

/// Every key of UniFFI 0.33's Swift configuration.
pub(crate) const SWIFT_KEYS: &[&str] = &[
    "custom_types",
    "exclude",
    "ffi_module_filename",
    "ffi_module_name",
    "generate_case_iterable_conformance",
    "generate_codable_conformance",
    "generate_immutable_records",
    "generate_module_map",
    "link_frameworks",
    "module_name",
    "mutable_records",
    "omit_argument_labels",
    "omit_checksums",
    "omit_localized_error_conformance",
    "rename",
];

/// Every key of UniFFI 0.33's Kotlin configuration.
pub(crate) const KOTLIN_KEYS: &[&str] = &[
    "android",
    "android_cleaner",
    "cdylib_name",
    "custom_types",
    "exclude",
    "external_packages",
    "generate_immutable_records",
    "java_8_compatible",
    "kotlin_target_version",
    "mutable_records",
    "omit_checksums",
    "package_name",
    "rename",
];

fn section_name(language: Language) -> &'static str {
    match language {
        Language::Swift => "swift",
        Language::Kotlin => "kotlin",
    }
}

/// The component's uniffi.toml, read lazily per language so that a section
/// for a language Whit does not generate is never examined.
#[derive(Clone, Default)]
pub(crate) struct Settings {
    path: Option<Utf8PathBuf>,
    table: toml::Table,
}

/// One language section of the component's uniffi.toml.
#[derive(Clone, Default)]
pub(crate) struct View {
    pub(crate) language: Language,
    path: String,
    unknown: Vec<String>,
    rename: Vec<(String, String)>,
    exclude: Vec<String>,
    omit_labels: bool,
    package: Option<String>,
}

/// The types Whit's macros generate, with what the generated files use of
/// each: members such as `observe` or `Updated`, and arguments or fields
/// such as `observe.key` or `Updated.value` where their names matter.
/// These names are Whit's to choose, so uniffi.toml must leave them.
#[derive(Default)]
pub(crate) struct Reserved {
    pub(crate) types: BTreeMap<String, BTreeSet<String>>,
    /// The types whose names the generated files spell.
    pub(crate) spelled: BTreeSet<String>,
    /// Type names the generated files declare themselves.
    pub(crate) declared: BTreeSet<String>,
}

impl Settings {
    pub(crate) fn read(path: Option<&Utf8Path>) -> Result<Self> {
        let Some(path) = path.filter(|p| p.is_file()) else {
            return Ok(Self::default());
        };
        let text = fs::read_to_string(path).with_context(|| format!("reading {path}"))?;
        let table = text.parse().with_context(|| format!("reading {path}"))?;
        Ok(Self {
            path: Some(path.to_owned()),
            table,
        })
    }

    #[cfg(test)]
    pub(crate) fn parse(text: &str) -> Result<Self> {
        Ok(Self {
            path: None,
            table: text.parse()?,
        })
    }

    pub(crate) fn view(&self, language: Language) -> Result<View> {
        let name = section_name(language);
        let path = self
            .path
            .as_ref()
            .map_or("uniffi.toml".into(), |p| p.to_string());
        let Some(value) = self.table.get("bindings").and_then(|b| b.get(name)) else {
            return Ok(View {
                language,
                path,
                ..View::default()
            });
        };
        let place = format!("{path}: [bindings.{name}]");
        let config = value
            .as_table()
            .with_context(|| format!("{place} must be a table"))?;
        let keys = match language {
            Language::Swift => SWIFT_KEYS,
            Language::Kotlin => KOTLIN_KEYS,
        };
        let string = |key: &str, v: &toml::Value| {
            v.as_str()
                .map(str::to_owned)
                .with_context(|| format!("{place} {key} must be a string"))
        };
        let exclude = match config.get("exclude") {
            None => Vec::new(),
            Some(v) => v
                .as_array()
                .with_context(|| format!("{place} exclude must be a list of strings"))?
                .iter()
                .map(|e| string("exclude", e))
                .collect::<Result<_>>()?,
        };
        let rename = match config.get("rename") {
            None => Vec::new(),
            Some(v) => v
                .as_table()
                .with_context(|| format!("{place} rename must be a table"))?
                .iter()
                .map(|(k, v)| Ok((k.clone(), string(&format!("rename.\"{k}\""), v)?)))
                .collect::<Result<_>>()?,
        };
        Ok(View {
            language,
            unknown: config
                .keys()
                .filter(|k| !keys.contains(&k.as_str()))
                .cloned()
                .collect(),
            rename,
            exclude,
            omit_labels: match config.get("omit_argument_labels") {
                None => false,
                Some(v) => v.as_bool().with_context(|| {
                    format!("{place} omit_argument_labels must be true or false")
                })?,
            },
            package: config
                .get("package_name")
                .map(|v| string("package_name", v))
                .transpose()?,
            path,
        })
    }
}

impl View {
    #[cfg(test)]
    pub(crate) fn plain(language: Language) -> Self {
        Self {
            language,
            ..Self::default()
        }
    }

    pub(crate) fn omit_labels(&self) -> bool {
        self.language == Language::Swift && self.omit_labels
    }

    /// UniFFI's Kotlin package for the component.
    pub(crate) fn package(&self, namespace: &str) -> String {
        self.package
            .clone()
            .unwrap_or_else(|| format!("uniffi.{namespace}"))
    }

    /// Settings that would break the generated file: unknown keys, and
    /// renames or exclusions that touch what Whit generates and uses.
    /// `types` holds the names of the types the component declares.
    pub(crate) fn problems(
        &self,
        reserved: &Reserved,
        types: &BTreeSet<String>,
        file: &str,
    ) -> Vec<String> {
        let place = format!("{}: [bindings.{}]", self.path, section_name(self.language));
        let mut found: Vec<String> = self
            .unknown
            .iter()
            .map(|key| {
                format!(
                    "{place} {key} is not a UniFFI 0.33 setting, so Whit cannot tell whether it changes what {file} calls. Remove it, or update Whit if a newer UniFFI added it"
                )
            })
            .collect();
        // A key names a type, a member, or a member's argument or field.
        let used = |key: &str| -> Option<String> {
            let (ty, rest) = key.split_once('.').unwrap_or((key, ""));
            let paths = reserved.types.get(ty)?;
            if rest.is_empty() {
                reserved
                    .spelled
                    .contains(ty)
                    .then(|| format!("{ty}, which {file} names"))
            } else {
                paths
                    .contains(rest)
                    .then(|| format!("{key}, which {file} uses"))
            }
        };
        let same = |a: &str, b: &str| a.to_snake_case() == b.to_snake_case();
        let fix = "Remove that entry: Whit relies on the names its macros give these items";
        for key in &self.exclude {
            if let Some(what) = used(key) {
                found.push(format!("{place} exclude \"{key}\" removes {what}. {fix}"));
            }
        }
        for (key, value) in &self.rename {
            let entry = format!("{place} rename \"{key}\" = \"{value}\"");
            if let Some(what) = used(key) {
                found.push(format!("{entry} renames {what}. {fix}"));
                continue;
            }
            // Nor may a type take a name the file declares. Other clashes,
            // such as two types with one name, break UniFFI's own bindings,
            // and a method that takes a used name is a legal overload.
            let taken = (!key.contains('.') && types.contains(key))
                .then(|| reserved.declared.iter().find(|n| same(n, value)))
                .flatten()
                .map(|n| format!("{n}, which {file} declares"));
            if let Some(what) = taken {
                found.push(format!(
                    "{entry} gives another item the name of {what}. {fix}"
                ));
            }
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sections_are_read_per_language() {
        let settings = Settings::parse(
            "[bindings.kotlin]\nfuture = 1\n[bindings.swift]\nomit_argument_labels = \"yes\"\n[bindings.python]\nanything = 1\n",
        )
        .unwrap();
        let kotlin = settings.view(Language::Kotlin).unwrap();
        assert_eq!(kotlin.unknown, ["future"]);
        let error = settings.view(Language::Swift).err().unwrap();
        assert!(
            error.to_string().contains("omit_argument_labels"),
            "{error}"
        );
    }

    fn problems(toml: &str) -> Vec<String> {
        let reserved = Reserved {
            types: BTreeMap::from([(
                "SearchStore".into(),
                BTreeSet::from([
                    "refresh".into(),
                    "discard".into(),
                    "observe".into(),
                    "observe.key".into(),
                ]),
            )]),
            spelled: BTreeSet::from(["SearchStore".into()]),
            declared: BTreeSet::from(["SearchQueries".into()]),
        };
        let types = BTreeSet::from(["SearchStore".into(), "Item".into()]);
        Settings::parse(toml)
            .unwrap()
            .view(Language::Swift)
            .unwrap()
            .problems(&reserved, &types, "WhitModels.swift")
    }

    #[test]
    fn only_settings_that_touch_used_items_are_refused() {
        // Unused members, other types, functions and other languages.
        for toml in [
            "",
            "[bindings.swift]\nexclude = [\"SearchStore.last_read_us\", \"Item\"]\n",
            "[bindings.swift.rename]\n\"SearchStore.last_read_us\" = \"refresh\"\nItem = \"Row\"\nsearch = \"SearchQueries\"\n\"SearchStore.prefetch.key\" = \"refresh\"\n",
            "[bindings.kotlin.rename]\nSearchStore = \"Other\"\n",
        ] {
            assert_eq!(problems(toml), Vec::<String>::new(), "{toml}");
        }
        for (toml, expected) in [
            (
                "[bindings.swift]\nexclude = [\"SearchStore\"]\n",
                "removes SearchStore, which WhitModels.swift names",
            ),
            (
                "[bindings.swift.rename]\n\"SearchStore.observe.key\" = \"q\"\n",
                "renames SearchStore.observe.key, which WhitModels.swift uses",
            ),
            (
                "[bindings.swift.rename]\n\"SearchStore.refresh\" = \"discard\"\n\"SearchStore.discard\" = \"refresh\"\n",
                "renames SearchStore.refresh",
            ),
            (
                "[bindings.swift.rename]\nItem = \"SearchQueries\"\n",
                "name of SearchQueries, which WhitModels.swift declares",
            ),
            (
                "[bindings.swift]\nfuture = true\n",
                "future is not a UniFFI 0.33 setting",
            ),
        ] {
            let found = problems(toml);
            assert!(
                found.iter().any(|p| p.contains(expected)),
                "{toml}: {found:?}"
            );
        }
    }

    /// UniFFI ignores keys it does not know, so a new UniFFI setting would
    /// reach the generated files unnoticed. Recheck both key lists against
    /// UniFFI's Config structs when this version changes.
    #[test]
    fn settings_table_matches_the_pinned_uniffi() {
        let lock = include_str!("../../../../Cargo.lock");
        let version = lock
            .split("[[package]]")
            .find(|p| p.contains("name = \"uniffi_bindgen\""))
            .and_then(|p| p.lines().find_map(|l| l.strip_prefix("version = ")))
            .unwrap();
        assert_eq!(
            version, "\"0.33.0\"",
            "UniFFI changed. Update SWIFT_KEYS, KOTLIN_KEYS and query/README.md#uniffi-settings"
        );
    }
}
