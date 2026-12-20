//! Read the type names a generated file declares and the ones it refers to,
//! so clashes with the component's own types are found from the output
//! itself instead of a hand-kept list.

use std::collections::BTreeSet;

#[derive(Debug, Default, PartialEq)]
pub(crate) struct Names {
    /// Types declared at the top level of the file.
    pub(crate) top: BTreeSet<String>,
    /// Types declared inside the file's own scopes: nested types,
    /// associated types and generic parameters.
    pub(crate) nested: BTreeSet<String>,
    /// Unqualified type names the file refers to.
    pub(crate) refs: BTreeSet<String>,
}

const DECLARES: &[&str] = &[
    "class",
    "struct",
    "enum",
    "protocol",
    "interface",
    "object",
    "typealias",
    "associatedtype",
    "actor",
];
/// Words that read like types but are part of the language.
const SWIFT_KEYWORDS: &[&str] = &["Self", "Any", "Type", "Protocol"];

#[derive(Clone, Copy, PartialEq)]
enum Token<'a> {
    Word(&'a str, bool),
    Punct(char),
}

/// Split into words and punctuation, without comments, string literals and
/// preprocessor, import and package lines. A word carries whether a `.`
/// qualifies it.
fn tokens(source: &str) -> Vec<Token<'_>> {
    let mut out = Vec::new();
    // Byte offsets into `source` are kept for the returned slices, so the
    // skipped lines are masked rather than removed.
    let bytes = source.as_bytes();
    let mut keep = vec![true; bytes.len()];
    let mut offset = 0;
    for line in source.split_inclusive('\n') {
        let trimmed = line.trim_start();
        if trimmed.starts_with('#')
            || trimmed.starts_with("import ")
            || trimmed.starts_with("package ")
        {
            keep[offset..offset + line.len()].fill(false);
        }
        offset += line.len();
    }
    let mut i = 0;
    let mut qualified = false;
    while i < bytes.len() {
        if !keep[i] {
            i += 1;
            continue;
        }
        let rest = &source[i..];
        let c = rest.chars().next().unwrap();
        if rest.starts_with("//") {
            i += rest.find('\n').unwrap_or(rest.len());
        } else if rest.starts_with("/*") {
            i += rest.find("*/").map_or(rest.len(), |e| e + 2);
        } else if c == '"' || c == '\'' {
            let mut j = 1;
            while let Some(d) = rest[j..].chars().next() {
                j += d.len_utf8();
                if d == '\\' {
                    j += rest[j..].chars().next().map_or(0, char::len_utf8);
                } else if d == c || d == '\n' {
                    break;
                }
            }
            i += j;
            qualified = false;
        } else if c.is_alphabetic() || c == '_' {
            let len = rest
                .find(|d: char| !(d.is_alphanumeric() || d == '_'))
                .unwrap_or(rest.len());
            out.push(Token::Word(&rest[..len], qualified));
            qualified = false;
            i += len;
        } else if c.is_whitespace() || c.is_ascii_digit() {
            i += c.len_utf8();
        } else {
            qualified = c == '.';
            if c != '.' {
                out.push(Token::Punct(c));
            }
            i += c.len_utf8();
        }
    }
    out
}

pub(crate) fn scan(source: &str, swift: bool) -> Names {
    let tokens = tokens(source);
    let mut names = Names::default();
    let mut depth = 0usize;
    let mut i = 0;
    let is_type = |w: &str| {
        w.starts_with(|c: char| c.is_ascii_uppercase()) && !(swift && SWIFT_KEYWORDS.contains(&w))
    };
    while i < tokens.len() {
        match tokens[i] {
            Token::Punct('{') => depth += 1,
            Token::Punct('}') => depth = depth.saturating_sub(1),
            Token::Word(word, false) if DECLARES.contains(&word) => {
                // `class func`, `class var` and `companion object {` declare no type.
                if let Some(Token::Word(name, false)) = tokens.get(i + 1)
                    && is_type(name)
                {
                    if depth == 0 {
                        names.top.insert(name.to_string());
                    } else {
                        names.nested.insert(name.to_string());
                    }
                    i += 2;
                    i = generics(&tokens, i, &mut names, &is_type);
                    continue;
                }
            }
            Token::Word("fun" | "func", false) => {
                i = generics(&tokens, i + 1, &mut names, &is_type);
                if let Some(Token::Word(_, _)) = tokens.get(i) {
                    // Swift puts the parameters after the function name.
                    if swift {
                        i = generics(&tokens, i + 1, &mut names, &is_type);
                    }
                }
                continue;
            }
            Token::Word(word, false) if is_type(word) => {
                names.refs.insert(word.to_string());
            }
            _ => {}
        }
        i += 1;
    }
    names
}

/// Read a generic parameter list at `i`, if there is one. The first word of
/// each parameter is declared; bounds are references.
fn generics(
    tokens: &[Token<'_>],
    mut i: usize,
    names: &mut Names,
    is_type: &dyn Fn(&str) -> bool,
) -> usize {
    if tokens.get(i) != Some(&Token::Punct('<')) {
        return i;
    }
    i += 1;
    let mut level = 1;
    let mut first = true;
    while i < tokens.len() && level > 0 {
        match tokens[i] {
            Token::Punct('<') => level += 1,
            Token::Punct('>') => level -= 1,
            Token::Punct(',') if level == 1 => first = true,
            Token::Word("in" | "out" | "reified", false) if first => {}
            Token::Word(word, _) if first && level == 1 => {
                names.nested.insert(word.to_string());
                first = false;
            }
            Token::Word(word, false) if is_type(word) => {
                names.refs.insert(word.to_string());
            }
            _ => {}
        }
        i += 1;
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    #[test]
    fn reads_swift_declarations_and_references() {
        let names = scan(
            r#"import Foundation
#if canImport(SwiftUI)
@MainActor
public final class SearchQueries {
    // Comment with Note
    public protocol Store {
        associatedtype WhitKey
        func observe(key: WhitKey) -> Search
    }
    class func make<T: Hashable>(_ value: T) -> Swift.Result<T, Error> { "Text \(Note)" }
}
private final class SearchDriverWake: SearchWake {}
extension SearchStore: SearchQueries.Store {}
"#,
            true,
        );
        assert_eq!(names.top, set(&["SearchDriverWake", "SearchQueries"]));
        assert_eq!(names.nested, set(&["Store", "T", "WhitKey"]));
        assert_eq!(
            names.refs,
            set(&[
                "Error",
                "Hashable",
                "MainActor",
                "Search",
                "SearchQueries",
                "SearchStore",
                "SearchWake",
                "Swift",
                "T",
                "WhitKey",
            ])
        );
    }

    #[test]
    fn reads_kotlin_declarations_and_references() {
        let names = scan(
            r#"package uniffi.demo

import whit.query.*
/** Docs with Note */
class KQueries<K, V, E> internal constructor(open: (K) -> uniffi.demo.K) {
    companion object Key : kotlin.coroutines.CoroutineContext.Key<KQueries<*, *, *>>
}
fun <T> withSpan(name: String, work: suspend CoroutineScope.() -> T): T = TODO("Flow")
fun <out K, V, E> KQueries<K, V, E>.rememberQuery() = 'K'
"#,
            false,
        );
        assert_eq!(names.top, set(&["KQueries"]));
        assert_eq!(names.nested, set(&["E", "K", "Key", "T", "V"]));
        assert_eq!(
            names.refs,
            set(&[
                "CoroutineScope",
                "E",
                "K",
                "KQueries",
                "String",
                "T",
                "TODO",
                "V"
            ])
        );
    }
}
