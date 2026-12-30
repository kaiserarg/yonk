//! A class, function or method that both sides added, and that a line merge
//! of the whole file then holds more often than either side does (bead
//! yonk-cw5k9): each side added its own version of the same helper at another
//! place, and git keeps both.
//!
//! ```python
//! class Client:
//!     def read_back(self): ...  # ours
//!     def send(self): ...
//!     def read_back(self): ...  # theirs
//! ```
//!
//! Python silently keeps the last one, and the other side's callers get it;
//! TypeScript, JavaScript and Go refuse the file. Only Python, TypeScript,
//! JavaScript and Go are judged: other languages repeat names on purpose
//! (overloads, `#[cfg]`).
//!
//! Not counted, as they share a name on purpose: Python `@overload`
//! declarations and `@x.register` implementations, a definition named `_`,
//! TypeScript overload signatures (no body) and names the language lets a
//! file repeat (Go's `init`). A property's getter, setter and deleter are
//! counted apart.
//!
//! It can only refuse a clean result, never make one. A result that doesn't
//! parse is not judged.

use crate::entity::{Entity, EntityKind};
use crate::parse::parse_entities;
use crate::Language;
use std::collections::HashMap;

/// A definition's kind, scoped name and, for a property, which accessor.
type Key<'a> = (EntityKind, &'a str, &'a str);

/// Whether the clean line merge `merged` defines something both sides added
/// more often than `ours` and `theirs` do. `texts` and `entities` are those of
/// `[base, ours, theirs]`.
pub(super) fn doubled(
    lang: Language,
    texts: [&str; 3],
    entities: [&[Entity]; 3],
    merged: &str,
) -> bool {
    if !matches!(
        lang,
        Language::Python
            | Language::TypeScript
            | Language::Tsx
            | Language::JavaScript
            | Language::Go
    ) {
        return false;
    }
    let Ok(result) = parse_entities(lang, merged) else {
        return false;
    };
    let found = count(lang, merged, &result);
    // The inputs are counted only when there is a repeat to explain.
    if found.values().all(|&n| n < 2) {
        return false;
    }
    let [b, o, t] = [0, 1, 2].map(|i| count(lang, texts[i], entities[i]));
    let of = |m: &HashMap<Key, usize>, key: &Key| m.get(key).copied().unwrap_or(0);
    found.iter().any(|(key, &n)| {
        let (b, o, t) = (of(&b, key), of(&o, key), of(&t, key));
        o > b && t > b && n > o.max(t)
    })
}

/// How often `text` has each definition of `entities` that may not repeat.
fn count<'a>(lang: Language, text: &str, entities: &'a [Entity]) -> HashMap<Key<'a>, usize> {
    let mut counts = HashMap::new();
    for e in entities {
        if !matches!(
            e.kind,
            EntityKind::Function | EntityKind::Method | EntityKind::Class
        ) {
            continue;
        }
        let name = super::family(&e.name);
        let simple = name.rsplit(['.', '/']).next().unwrap_or(name);
        if simple == "_" || lang.may_repeat(simple) {
            continue;
        }
        let Some(source) = text.get(e.span.clone()) else {
            continue;
        };
        let role = match lang {
            Language::Python => match python_role(source) {
                Some(role) => role,
                None => continue,
            },
            Language::Go => "",
            _ if signature_only(source) => continue,
            _ => "",
        };
        *counts.entry((e.kind, name, role)).or_insert(0) += 1;
    }
    counts
}

/// The accessor a Python definition is (`""` for none), or `None` if its
/// decorators let the name repeat.
fn python_role(source: &str) -> Option<&'static str> {
    let mut role = "";
    for line in source.lines().map(str::trim_start) {
        let head = ["def ", "async def ", "class "];
        if head.iter().any(|h| line.starts_with(h)) {
            break;
        }
        let Some(decorator) = line.strip_prefix('@') else {
            continue;
        };
        let path = decorator.split(['(', '#', ' ']).next().unwrap_or_default();
        match path.rsplit('.').next().unwrap_or_default() {
            "overload" | "register" => return None,
            "setter" => role = "setter",
            "deleter" => role = "deleter",
            "getter" => role = "getter",
            _ => {}
        }
    }
    Some(role)
}

/// Whether a TypeScript definition has no body, as an overload signature.
fn signature_only(source: &str) -> bool {
    let text = source.trim_end().trim_end_matches(';').trim_end();
    !text.ends_with('}') && !text.contains("=>")
}
