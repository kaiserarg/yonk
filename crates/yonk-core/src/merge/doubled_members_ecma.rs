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
//! One name can be spelled in several ways (bead yonk-cw5k9.83), so members
//! are compared both as they are written and by the name they stand for:
//! `'a\x62'`, `\u0061b` and `ab` are one name, and so are `0x1`, `1.0` and `1`.
//! A name whose value isn't surely known is compared only as source: one
//! computed from anything but a string or a number (a template literal too), a
//! legacy octal (`'\1'`, `017`), a string with a lone surrogate, a bigint, and
//! a number above 2^53 - 1 or, except for 0, below 1e-6.
//!
//! `[KEY]` also stands for a name when the same text has one top-level
//! `const KEY` holding a string or a number, and binds `KEY` nowhere else
//! (bead yonk-cw5k9.84). This reading only adds refusals: the check runs
//! without it first.
//!
//! It can only refuse a clean result, never make one. Text that doesn't parse
//! is not judged.

use crate::parse::{named_children, parse_with_tree};
use crate::Language;
use std::borrow::Cow;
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
    /// Compared as source: `[a.b]`, and in [`Reading::Source`] also `'\x6e'`
    /// and `0x1`.
    Raw,
}

/// How a name was read. The two are counted apart: if `0x1` were simply read
/// as `1`, a `0x1` and a `1` in the inputs would explain a second `1`.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Reading {
    /// As it is written.
    Source,
    /// The name it stands for, if that is known.
    Value,
}

/// A member: how its name was read, whether it is static, and its name.
type Key<'a> = (Reading, bool, Sort, Cow<'a, str>);

/// The names that constants of a text stand for, by the constant's name.
type Constants<'a> = HashMap<&'a str, (Sort, Cow<'a, str>)>;

/// How many lists repeat each member.
type Repeats = HashMap<Key<'static>, usize>;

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
    more_repeats(lang, texts, merged, false)
        || (merged.contains("const") && more_repeats(lang, texts, merged, true))
}

/// [`doubled`], with or without reading `[KEY]` as what a constant holds.
fn more_repeats(lang: Language, texts: [&str; 3], merged: &str, constants: bool) -> bool {
    let repeats = |text| repeats(lang, text, constants);
    // The inputs are parsed only when there is a repeat to explain.
    let Some(found) = repeats(merged).filter(|f| !f.is_empty()) else {
        return false;
    };
    let [Some(base), Some(ours), Some(theirs)] = texts.map(repeats) else {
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
fn repeats(lang: Language, text: &str, constants: bool) -> Option<Repeats> {
    // A unit can start with the end of the block above it.
    let text = text.trim_start_matches(|c: char| c.is_whitespace() || "})];,".contains(c));
    WRAPS.iter().find_map(|(before, after)| {
        let wrapped = [before, text, after].concat();
        let parsed = parse_with_tree(lang, &wrapped).ok()?;
        let mut out = HashMap::new();
        let root = parsed.tree.root_node();
        let constants = if constants {
            constants_of(root, &wrapped)
        } else {
            HashMap::new()
        };
        let mut work = vec![root];
        while let Some(node) = work.pop() {
            let children = named_children(node);
            if matches!(
                node.kind(),
                "interface_body" | "object_type" | "enum_body" | "class_body"
            ) {
                for (reading, is_static, sort, name) in repeated(&children, &wrapped, &constants) {
                    let name = Cow::Owned(name.into_owned());
                    *out.entry((reading, is_static, sort, name)).or_insert(0) += 1;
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

/// The names that `members`, those of one list, define more than once, in
/// either reading. A nested list is one of its own.
fn repeated<'a>(members: &[Node], src: &'a str, constants: &Constants<'a>) -> Vec<Key<'a>> {
    let mut by_key: HashMap<Key, Defined> = HashMap::new();
    for &node in members {
        let Some((source, value, role)) = member(node, src, constants) else {
            continue;
        };
        for key in [Some(source), value].into_iter().flatten() {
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
    }
    by_key.retain(|_, defined| defined.is_repeat());
    by_key.into_keys().collect()
}

/// The name a member defines, as source and by value if that is known, and what
/// for. `None` for a node that has no name: a comment, a decorator, a static
/// block, an index signature.
fn member<'a>(
    node: Node,
    src: &'a str,
    constants: &Constants<'a>,
) -> Option<(Key<'a>, Option<Key<'a>>, Role)> {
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
    // A class can't have both a static and an instance `#n`.
    let key = |reading, sort, name| (reading, is_static && sort != Sort::Private, sort, name);
    let (sort, text) = member_name(name, src)?;
    let source = key(Reading::Source, sort, Cow::Borrowed(text));
    let value = value_name(name, src)
        .or_else(|| constant_name(name, src, constants))
        .map(|(sort, name)| key(Reading::Value, sort, name));
    Some((source, value, role))
}

/// The name `[KEY]` stands for, if `KEY` is one of `constants`.
fn constant_name<'a>(
    name: Node,
    src: &'a str,
    constants: &Constants<'a>,
) -> Option<(Sort, Cow<'a, str>)> {
    if name.kind() != "computed_property_name" {
        return None;
    }
    match named_children(name).as_slice() {
        [key] if key.kind() == "identifier" => constants.get(src.get(key.byte_range())?).cloned(),
        _ => None,
    }
}

/// The top-level `const`s that hold a string or a number (`as const` or not)
/// and whose name `root` binds nowhere else: not in another declaration, an
/// import, a parameter or a pattern.
fn constants_of<'a>(root: Node, src: &'a str) -> Constants<'a> {
    let mut out = HashMap::new();
    // Where each of them is declared.
    let mut declared = HashSet::new();
    for statement in named_children(root) {
        let statement = match statement.kind() {
            "export_statement" => statement.child_by_field_name("declaration"),
            _ => Some(statement),
        };
        let Some(statement) = statement.filter(|s| {
            s.kind() == "lexical_declaration" && s.child(0).is_some_and(|c| c.kind() == "const")
        }) else {
            continue;
        };
        for declarator in named_children(statement) {
            // With a type, the constant may not be the literal's.
            if declarator.child_by_field_name("type").is_some() {
                continue;
            }
            let (Some(name), Some(mut value)) = (
                declarator.child_by_field_name("name"),
                declarator.child_by_field_name("value"),
            ) else {
                continue;
            };
            let as_const = value.kind() == "as_expression"
                && value
                    .child(value.child_count().saturating_sub(1) as _)
                    .is_some_and(|c| c.kind() == "const");
            if as_const {
                value = value.named_child(0).unwrap_or(value);
            }
            if name.kind() != "identifier" || !matches!(value.kind(), "string" | "number") {
                continue;
            }
            if let (Some(text), Some(holds)) = (src.get(name.byte_range()), value_name(value, src))
            {
                out.insert(text, holds);
                declared.insert(name.id());
            }
        }
    }
    if out.is_empty() {
        return out;
    }
    let mut work = vec![root];
    while let Some(node) = work.pop() {
        work.extend(named_children(node));
        if declared.contains(&node.id()) || !may_bind(node) {
            continue;
        }
        if let Some(name) = src.get(node.byte_range()).and_then(unescape) {
            out.remove(name.as_ref());
        }
    }
    out
}

/// Whether `node` is a name that may be bound where it stands: any but one in
/// a place known to only use it. A type of the same name is no binding.
fn may_bind(node: Node) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    let is = |field| parent.child_by_field_name(field) == Some(node);
    match node.kind() {
        "shorthand_property_identifier_pattern" => true,
        // The name of a class is one of these.
        "type_identifier" => matches!(
            parent.kind(),
            "class_declaration" | "abstract_class_declaration" | "class"
        ),
        "identifier" => match parent.kind() {
            "computed_property_name"
            | "arguments"
            | "array"
            | "spread_element"
            | "binary_expression"
            | "unary_expression"
            | "ternary_expression"
            | "parenthesized_expression"
            | "template_substitution"
            | "subscript_expression"
            | "member_expression"
            | "as_expression"
            | "satisfies_expression"
            | "non_null_expression"
            | "return_statement"
            | "expression_statement"
            | "type_query"
            | "type_assertion"
            | "throw_statement"
            | "yield_expression"
            | "await_expression"
            | "sequence_expression"
            // Its parts read: a declaration there is a node of its own.
            | "for_statement"
            | "export_specifier"
            | "export_statement"
            | "jsx_expression" => false,
            // The default value of a parameter, or what a field or an enum
            // member holds. The name each of them has is bound.
            "variable_declarator"
            | "pair"
            | "switch_case"
            | "required_parameter"
            | "optional_parameter"
            | "public_field_definition"
            | "field_definition"
            | "enum_assignment" => !is("value"),
            // `right` is the default value of a pattern, or what a `for` loops
            // over.
            "assignment_expression"
            | "augmented_assignment_expression"
            | "assignment_pattern"
            | "object_assignment_pattern"
            | "for_in_statement" => !is("right"),
            "arrow_function" => !is("body"),
            _ => true,
        },
        _ => false,
    }
}

/// The name in [`Reading::Source`].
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
/// not written the way JavaScript prints it: [`value_name`] reads those.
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

/// The name in [`Reading::Value`]: every spelling of one name gives the same.
/// `None` if it isn't surely known.
fn value_name<'a>(name: Node, src: &'a str) -> Option<(Sort, Cow<'a, str>)> {
    let text = src.get(name.byte_range())?;
    let value = match name.kind() {
        "property_identifier" => unescape(text),
        "private_property_identifier" => return Some((Sort::Private, unescape(text)?)),
        "string" => unescape(text.get(1..text.len().checked_sub(1)?)?),
        "number" => number_name(text),
        "computed_property_name" => match named_children(name).as_slice() {
            [key] if matches!(key.kind(), "string" | "number") => return value_name(*key, src),
            _ => None,
        },
        _ => None,
    };
    Some((Sort::Plain, value?))
}

/// `text`, the inside of a string or an identifier, with its escapes read.
/// `None` for an escape that is malformed or a legacy octal, and for a lone
/// surrogate.
fn unescape(text: &str) -> Option<Cow<'_, str>> {
    if !text.contains('\\') {
        return Some(Cow::Borrowed(text));
    }
    // UTF-16, as in JavaScript: two escapes can make one character.
    let mut units: Vec<u16> = Vec::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            units.extend_from_slice(c.encode_utf16(&mut [0; 2]));
            continue;
        }
        let code = match chars.next()? {
            'n' => 0xA,
            't' => 0x9,
            'r' => 0xD,
            'b' => 0x8,
            'v' => 0xB,
            'f' => 0xC,
            '0' if !chars.peek().is_some_and(char::is_ascii_digit) => 0,
            '0'..='9' => return None,
            // A line continuation stands for nothing.
            '\r' => {
                chars.next_if_eq(&'\n');
                continue;
            }
            '\n' | '\u{2028}' | '\u{2029}' => continue,
            'x' => hex(&mut chars, 2)?,
            'u' if chars.next_if_eq(&'{').is_some() => {
                let mut code = chars.next()?.to_digit(16)?;
                loop {
                    match chars.next()? {
                        '}' => break code,
                        digit => code = code * 16 + digit.to_digit(16)?,
                    }
                    if code > 0x10_FFFF {
                        return None;
                    }
                }
            }
            'u' => hex(&mut chars, 4)?,
            other => u32::from(other),
        };
        match u16::try_from(code) {
            // Can be half of a surrogate pair.
            Ok(unit) => units.push(unit),
            Err(_) => units.extend_from_slice(char::from_u32(code)?.encode_utf16(&mut [0; 2])),
        }
    }
    String::from_utf16(&units).ok().map(Cow::Owned)
}

/// The value of the next `len` characters, all hex digits.
fn hex(chars: &mut impl Iterator<Item = char>, len: usize) -> Option<u32> {
    (0..len).try_fold(0, |code, _| Some(code * 16 + chars.next()?.to_digit(16)?))
}

/// The name that the number `text` stands for: its value, as JavaScript prints
/// it. `None` where Rust might print another, for a legacy octal and for a
/// bigint.
fn number_name(text: &str) -> Option<Cow<'_, str>> {
    /// 2^53 - 1: every integer up to it has a float of its own.
    const MAX_SAFE: u64 = (1 << 53) - 1;
    let digits = text.replace('_', "");
    let radix = match digits.get(..2) {
        Some("0x" | "0X") => Some(16),
        Some("0o" | "0O") => Some(8),
        Some("0b" | "0B") => Some(2),
        _ => None,
    };
    if let Some(radix) = radix {
        let value = u64::from_str_radix(digits.get(2..)?, radix).ok()?;
        return (value <= MAX_SAFE).then(|| Cow::Owned(value.to_string()));
    }
    let legacy = text
        .strip_prefix('0')
        .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit() || c == '_'));
    if legacy {
        return None;
    }
    // A bigint doesn't parse: it ends in `n`.
    let value: f64 = digits.parse().ok()?;
    // JavaScript prints numbers outside this range with an exponent, or with
    // digits that need more care.
    (value == 0.0 || (1e-6..=MAX_SAFE as f64).contains(&value))
        .then(|| Cow::Owned(value.to_string()))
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
            // One name in two spellings.
            (r"'a\x62' = 1; ab = 2;", true),
            (r"'a\u0062' = 1; ab = 2;", true),
            (r"'a\u{62}' = 1; ab = 2;", true),
            (r"'\ab' = 1; ab = 2;", true),
            (r"['a\x62'] = 1; ab = 2;", true),
            (r"\u0061b = 1; ab = 2;", true),
            (r"#\u0061b = 1; #ab = 2;", true),
            (r"static #\u0061b = 1; #ab = 2;", true),
            (r"'\ud83d\ude00' = 1; '😀' = 2;", true),
            ("0x1 = 1; 1 = 2;", true),
            ("0o1 = 1; 1 = 2;", true),
            ("0b1 = 1; 1 = 2;", true),
            ("1.0 = 1; 1 = 2;", true),
            ("1_0 = 1; 10 = 2;", true),
            ("1e3 = 1; '1000' = 2;", true),
            (".5 = 1; '0.5' = 2;", true),
            ("[0x1] = 1; 1 = 2;", true),
            (r"'a\x62' = 1; ac = 2;", false),
            ("0x1 = 1; 2 = 2;", false),
            ("0x1 = 1; '0x1' = 2;", false),
            ("1.0 = 1; '1.0' = 2;", false),
            (r"'\x23n' = 1; #n = 2;", false),
            (r"static 'a\x62' = 1; ab = 2;", false),
            (r"[\u0061b] = 1; ab = 2;", false),
            (r"get 'a\x62'() { return 1 } set ab(v) {}", false),
        ] {
            let text = format!("class S {{ {members} }}");
            for lang in [TS, Language::Tsx, JS] {
                assert_eq!(alone(lang, &text), want, "{lang:?} {members}");
            }
        }
    }

    #[test]
    fn keys_that_constants_hold() {
        for (text, want) in [
            ("const K = 'n'; interface S { [K]: 1; n: 2 }", true),
            (
                "interface S { [K]: 1; n: 2 }\nexport const K = 'n' as const;",
                true,
            ),
            ("const J = 1, K = 'n'; class S { [K] = 1; n = 2 }", true),
            ("const K = 'n'; interface S { [K]: 1; m: 2 }", false),
            // A unit that doesn't hold the constant.
            ("interface S { [K]: 1; n: 2 }", false),
            // Compared as source.
            (
                "const A = { n: 'n' }; interface S { [A.n]: 1; n: 2 }",
                false,
            ),
            ("interface S { [Symbol.iterator]: 1; iterator: 2 }", false),
            (
                "const K = 'n'; namespace N { const K = 'm'; interface S { [K]: 1; n: 2 } }",
                false,
            ),
            (
                "const K = 'n'; function f({ a: K }) { interface S { [K]: 1; n: 2 } }",
                false,
            ),
            (
                "const K = 'n'; const [K] = a; interface S { [K]: 1; n: 2 }",
                false,
            ),
            (
                "const K = 'n'; enum K {} interface S { [K]: 1; n: 2 }",
                false,
            ),
            (
                r"const K = 'n'; function f(\u004b) {} interface S { [K]: 1; n: 2 }",
                false,
            ),
            (
                "const K = 'n' satisfies string; interface S { [K]: 1; n: 2 }",
                false,
            ),
        ] {
            assert_eq!(alone(TS, text), want, "{text}");
        }
    }

    #[test]
    fn overloads_and_signatures() {
        for (text, want) in [
            ("interface S { n(a: 1): 1; n(a: 2): 2 }", false),
            ("interface S { n(a: 1): 1; n(a: 1): 1 }", true),
            ("interface S { n(a: 1): 1; n: 2 }", true),
            (r"interface S { 'a\x62'(x: 1): 1; ab(x: 2): 2 }", false),
            (r"interface S { 'a\x62'(x: 1): 1; ab: 2 }", true),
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

    #[test]
    fn two_spellings_in_the_inputs_explain_no_third() {
        let once = "interface S { 0x1: 1 }";
        let pair = "interface S { 0x1: 1; 1: 2 }";
        for (texts, merged, want) in [
            ([pair, pair, pair], pair, false),
            ([once, pair, once], pair, false),
            ([once, once, pair], pair, false),
            ([once, once, once], pair, true),
            (
                [pair, pair, pair],
                "interface S { 0x1: 1; 1: 2; 0x1: 3 }",
                true,
            ),
            (
                [pair, pair, pair],
                "interface S { 0x1: 1; 1: 2; 1: 3 }",
                true,
            ),
        ] {
            assert_eq!(doubled(TS, texts, merged), want, "{texts:?} {merged}");
        }
    }

    #[test]
    fn escapes_are_read() {
        for (text, want) in [
            ("ab", Some("ab")),
            ("", Some("")),
            (r"\x61é", Some("aé")),
            (r"\u00e9\u{00000e9}", Some("éé")),
            (r"\u{1F600}", Some("😀")),
            (r"\ud83d\ude00", Some("😀")),
            (r"\n\t\r\b\v\f", Some("\n\t\r\u{8}\u{b}\u{c}")),
            (r#"\'\"\\\a\é\😀"#, Some("'\"\\aé😀")),
            (r"\0", Some("\0")),
            (r"\0a", Some("\0a")),
            ("a\\\nb", Some("ab")),
            ("a\\\r\nb", Some("ab")),
            ("a\\\rb", Some("ab")),
            ("a\\\u{2028}b\\\u{2029}", Some("ab")),
            (r"\1", None),
            (r"\8", None),
            (r"\08", None),
            (r"\ud800", None),
            (r"\ude00\ud83d", None),
            (r"\u{110000}", None),
            (r"\u{fffffffffffffffffff}", None),
            (r"\u{}", None),
            (r"\u{61", None),
            (r"\u006", None),
            (r"\x6", None),
            (r"\x6g", None),
            ("\\", None),
        ] {
            assert_eq!(unescape(text).as_deref(), want, "{text:?}");
        }
    }

    #[test]
    fn numbers_are_read() {
        for (text, want) in [
            ("0", Some("0")),
            ("0.0", Some("0")),
            ("1", Some("1")),
            ("1.", Some("1")),
            ("1.50", Some("1.5")),
            (".5", Some("0.5")),
            ("0.1", Some("0.1")),
            ("1e3", Some("1000")),
            ("1E+3", Some("1000")),
            ("1e-6", Some("0.000001")),
            ("1_000", Some("1000")),
            ("0xFf", Some("255")),
            ("0XF_F", Some("255")),
            ("0o17", Some("15")),
            ("0B11", Some("3")),
            ("9007199254740991", Some("9007199254740991")),
            ("0x1fffffffffffff", Some("9007199254740991")),
            ("9007199254740992", None),
            ("0x20000000000000", None),
            ("0xffffffffffffffffffffffffffffff", None),
            ("017", None),
            ("08", None),
            ("0_1", None),
            ("1n", None),
            ("0x1n", None),
            ("1e999", None),
            ("1e-7", None),
        ] {
            assert_eq!(number_name(text).as_deref(), want, "{text}");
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
