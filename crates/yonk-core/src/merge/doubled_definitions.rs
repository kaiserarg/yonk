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
//! The same happens when the sides rename two different definitions to one
//! name, and then every path can give the clean text ([`renamed_together`]).
//!
//! It can only refuse a clean result, never make one. A result that doesn't
//! parse is not judged.

use crate::checks::{check_parsed, FindingKind};
use crate::entity::{Entity, EntityKind};
use crate::matching::{Change, EntityChange, Sources};
use crate::parse::{parse_entities, Parsed};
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

/// Whether ours renamed one definition and theirs another one to the same name
/// in the same scope, and the clean text `merged` has both where the language
/// allows only one.
///
/// Members of TypeScript, JavaScript, Java, C# and Rust are left to the
/// `doubled_members_*` rules, which know static members and overloads.
/// Elsewhere the `duplicate-definition` check decides, apart from repeats it
/// reports and the language allows. Python's are counted here: the check
/// doesn't know a property's accessors, or a class that one side renamed too.
pub(super) fn renamed_together(
    lang: Language,
    src: Sources,
    parses: [&Parsed; 3],
    changes: &[EntityChange],
    merged: &str,
) -> bool {
    let [_, ours, theirs] = parses.map(|p| p.entities.as_slice());
    let judged = |e: &Entity| match e.kind {
        EntityKind::Function | EntityKind::Class | EntityKind::Type => true,
        EntityKind::Method => matches!(lang, Language::Python | Language::Go),
        _ => false,
    };
    let named = |change: &Change, side, i| renamed_entity(change, side, i).filter(|e| judged(e));
    let by_ours: Vec<_> = (changes.iter())
        .filter_map(|c| Some((c.base?, named(&c.ours.change, ours, c.ours.index)?)))
        .collect();
    let by_theirs: Vec<_> = (changes.iter())
        .filter_map(|c| Some((c.base?, named(&c.theirs.change, theirs, c.theirs.index)?)))
        .collect();
    // One scope: the same name, or the two sides' names of one container.
    let one_scope = |o: &str, t: &str| {
        o == t
            || changes.iter().any(|c| {
                let name = |side: &[Entity], i: Option<usize>| {
                    Some(super::family(&side.get(i?)?.name).to_owned())
                };
                c.base.is_some()
                    && name(ours, c.ours.index).as_deref() == Some(o)
                    && name(theirs, c.theirs.index).as_deref() == Some(t)
            })
    };
    let pairs: Vec<(&Entity, &Entity)> = by_ours
        .iter()
        .flat_map(|&(was, o)| by_theirs.iter().map(move |&(other, t)| (was, o, other, t)))
        .filter(|&(was, o, other, t)| {
            let ((o_scope, o_name), (t_scope, t_name)) = (split(o), split(t));
            was != other
                && o_name == t_name
                && !lang.may_repeat(o_name)
                && one_scope(o_scope, t_scope)
        })
        .map(|(_, o, _, t)| (o, t))
        .collect();
    if pairs.is_empty() {
        return false;
    }
    if lang == Language::Python {
        let Ok(result) = parse_entities(lang, merged) else {
            return false;
        };
        return pairs.iter().any(|(o, t)| {
            let role = |text: &str, e: &Entity| text.get(e.span.clone()).and_then(python_role);
            let Some(wanted) = role(src.ours, o) else {
                return false;
            };
            // Of any kind: a function replaces a class of its name.
            let times = |text: &str, all: &[Entity], names: [&Entity; 2]| {
                let names = names.map(|e| super::family(&e.name));
                all.iter()
                    .filter(|e| judged(e) && names.contains(&super::family(&e.name)))
                    .filter(|e| role(text, e) == Some(wanted))
                    .count()
            };
            role(src.theirs, t) == Some(wanted)
                && times(merged, &result, [o, t])
                    > times(src.ours, ours, [o, o]).max(times(src.theirs, theirs, [t, t]))
        });
    }
    let findings = check_parsed(
        lang,
        [src.base, src.ours, src.theirs, merged],
        [Some(parses[0]), Some(parses[1]), Some(parses[2]), None],
    );
    pairs.iter().any(|(o, t)| {
        let texts = (src.ours.get(o.span.clone()), src.theirs.get(t.span.clone()));
        let (Some(ours), Some(theirs)) = texts else {
            return false;
        };
        let (_, name) = split(o);
        // Some of the checks leave out the namespace.
        let reported = findings.iter().any(|f| {
            let symbol = f.symbol.rsplit(['.', '/']).next();
            f.kind == FindingKind::DuplicateDefinition && symbol == Some(name)
        });
        reported && !may_stand_together(lang, name, ours, theirs)
    })
}

/// The entity `i` of `side`, if that side renamed it.
fn renamed_entity<'e>(change: &Change, side: &'e [Entity], i: Option<usize>) -> Option<&'e Entity> {
    matches!(change, Change::Renamed { .. })
        .then(|| side.get(i?))
        .flatten()
}

/// An entity's scope and its name in it.
fn split(e: &Entity) -> (&str, &str) {
    let name = super::family(&e.name);
    name.rsplit_once(['.', '/']).unwrap_or(("", name))
}

/// Whether two top-level definitions of one `name`, the texts `a` and `b`, are
/// a repeat the language allows though the check reports it: Rust's `impl`
/// blocks and `#[cfg]` variants, and in TypeScript overload signatures and declarations that merge
/// or that are a type and a value.
fn may_stand_together(lang: Language, name: &str, a: &str, b: &str) -> bool {
    if lang.name() == "rust" {
        return [a, b].iter().any(|text| {
            let mut lines = text.lines().map(str::trim_start);
            let code = lines
                .find(|l| l.starts_with("#[cfg") || !(l.is_empty() || l.starts_with(['#', '/'])));
            code.is_some_and(|l| {
                let l = l.strip_prefix("unsafe ").unwrap_or(l);
                l.starts_with("#[cfg") || l.starts_with("impl ") || l.starts_with("impl<")
            })
        });
    }
    if !matches!(lang, Language::TypeScript | Language::Tsx) {
        return false;
    }
    let (Some(x), Some(y)) = (declared_as(name, a), declared_as(name, b)) else {
        return false;
    };
    match [x, y] {
        ["function", "function"] => signature_only(a) || signature_only(b),
        ["namespace", other] | [other, "namespace"] => other != "const",
        ["interface", other] | [other, "interface"] => !matches!(other, "type" | "enum"),
        ["type", "function"] | ["function", "type"] => true,
        _ => false,
    }
}

/// The word that declares `name` in a TypeScript definition (`class`).
fn declared_as<'a>(name: &str, text: &'a str) -> Option<&'a str> {
    text.lines().find_map(|line| {
        let words: Vec<&str> = line
            .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '$')
            .filter(|w| !w.is_empty())
            .collect();
        words
            .windows(2)
            .find(|w| w[1] == name && DECLARES.contains(&w[0]))
            .map(|w| w[0])
    })
}

/// The words that declare a TypeScript definition, before its name.
const DECLARES: [&str; 7] = [
    "class",
    "const",
    "enum",
    "function",
    "interface",
    "namespace",
    "type",
];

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
