//! A member that both sides added to one TypeScript or JavaScript type (an
//! `interface`, an object type, an `enum` or a class) at different places
//! (bead yonk-tax4b).
//!
//! ```ts
//! interface T { // ours renamed it from S
//!   n: number; // ours
//!   b: string;
//!   n: string; // theirs
//! }
//! ```
//!
//! The line merge keeps both: TypeScript refuses the type, and JavaScript
//! silently uses the last field of a class. The merge compares the members of
//! types it can match by name, so it misses a type that one side renamed or
//! one inside a function. Like `go_interface_methods`, [`doubled`] matches no
//! types between versions: it looks at a clean result and asks whether more of
//! its lists repeat a member than the inputs explain, so a repeat that base or
//! a side already has is left alone.
//!
//! Some members share a name on purpose: the overloads of a method, a getter
//! with its setter, and a static member with one of the instance.
//!
//! It can only refuse a clean result, never make one. Text that doesn't parse
//! is not judged.

use crate::parse::{named_children, parse_with_tree};
use crate::Language;
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

/// Code to put before and after a unit so that it parses, tried in order, as
/// for the object literals of `local_literal`.
const WRAPS: [(&str, &str); 4] = [
    ("", ""),
    // A method or a field.
    ("class Y {\n", "\n}\n"),
    // A class header or an open block.
    ("", "\n}\n"),
    // The opening of a test suite.
    ("", "\n})\n"),
];

/// How the name of a member is written: names of different sorts differ even
/// if they read the same.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Sort {
    /// `n`, `'n'` and `['n']`.
    Plain,
    /// `#n`.
    Private,
    /// Not evaluated, only compared as source: `[a.b]`, `'\x6e'`, `0x1`.
    Raw,
}

/// A member: whether it is static, and its name.
type Key<'a> = (bool, Sort, &'a str);

/// How many lists repeat each member.
type Repeats = HashMap<(bool, Sort, String), usize>;

/// What a member defines for its name.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    /// A field, a property or an enum member.
    Value,
    Getter,
    Setter,
    /// A method with a body.
    Body,
    /// A method without one: there may be several, the overloads.
    Signature,
}

/// Whether the clean merge `merged` of `texts` (`[base, ours, theirs]`: one
/// unit or whole files) has a member twice in a list where no input does.
pub(super) fn doubled(lang: Language, texts: [&str; 3], merged: &str) -> bool {
    #[cfg(test)]
    if super::stand_in("doubled_members_ecma", merged) {
        return true;
    }
    if !matches!(
        lang,
        Language::TypeScript | Language::Tsx | Language::JavaScript
    ) || !may_have_members(merged)
    {
        return false;
    }
    // The inputs are parsed only when there is a repeat to explain.
    let Some(found) = repeats(lang, merged).filter(|f| !f.is_empty()) else {
        return false;
    };
    let [Some(base), Some(ours), Some(theirs)] = texts.map(|t| repeats(lang, t)) else {
        return false;
    };
    let count = |m: &Repeats, key| m.get(key).copied().unwrap_or(0);
    found.iter().any(|(key, &n)| {
        n > (count(&ours, key) + count(&theirs, key)).saturating_sub(count(&base, key))
    })
}

/// Whether `text` seems to declare an interface, an enum, a class or an
/// object type: if not, it is not parsed.
fn may_have_members(text: &str) -> bool {
    let in_word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let starts_name = |s: &str| s.starts_with(|c: char| in_word(c) && !c.is_numeric());
    // What follows each `word`, without the space between.
    let after = |word: &'static str| {
        text.match_indices(word).filter_map(move |(at, _)| {
            let (before, rest) = text.split_at(at);
            let rest = rest.strip_prefix(word)?;
            let is_word = !before.ends_with(|c| in_word(c) || c == '.');
            (is_word && !rest.starts_with(in_word)).then(|| rest.trim_start())
        })
    };
    after("interface").any(starts_name)
        || after("enum").any(starts_name)
        || after("class").any(|rest| rest.starts_with('{') || starts_name(rest))
        || after("type").any(|rest| {
            starts_name(rest) && opens_type(rest.trim_start_matches(in_word).trim_start())
        })
}

/// Whether `rest`, what follows the name in `type S = {`, can hold an object
/// type: it opens a brace before a line ends the declaration.
fn opens_type(rest: &str) -> bool {
    rest.starts_with(['=', '<'])
        && rest
            .split_once('{')
            .is_some_and(|(before, _)| !before.lines().any(|line| line.trim_end().ends_with(';')))
}

/// For each member that a list of `text` repeats, how many lists do. `None`
/// if `text` parses in none of the wraps.
fn repeats(lang: Language, text: &str) -> Option<Repeats> {
    // A unit can start with the end of the block above it.
    let text = text.trim_start_matches(|c: char| c.is_whitespace() || "})];,".contains(c));
    WRAPS.iter().find_map(|(before, after)| {
        let wrapped = [before, text, after].concat();
        let parsed = parse_with_tree(lang, &wrapped).ok()?;
        let mut out = HashMap::new();
        let mut work = vec![parsed.tree.root_node()];
        while let Some(node) = work.pop() {
            let children = named_children(node);
            if matches!(
                node.kind(),
                "interface_body" | "object_type" | "enum_body" | "class_body"
            ) {
                for (is_static, sort, name) in repeated(&children, &wrapped) {
                    *out.entry((is_static, sort, name.to_owned())).or_insert(0) += 1;
                }
            }
            work.extend(children);
        }
        Some(out)
    })
}

/// What the members of one list define for one name.
#[derive(Default)]
struct Defined<'a> {
    values: usize,
    getters: usize,
    setters: usize,
    bodies: usize,
    signatures: HashSet<&'a str>,
    /// One signature is there twice: the same line, added by both sides.
    same_signature: bool,
}

impl Defined<'_> {
    fn is_repeat(&self) -> bool {
        let accessors = self.getters + self.setters;
        let methods = self.bodies + self.signatures.len();
        self.values > 1
            || self.getters > 1
            || self.setters > 1
            || self.bodies > 1
            || self.same_signature
            || (self.values > 0 && accessors + methods > 0)
            || (accessors > 0 && methods > 0)
    }
}

/// The names that `members`, those of one list, define more than once. A
/// nested list is one of its own.
fn repeated<'a>(members: &[Node], src: &'a str) -> Vec<Key<'a>> {
    let mut by_key: HashMap<Key, Defined> = HashMap::new();
    for &node in members {
        let Some((key, role)) = member(node, src) else {
            continue;
        };
        let defined = by_key.entry(key).or_default();
        match role {
            Role::Value => defined.values += 1,
            Role::Getter => defined.getters += 1,
            Role::Setter => defined.setters += 1,
            Role::Body => defined.bodies += 1,
            Role::Signature => {
                let text = src.get(node.byte_range()).unwrap_or_default();
                defined.same_signature |= !defined.signatures.insert(text);
            }
        }
    }
    by_key.retain(|_, defined| defined.is_repeat());
    by_key.into_keys().collect()
}

/// The name a member defines and what for, or `None` for a node that has no
/// name: a comment, a decorator, a static block, an index signature.
fn member<'a>(node: Node, src: &'a str) -> Option<(Key<'a>, Role)> {
    let (name, mut role) = match node.kind() {
        "property_signature" | "public_field_definition" | "enum_assignment" => {
            (node.child_by_field_name("name")?, Role::Value)
        }
        // A field in the JavaScript grammar.
        "field_definition" => (node.child_by_field_name("property")?, Role::Value),
        "method_definition" => (node.child_by_field_name("name")?, Role::Body),
        "method_signature" | "abstract_method_signature" => {
            (node.child_by_field_name("name")?, Role::Signature)
        }
        // An enum member without a value.
        "property_identifier" | "string" | "number" | "computed_property_name" => {
            (node, Role::Value)
        }
        _ => return None,
    };
    let mut is_static = false;
    let mut cursor = node.walk();
    // Only before the name: a method can be called `get`.
    for child in node.children(&mut cursor).take_while(|&n| n != name) {
        match child.kind() {
            "static" => is_static = true,
            "get" => role = Role::Getter,
            "set" => role = Role::Setter,
            // One token in the JavaScript grammar.
            "static get" => {
                is_static = true;
                role = Role::Getter;
            }
            _ => {}
        }
    }
    let (sort, name) = member_name(name, src)?;
    // A class can't have both a static and an instance `#n`.
    Some(((is_static && sort != Sort::Private, sort, name), role))
}

fn member_name<'a>(name: Node, src: &'a str) -> Option<(Sort, &'a str)> {
    let text = src.get(name.byte_range())?;
    let plain = match name.kind() {
        "property_identifier" => Some(text),
        "private_property_identifier" => return Some((Sort::Private, text)),
        "computed_property_name" => match named_children(name).as_slice() {
            [key] if matches!(key.kind(), "string" | "number") => literal(*key, src),
            _ => None,
        },
        _ => literal(name, src),
    };
    Some(plain.map_or((Sort::Raw, text), |name| (Sort::Plain, name)))
}

/// The name a string or a number stands for, unless it has an escape or is
/// not written the way JavaScript prints it.
fn literal<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    let text = src.get(node.byte_range())?;
    match node.kind() {
        "string" => text
            .get(1..text.len().checked_sub(1)?)
            .filter(|name| !name.contains('\\')),
        "number" => (text.len() <= 15
            && text.bytes().all(|b| b.is_ascii_digit())
            && (text == "0" || !text.starts_with('0')))
        .then_some(text),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::assert_asked;
    use super::*;

    const TS: Language = Language::TypeScript;
    const JS: Language = Language::JavaScript;

    /// Whether `text` is refused, with `$` replaced by the members of base,
    /// ours, theirs and the merge of both.
    fn filled(lang: Language, text: &str) -> bool {
        let [b, o, t, m] = [
            "b = 2;",
            "n = 1; b = 2;",
            "b = 2; n = 9;",
            "n = 1; b = 2; n = 9;",
        ]
        .map(|members| text.replace('$', members));
        doubled(lang, [&b, &o, &t], &m)
    }

    /// Whether a merge that adds `text` to nothing is refused.
    fn alone(lang: Language, text: &str) -> bool {
        doubled(lang, ["", "", ""], text)
    }

    #[test]
    fn units_parse_in_every_wrap() {
        for text in [
            "class S { $ }\n",
            "}\n\nexport class S { $ }\n",
            "const S = class { $ };\n",
            "abstract class S<T> extends U<T> { $ }\n",
            "function f() { class S { $ } }\n",
            "  m() { return class { $ }; }\n",
            "  private readonly m = class { $ };\n",
            "class C {\n  m = class { $ };\n",
            "describe('x', () => {\n  class S { $ }\n",
        ] {
            assert!(filled(TS, text), "{text}");
        }
        for lang in [Language::Tsx, JS] {
            assert!(filled(lang, "const f = () => class { $ };\n"), "{lang:?}");
        }
        assert!(!filled(Language::Go, "class S { $ }\n"));
    }

    #[test]
    fn every_list_is_read() {
        for text in [
            "interface S { n: number; b: 1; n: string }",
            "interface S { n: number\n b: 1\n n: string }",
            "type S = { n: number; b: 1; n: string };",
            "type S<T> = T & { n: number, b: 1, n: string };",
            "function f() { type S = { n: number; n: string }; }",
            "interface S { a: { n: number; n: string } }",
            "enum S { n = 1, b = 2, n = 2 }",
            "enum S { n, b, n }",
            "const enum S { n, b, 'n' = 2 }",
            "declare class S { n: number; n: string }",
        ] {
            assert!(alone(TS, text), "{text}");
            assert!(alone(Language::Tsx, text), "{text}");
        }
    }

    #[test]
    fn comments_and_crlf_are_read() {
        let base = "interface S {\n  b: 1;\n}\n";
        let ours = "interface S {\n  n: 1;\n  b: 1;\n}\n";
        let theirs = "interface S {\n  b: 1;\n  // é\n  n: 2;\n}\n";
        let merged = "interface S {\n  n: 1;\n  b: 1;\n  // é\n  n: 2;\n}\n";
        assert!(doubled(TS, [base, ours, theirs], merged));
        let [b, o, t, m] = [base, ours, theirs, merged].map(|s| s.replace('\n', "\r\n"));
        assert!(doubled(TS, [&b, &o, &t], &m));
    }

    #[test]
    fn members_of_a_class() {
        for (members, want) in [
            ("n = 1; n = 2;", true),
            ("n = 1; /* c */ 'n' = 2;", true),
            ("n = 1; \"n\" = 2;", true),
            ("n = 1; ['n'] = 2;", true),
            ("1 = 1; '1' = 2;", true),
            ("#n = 1; #n = 2;", true),
            ("static #n = 1; #n = 2;", true),
            ("static n = 1; static n = 2;", true),
            ("[a.b] = 1; [a.b] = 2;", true),
            ("0x1 = 1; 0x1 = 2;", true),
            ("n() {} n() {}", true),
            ("n = 1; n() {}", true),
            ("n = 1; get n() { return 1 }", true),
            ("get n() { return 1 } get n() { return 2 }", true),
            (
                "static get n() { return 1 } static get n() { return 2 }",
                true,
            ),
            ("set n(v) {} set n(w) {}", true),
            ("get n() { return 1 } n() {}", true),
            ("get n() { return 1 } set n(v) {}", false),
            ("static get n() { return 1 } static set n(v) {}", false),
            ("static get n() { return 1 } get n() { return 1 }", false),
            ("static n = 1; n = 2;", false),
            ("static n() {} n() {}", false),
            ("#n = 1; n = 2; '#n' = 3;", false),
            ("[a.b] = 1; [a.c] = 2;", false),
            ("[n] = 1; n = 2;", false),
            ("get() {} set() {}", false),
            ("get() {} get n() { return 1 }", false),
            ("static {} static {}", false),
            ("n = 1; m = class { n = 1 };", false),
        ] {
            let text = format!("class S {{ {members} }}");
            for lang in [TS, Language::Tsx, JS] {
                assert_eq!(alone(lang, &text), want, "{lang:?} {members}");
            }
        }
    }

    #[test]
    fn overloads_and_signatures() {
        for (text, want) in [
            ("interface S { n(a: 1): 1; n(a: 2): 2 }", false),
            ("interface S { n(a: 1): 1; n(a: 1): 1 }", true),
            ("interface S { n(a: 1): 1; n: 2 }", true),
            ("interface S { get n(): 1; set n(v: 1) }", false),
            ("interface S { get n(): 1; get n(): 2 }", true),
            ("interface S { get n(): 1; n(): 2 }", true),
            ("interface S { (a: 1): 1; (a: 1): 1 }", false),
            ("interface S { [k: string]: 1; [k: number]: 1 }", false),
            ("class S { n(a: 1): 1; n(a: 2): 2; n(a: any) {} }", false),
            ("class S { n(a: 1): 1; n(a: any) {} n(a: 2) {} }", true),
            (
                "class S { constructor(a: 1); constructor(a: 2); constructor(a: any) {} }",
                false,
            ),
            (
                "abstract class S { abstract n(a: 1): 1; abstract n(a: 2): 2 }",
                false,
            ),
            (
                "abstract class S { abstract n(): 1; abstract n(): 1 }",
                true,
            ),
        ] {
            assert_eq!(alone(TS, text), want, "{text}");
        }
    }

    #[test]
    fn what_is_no_repeat_is_left_alone() {
        for text in [
            "",
            "interface S {}",
            "interface S { n: 1; m: 2 }",
            "interface S { n: 1 }\ninterface T { n: 2 }",
            "interface S { n: { n: { n: 1 } } }",
            "type S = { n: 1 } | { n: 2 };",
            "enum S { n }\nenum T { n }",
            // Not parsed.
            "interface S { n: 1; n: 2; n: (",
            "class S { n = ; n = 2 }",
        ] {
            assert!(!alone(TS, text), "{text}");
        }
        // An input that can't be read explains nothing: no judgement.
        let twice = "enum S { n, n }";
        assert!(alone(TS, twice));
        assert!(!doubled(TS, ["", "enum S { n = (", ""], twice));
    }

    #[test]
    fn repeats_of_the_inputs_are_explained() {
        let once = "enum S { n }\n";
        let twice = "enum S { n, n }\n";
        let both = "enum S { n, n }\nenum T { n, n }\n";
        for (texts, merged, want) in [
            ([twice, twice, twice], twice, false),
            ([once, twice, once], twice, false),
            ([once, once, twice], twice, false),
            ([once, twice, twice], twice, false),
            ([once, once, once], twice, true),
            ([twice, twice, twice], both, true),
            ([once, twice, once], both, true),
        ] {
            assert_eq!(doubled(TS, texts, merged), want, "{texts:?} {merged}");
        }
    }

    /// Text that may have a list, and text that has none.
    const SIGNS: &[(&str, bool)] = &[
        ("interface S {}", true),
        ("export interface\n  $s {}", true),
        ("enum É {}", true),
        ("class S {}", true),
        ("x = class {}", true),
        ("x = class{}", true),
        ("type S = {", true),
        ("type S={", true),
        ("type S<T> = T & {", true),
        ("type S =\n  | { type: 'a' }", true),
        ("type A = string;\ntype type = { a: 1 };", true),
        ("", false),
        ("é interface", false),
        ("const interfaces = 1;", false),
        ("const subclass = f(a.class, { class: 'b' });", false),
        ("a.type = {};", false),
        ("import type X from 'x';\nf({});", false),
        ("import { type X } from 'x';", false),
        ("f({ type: 'a' });", false),
        ("type S = string;\nf({ a: 1 });", false),
        ("type S = A | B;", false),
    ];

    #[test]
    fn a_cheap_sign_comes_first() {
        for (text, want) in SIGNS {
            assert_eq!(may_have_members(text), *want, "{text}");
        }
    }

    #[test]
    fn text_without_a_list_is_not_parsed() {
        let parses = || crate::parse::CACHED_PARSES.with(|n| n.get());
        for (text, _) in SIGNS.iter().filter(|(_, parsed)| !parsed) {
            let before = parses();
            assert!(!doubled(TS, [text; 3], text));
            assert_eq!(parses(), before, "{text}");
        }
        // One parse, and none of the inputs, if there is no repeat.
        let before = parses();
        assert!(!doubled(TS, ["enum S {}"; 3], "enum S { n }"));
        assert_eq!(parses(), before + 1);
    }

    /// The merge asks this module about these: with members that share no
    /// name it is clean, unless the stand-in says no.
    #[test]
    fn it_is_asked_about_renamed_and_local_types() {
        let shell = |name: &str, first: &str, last: &str| {
            format!(
                "interface {name} {{\n{first}  alpha: string;\n  bravo: string;\n  \
                 delta: string;\n  gamma: string;\n{last}}}\n"
            )
        };
        let base = shell("Kind", "", "");
        let ours = shell("Renamed", "  twice1: string;\n", "");
        let theirs = shell("Kind", "", "  twice2: number;\n");
        let inside = |text: &str| format!("function f() {{\n{text}}}\n");
        for texts in [
            [base.clone(), ours.clone(), theirs.clone()],
            [
                inside(&base),
                inside(&ours.replace("Renamed", "Kind")),
                inside(&theirs),
            ],
        ] {
            let [b, o, t] = &texts;
            assert_asked("doubled_members_ecma", "twice", "f.ts", [b, o, t]);
        }
    }
}
