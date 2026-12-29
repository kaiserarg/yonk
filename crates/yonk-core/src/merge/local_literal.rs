//! A key that both sides added to one object literal inside a function, a
//! method or a class field, at different places (bead yonk-a1pyn), or to one
//! Python dict or the keyword arguments of one Python call (bead yonk-kzrpo),
//! or to one Go map or struct literal (bead yonk-7c8so), or to the attributes
//! of one JSX element (bead yonk-6eepw), or a field that both added to one Go
//! struct type (bead yonk-6l8tz), which is read as a literal whose keys are
//! its fields. The entries of a JavaScript `new Map([...])` are read the same
//! way, also at the top level (bead yonk-8n4tp), and so are the pairs of a Java
//! `Map.of(...)` and the entries of a `Map.ofEntries(...)` (bead yonk-hp5sc).
//!
//! ```ts
//! export function f() {
//!   return {
//!     n: "n1", // ours
//!     b: "b2",
//!     n: "n9", // theirs
//!   };
//! }
//! ```
//!
//! The line merge keeps both entries: JavaScript silently uses the last one,
//! TypeScript doesn't compile. Python also uses the last entry of a dict, and
//! can't load a file that repeats a keyword argument. Go doesn't compile
//! either repeat. A repeated JSX attribute behaves like a repeated object key.
//! Java's `Map.of` and `Map.ofEntries` throw when they run.
//!
//! `object_keys` compares the entries of top-level literals only, as those can
//! be matched by name. [`doubled`] matches no literals between versions: it looks at a clean result and asks whether more
//! of its literals repeat a key than the inputs explain, so two literals in
//! one function are never mixed up, and a repeat that base or a side already
//! has is left alone.
//!
//! It can only refuse a clean result, never make one. Text that doesn't parse
//! is not judged.
//!
//! A language needs [`Rules`]: a module like [`ecma`], [`jsx`], [`python`],
//! [`go`] or [`java`] and an arm in [`rules`].

use crate::parse::{named_children, parse_with_tree};
use crate::Language;
use std::collections::HashMap;
use tree_sitter::Node;

// Declared by path: next to this file, not in a directory of its own.
#[path = "local_literal_go.rs"]
mod go;
#[path = "local_literal_java.rs"]
mod java;
#[path = "local_literal_jsx.rs"]
mod jsx;
#[path = "local_literal_map.rs"]
mod map;
#[path = "local_literal_python.rs"]
mod python;

/// What an entry of a literal defines for its key.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Getter,
    Setter,
    Value,
}

/// A key: its sort, for a language where keys that read the same can differ
/// (Python's `1` and `"1"`), and its text.
type Key<'a> = (&'static str, &'a str);

/// The key an entry sets, and what it defines for it.
type Entry<'a> = (Key<'a>, Role);

/// How many literals repeat each key.
type Repeats = HashMap<(&'static str, String), usize>;

/// How to read the literals of one language.
struct Rules {
    /// What opens a literal: text with none of these is not parsed.
    open: &'static [char],
    /// Code to put before and after a unit so that it parses, tried in order:
    /// a unit may be a class member or only the opening of a block.
    wraps: &'static [(&'static str, &'static str)],
    /// The entries of a literal whose key is certain, or `None` for a node
    /// that is no literal.
    entries: for<'a> fn(Node, &'a str) -> Option<Vec<Entry<'a>>>,
}

/// The rules of [`jsx`], which delegate to [`ecma`] for all but elements. A
/// `new Map([...])` needs neither a brace nor an element.
const JSX: Rules = Rules {
    open: &['{', '<', '['],
    ..jsx::RULES
};

/// The rules for `lang`, if its literals are checked.
fn rules(lang: Language) -> Option<&'static Rules> {
    match lang {
        Language::TypeScript => Some(&ecma::RULES),
        // `.jsx` files are `JavaScript`; plain `.ts` has no JSX.
        Language::Tsx | Language::JavaScript => Some(&JSX),
        Language::Python => Some(&python::RULES),
        Language::Go => Some(&go::RULES),
        _ if lang.name() == "java" => Some(&java::RULES),
        _ => None,
    }
}

/// Whether the clean merge `merged` of `texts` (`[base, ours, theirs]`: one
/// unit or whole files) has a key twice in a literal where no input does.
pub(super) fn doubled(lang: Language, texts: [&str; 3], merged: &str) -> bool {
    let Some(rules) = rules(lang) else {
        return false;
    };
    if !merged.contains(rules.open) {
        return false;
    }
    // Every other call has a `(` too: save the parse.
    if lang.name() == "java" && !merged.contains("Map") {
        return false;
    }
    // The inputs are parsed only when there is a repeat to explain.
    let Some(found) = repeats(rules, lang, merged).filter(|f| !f.is_empty()) else {
        return false;
    };
    let [Some(base), Some(ours), Some(theirs)] = texts.map(|t| repeats(rules, lang, t)) else {
        return false;
    };
    let count = |m: &Repeats, key| m.get(key).copied().unwrap_or(0);
    found.iter().any(|(key, &n)| {
        n > (count(&ours, key) + count(&theirs, key)).saturating_sub(count(&base, key))
    })
}

/// For each key that a literal of `text` repeats, how many literals do.
/// `None` if `text` parses in none of the wraps.
fn repeats(rules: &Rules, lang: Language, text: &str) -> Option<Repeats> {
    // A unit can start with the end of the block above it.
    let text = text.trim_start_matches(|c: char| c.is_whitespace() || "})];,".contains(c));
    rules.wraps.iter().find_map(|(before, after)| {
        let wrapped = [before, text, after].concat();
        let parsed = parse_with_tree(lang, &wrapped).ok()?;
        let mut out = HashMap::new();
        let mut work = vec![parsed.tree.root_node()];
        while let Some(node) = work.pop() {
            for (sort, key) in (rules.entries)(node, &wrapped).map_or_else(Vec::new, repeated) {
                *out.entry((sort, key.to_owned())).or_insert(0) += 1;
            }
            work.extend(named_children(node));
        }
        Some(out)
    })
}

/// The keys that `entries`, those of one literal, set more than once. A
/// getter with its setter is one property.
fn repeated(entries: Vec<Entry<'_>>) -> Vec<Key<'_>> {
    let mut by_key: HashMap<Key, [usize; 3]> = HashMap::new();
    for (key, role) in entries {
        let [values, getters, setters] = by_key.entry(key).or_default();
        *match role {
            Role::Value => values,
            Role::Getter => getters,
            Role::Setter => setters,
        } += 1;
    }
    by_key.retain(|_, &mut [values, getters, setters]| {
        values > 1 || getters > 1 || setters > 1 || (values > 0 && getters + setters > 0)
    });
    by_key.into_keys().collect()
}

/// TypeScript and JavaScript object literals, and the entries of a
/// `new Map([...])` (bead yonk-8n4tp).
mod ecma {
    use super::{Entry, Role, Rules};
    use crate::parse::named_children;
    use tree_sitter::Node;

    pub(super) const RULES: Rules = Rules {
        open: &['{', '['],
        wraps: &[
            ("", ""),
            // A method or a field.
            ("class Y {\n", "\n}\n"),
            // A class header or an open block.
            ("", "\n}\n"),
            // The opening of a test suite.
            ("", "\n})\n"),
        ],
        entries,
    };

    /// Not of an `object_pattern`, which binds and may read a key twice.
    pub(super) fn entries<'a>(node: Node, src: &'a str) -> Option<Vec<Entry<'a>>> {
        if node.kind() != "object" {
            return super::map::entries(node, src);
        }
        Some(
            named_children(node)
                .into_iter()
                .filter_map(|e| Some((("", key(e, src)?), role(e))))
                .collect(),
        )
    }

    /// The key an entry sets, by the rules of `object_key` in
    /// `checks/dups_ecma.rs`: `None` for a spread, a computed or escaped key,
    /// a number not written the way JavaScript prints it, and `__proto__`,
    /// which may set the prototype instead.
    fn key<'a>(entry: Node, src: &'a str) -> Option<&'a str> {
        let key = match entry.kind() {
            "pair" => entry.child_by_field_name("key")?,
            "method_definition" => entry.child_by_field_name("name")?,
            "shorthand_property_identifier" => entry,
            _ => return None,
        };
        let text = src.get(key.byte_range())?;
        let name = match key.kind() {
            "property_identifier" | "shorthand_property_identifier" => text,
            "string" => text.get(1..text.len().checked_sub(1)?)?,
            "number"
                if text.len() <= 15
                    && text.bytes().all(|b| b.is_ascii_digit())
                    && (text == "0" || !text.starts_with('0')) =>
            {
                text
            }
            _ => return None,
        };
        (!name.is_empty() && !name.contains('\\') && name != "__proto__").then_some(name)
    }

    /// Whether an entry is a getter, a setter or neither. In a method called
    /// `get` that word is the name, not a keyword.
    fn role(entry: Node) -> Role {
        if entry.kind() != "method_definition" {
            return Role::Value;
        }
        let name = entry.child_by_field_name("name");
        let mut c = entry.walk();
        let found = entry
            .children(&mut c)
            .take_while(|&n| Some(n) != name)
            .find_map(|n| match n.kind() {
                "get" => Some(Role::Getter),
                "set" => Some(Role::Setter),
                _ => None,
            });
        found.unwrap_or(Role::Value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TS: Language = Language::TypeScript;

    /// `text` with `$` replaced by the entries of base, ours, theirs and the
    /// merge of both.
    fn filled(lang: Language, text: &str) -> bool {
        let [b, o, t, m] = ["b: 2", "n: 1, b: 2", "b: 2, n: 9", "n: 1, b: 2, n: 9"]
            .map(|entries| text.replace('$', entries));
        doubled(lang, [&b, &o, &t], &m)
    }

    #[test]
    fn units_parse_in_every_wrap() {
        for text in [
            "function f() { return { $ }; }\n",
            "}\n\nfunction f() { return { $ }; }\n",
            "  m() { return { $ }; }\n",
            "  private readonly m: T = { $ };\n",
            "  static m = { $ };\n",
            "  }\n\n  async m() { return { $ }; }\n",
            "@Component({ $ })\nclass C {\n",
            "describe('x', () => {\n  const a = { $ };\n",
        ] {
            assert!(filled(TS, text), "{text}");
        }
        for lang in [Language::Tsx, Language::JavaScript] {
            assert!(filled(lang, "const f = () => g({ $ });\n"), "{lang:?}");
        }
    }

    #[test]
    fn what_cannot_be_read_is_not_judged() {
        assert!(!filled(TS, "function f( { return { $ };"));
        assert!(!filled(TS, "const { $ } = x;"));
        let twice = "f({ n: 1, n: 9 });";
        assert!(!doubled(
            TS,
            ["f({ (", "f({ n: 1 });", "f({ n: 9 });"],
            twice
        ));
        let rust = Language::from_name("rust").expect("built in");
        assert!(!filled(rust, "const X: T = T { $ };\n"));
        assert!(!doubled(TS, ["", "", ""], ""));
    }

    #[test]
    fn keys_and_roles() {
        let cases = [
            ("n: 1, n: 2", true),
            ("n: 1, 'n': 2", true),
            ("\"n\": 1, n() {}", true),
            ("n, n: 1", true),
            ("get n() { return 1 }, n: 1", true),
            ("get n() { return 1 }, get n() { return 2 }", true),
            ("1: 1, '1': 2", true),
            ("get n() { return 1 }, set n(v) {}", false),
            ("get: 1, set: 2", false),
            ("[n]: 1, [n]: 2", false),
            ("...n, ...n", false),
            ("n: 1, m: { n: 2 }", false),
            ("__proto__: a, __proto__: b", false),
            ("0x1: 1, 0x1: 2", false),
        ];
        for (entries, want) in cases {
            let merged = format!("f({{ {entries} }});");
            assert_eq!(doubled(TS, ["f({});"; 3], &merged), want, "{entries}");
        }
    }

    #[test]
    fn repeats_of_the_inputs_are_explained() {
        let one = "f({ n: 1, n: 2 }); g({});";
        let two = "f({ n: 1, n: 2 }); g({ n: 1, n: 2 });";
        assert!(!doubled(TS, [one, one, one], one));
        assert!(!doubled(TS, ["f({}); g({});", one, "f({}); g({});"], one));
        assert!(doubled(TS, [one, one, one], two));
    }

    const ECMA: [Language; 3] = [TS, Language::Tsx, Language::JavaScript];

    /// No text here has a `{` or a `<`: a map must be read without them.
    #[test]
    fn map_keys() {
        let cases = [
            ("['n', 1], [\"n\", 2]", true),
            ("['', 1], ['', 2]", true),
            ("['__proto__', 1], ['__proto__', 2]", true),
            ("[1, 1], [1, 2]", true),
            ("[/* c */ 'n', 1], /* d */ ['n', 2]", true),
            ("['n'], ['n', 2]", true),
            ("[1, 1], ['1', 2]", false),
            ("['n', 1], ['p', 1]", false),
            ("[n, 1], [n, 2]", false),
            ("[`n`, 1], [`n`, 2]", false),
            ("[-1, 1], [-1, 2]", false),
            ("[, 'n'], [, 'n']", false),
            ("[], []", false),
            ("...['n', 1], ...['n', 2]", false),
        ];
        for lang in ECMA {
            for (entries, want) in cases {
                let merged = format!("new Map([{entries}]);");
                let got = doubled(lang, ["new Map([]);"; 3], &merged);
                assert_eq!(got, want, "{lang:?}: {entries}");
            }
            for none in ["new Map();", "new Map;", "new Map(x);"] {
                let merged = format!("{none} [];");
                assert!(!doubled(lang, [""; 3], &merged), "{lang:?}: {none}");
            }
        }
    }

    #[test]
    fn a_map_and_an_object_do_not_explain_each_other() {
        let none = "f({}); new Map([]);";
        let object = "f({ n: 1, n: 2 }); new Map([]);";
        let map = "f({}); new Map([['n', 1], ['n', 2]]);";
        for lang in ECMA {
            assert!(doubled(lang, [none, object, none], map), "{lang:?}");
            assert!(doubled(lang, [none, map, none], object), "{lang:?}");
            assert!(!doubled(lang, [none, map, none], map), "{lang:?}");
        }
    }
}
