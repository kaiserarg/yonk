//! A name that both sides added to one list of a Rust type, at different
//! places (bead yonk-5la1e).
//!
//! ```rust,ignore
//! struct T { // ours renamed it from S
//!     n: i32, // ours
//!     b: i32,
//!     n: String, // theirs
//! }
//! ```
//!
//! The lists are the fields of a `struct`, a `union` or a variant, the
//! variants of an `enum`, the items of a `trait` or an `impl`, and the fields
//! of a struct literal. The members of a top-level type are matched by name,
//! but when a side renames the type, the merge falls back to lines, which
//! keeps both; a list inside a function is always merged by lines. Rust
//! doesn't compile the result.
//!
//! Like `go_struct_fields`, [`doubled`] matches no lists between versions: it
//! asks whether more lists of a clean result repeat a name than the inputs
//! explain. It can only refuse a clean result, never make one, and text that
//! doesn't parse is not judged.
//!
//! Two members under different `#[cfg(...)]`s are no repeat, even if both can
//! be on at once. Not judged either: a literal in the arguments of a macro
//! call (`vec![S { .. }]`), which the grammar reads as loose tokens, and the
//! fields of a struct pattern.

use super::local_cases_rust;
use crate::parse::{named_children, parse_with_tree};
use crate::Language;
use std::collections::HashMap;
use tree_sitter::Node;

/// How many lists have each name more than once.
type Repeats = HashMap<String, usize>;

/// Tried after the wraps of `local_cases_rust`: a variant with fields is a
/// unit of its own.
const VARIANT: (&str, &str) = ("enum Y {\n", "\n}\n");

/// Whether the clean merge `merged` of `texts` (`[base, ours, theirs]`: one
/// unit or whole files) has a name twice in a list where no input does.
pub(super) fn doubled(lang: Language, texts: [&str; 3], merged: &str) -> bool {
    if lang.name() != "rust" || texts[1..].contains(&merged) || !may_have_list(merged) {
        return false;
    }
    // The inputs are parsed only when there is a repeat to explain.
    let Some(found) = repeats(lang, merged).filter(|f| !f.is_empty()) else {
        return false;
    };
    let [Some(base), Some(ours), Some(theirs)] = texts.map(|t| repeats(lang, t)) else {
        return false;
    };
    let count = |m: &Repeats, name| m.get(name).copied().unwrap_or(0);
    found.iter().any(|(name, &n)| {
        n > (count(&ours, name) + count(&theirs, name)).saturating_sub(count(&base, name))
    })
}

fn is_word(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}

/// Whether `text` may have one of the lists, without parsing it: most units
/// have none. When unsure, it may.
fn may_have_list(text: &str) -> bool {
    // The text around each whole word `word`.
    let around = |word: &'static str| {
        text.match_indices(word)
            .map(move |(at, _)| (&text[..at], &text[at + word.len()..]))
            .filter(|(before, after)| !before.ends_with(is_word) && !after.starts_with(is_word))
    };
    ["struct", "enum", "union", "trait"].iter().any(|word| {
        around(word).any(|(_, after)| after.starts_with(|c: char| c.is_whitespace() || c == '/'))
    }) || around("impl").any(|(before, _)| {
        // `impl Trait` in a type is no block.
        !before
            .trim_end_matches([' ', '\t'])
            .ends_with([':', '>', '&', '(', '<', ',', '=', '+'])
    }) || text.match_indices('{').any(|(at, _)| {
        text[..at]
            .trim_end()
            .ends_with(|c| is_word(c) || c == '>' || c == '/')
            && opens_fields(&text[at + 1..])
    })
}

/// Whether `text`, which follows a `{`, may start with a field of a literal
/// or a variant and not with a statement.
fn opens_fields(text: &str) -> bool {
    let mut text = text.trim_start();
    while text.starts_with("//") {
        let Some((_, rest)) = text.split_once('\n') else {
            return false;
        };
        text = rest.trim_start();
    }
    if text.starts_with("/*") || text.starts_with('#') {
        return true;
    }
    let name = text.strip_prefix("r#").unwrap_or(text);
    let rest = name.trim_start_matches(is_word);
    let next = rest.trim_start();
    rest.len() < name.len()
        && (next.starts_with([',', '/']) || next.starts_with(':') && !next.starts_with("::"))
}

/// For each name that a list of `text` repeats, how many lists do. `None` if
/// `text` parses in none of the wraps.
fn repeats(lang: Language, text: &str) -> Option<Repeats> {
    // A unit can start with the end of the block above it.
    let text = text.trim_start_matches(|c: char| c.is_whitespace() || "})];,".contains(c));
    let mut wraps = local_cases_rust::RULES.wraps.iter().chain([&VARIANT]);
    wraps.find_map(|(before, after)| {
        let wrapped = [before, text, after].concat();
        let parsed = parse_with_tree(lang, &wrapped).ok()?;
        let mut out = Repeats::new();
        let mut work = vec![parsed.tree.root_node()];
        while let Some(node) = work.pop() {
            for name in repeated(members(node, &wrapped)) {
                *out.entry(name).or_insert(0) += 1;
            }
            work.extend(named_children(node));
        }
        Some(out)
    })
}

/// The names that `members`, those of one list with their `cfg`s, has twice:
/// under one `cfg`, or once without any.
fn repeated(members: Vec<(String, String)>) -> Vec<String> {
    let mut cfgs: HashMap<String, Vec<String>> = HashMap::new();
    for (name, cfg) in members {
        cfgs.entry(name).or_default().push(cfg);
    }
    cfgs.retain(|_, all| {
        all.sort_unstable();
        // One without a `cfg` sorts first.
        all.len() > 1 && (all[0].is_empty() || all.windows(2).any(|two| two[0] == two[1]))
    });
    cfgs.into_keys().collect()
}

/// The names in the list `node`, each with its `cfg`s; none if `node` is no
/// list. A nested list is one of its own.
fn members(node: Node, src: &str) -> Vec<(String, String)> {
    let in_type = || {
        node.parent()
            .is_some_and(|p| matches!(p.kind(), "trait_item" | "impl_item"))
    };
    match node.kind() {
        "field_declaration_list" | "enum_variant_list" | "field_initializer_list" => {}
        // Not of a `mod` or an `extern` block.
        "declaration_list" if in_type() => {}
        _ => return Vec::new(),
    }
    let mut out = Vec::new();
    // An attribute stands before its member; in a literal it is inside.
    let mut cfgs = String::new();
    for child in named_children(node) {
        match child.kind() {
            "attribute_item" => cfgs.push_str(&cfg(child, src)),
            "line_comment" | "block_comment" => {}
            _ => {
                let mut cfgs = std::mem::take(&mut cfgs);
                if let Some(name) = member_name(child, src) {
                    for attribute in named_children(child) {
                        if attribute.kind() == "attribute_item" {
                            cfgs.push_str(&cfg(attribute, src));
                        }
                    }
                    out.push((name, cfgs));
                }
            }
        }
    }
    out
}

/// The name that the member `node` of a list takes; `None` for `_` and for
/// what takes none, like `..base`.
fn member_name(node: Node, src: &str) -> Option<String> {
    let (space, name) = match node.kind() {
        "field_declaration"
        | "enum_variant"
        | "function_item"
        | "function_signature_item"
        | "const_item" => ("", node.child_by_field_name("name")?),
        // A type and a function can share a name.
        "associated_type" | "type_item" => ("type ", node.child_by_field_name("name")?),
        "field_initializer" => ("", node.child_by_field_name("field")?),
        "shorthand_field_initializer" => (
            "",
            named_children(node)
                .into_iter()
                .find(|n| n.kind() == "identifier")?,
        ),
        _ => return None,
    };
    let name = src.get(name.byte_range())?;
    let name = name.strip_prefix("r#").unwrap_or(name);
    (name != "_").then(|| format!("{space}{name}"))
}

/// The attribute `node` without whitespace if it is a `#[cfg(...)]`, else
/// nothing: others, `cfg_attr` too, don't make another member.
fn cfg(node: Node, src: &str) -> String {
    let mut text = src.get(node.byte_range()).unwrap_or_default().to_owned();
    text.retain(|c| !c.is_whitespace());
    if !text.starts_with("#[cfg(") {
        text.clear();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rust() -> Language {
        Language::from_name("rust").expect("rust")
    }

    /// `text` with `$` replaced by the fields of base, ours, theirs and the
    /// merge of both.
    fn filled(lang: Language, text: &str) -> bool {
        let [b, o, t, m] = [
            "b: B,",
            "n: A,\nb: B,",
            "b: B,\nn: C,",
            "n: A,\nb: B,\nn: C,",
        ]
        .map(|fields| text.replace('$', fields));
        doubled(lang, [&b, &o, &t], &m)
    }

    #[test]
    fn units_parse_in_every_wrap() {
        for text in [
            "struct S {\n$\n}\n",
            "}\n\npub struct S<T> {\n$\n}\n",
            "fn f() {\n    struct S {\n$\n}\n    g();\n}\n",
            // The opening of an `impl` or a `mod`.
            "impl S {\n    const N: S = S {\n$\n};\n",
            "mod m {\n    struct S {\n$\n}\n",
            // The opening of a function, up to its first arm.
            "fn f(c: E) {\n    let v = S {\n$\n};\n    match c {\n",
            // One arm.
            "E::A => S {\n$\n},\n",
            // The last arm and the rest of its function, then of its `impl`.
            "E::A => 1,\n    };\n    S {\n$\n}\n}\n",
            "E::A => 1,\n        };\n        S {\n$\n}\n    }\n}\n",
            // A variant.
            "V {\n$\n},\n",
            "#[cfg(unix)]\nV {\n$\n},\n",
        ] {
            assert!(filled(rust(), text), "{text}");
            let crlf = text.replace('$', "$\n").replace('\n', "\r\n");
            assert!(filled(rust(), &crlf), "CRLF: {text}");
        }
    }

    #[test]
    fn what_cannot_be_read_is_not_judged() {
        assert!(!filled(rust(), "struct S {{\n$\n}\n"));
        assert!(!filled(rust(), "struct S ( {\n$\n"));
        let [one, two] = ["n: A", "n: A, n: C"].map(|f| format!("struct S {{ {f} }}"));
        assert!(doubled(rust(), ["", &one, &one], &two));
        for texts in [
            ["struct S (", &one, &one],
            [&one, "struct S (", &one],
            [&one, &one, "struct S ("],
        ] {
            assert!(!doubled(rust(), texts, &two), "{texts:?}");
        }
        assert!(!doubled(rust(), [""; 3], ""));
        // Loose tokens to the grammar.
        assert!(!filled(rust(), "fn f() { g(vec![S { $ }]); }"));
    }

    #[test]
    fn other_languages_are_not_judged() {
        for lang in Language::all().filter(|lang| lang.name() != "rust") {
            assert!(!filled(lang, "struct S {\n$\n}\n"), "{lang:?}");
        }
    }

    #[test]
    fn names_of_members() {
        let cases = [
            ("struct S { n: A, n: B }", true),
            ("struct S { pub n: A, b: B, pub(crate) n: A }", true),
            ("struct S { n: A, r#n: B }", true),
            ("struct S { n: A, N: A }", false),
            ("struct S { n: A } struct T { n: A }", false),
            ("struct S(A, A);", false),
            ("union U { n: A, n: B }", true),
            ("enum E { N, N(A) }", true),
            ("enum E { N, B, N { x: A } }", true),
            ("enum E { N = 1, N = 2 }", true),
            ("enum E { V { n: A, n: B } }", true),
            ("enum E { V { n: A }, W { n: B } }", false),
            ("enum E { N, M }", false),
            ("trait T { fn n(&self); fn n(&self, x: A); }", true),
            ("trait T { fn n(&self); fn n(&self) {} }", true),
            ("trait T { const N: A; const N: B; }", true),
            ("trait T { type N; type N: A; }", true),
            ("trait T { type N; const N: A; }", false),
            ("impl S { fn n() {} fn n(&self) {} }", true),
            ("impl T for S { type N = A; type N = B; }", true),
            ("impl S { fn n() {} } impl T for S { fn n() {} }", false),
            ("impl S { fn n() { fn n() {} } }", false),
            ("trait T { const _: A = 1; const _: A = 2; }", false),
            // Not lists of a type.
            ("mod m { fn n() {} fn n() {} }", false),
            ("extern \"C\" { fn n(); fn n(); }", false),
            ("fn f() { S { n: 1, n: 2 } }", true),
            ("fn f() { S { n, b, n } }", true),
            ("fn f() { S { n, n: 2 } }", true),
            ("fn f() { S { r#n: 1, n: 2 } }", true),
            ("fn f() { S { 0: 1, 0: 2 } }", true),
            ("fn f() { S { n: 1, ..n } }", false),
            ("fn f() { S { n: S { n: 1 } } }", false),
            ("fn f() { S { a: S { n: 1, n: 2 } } }", true),
            ("fn f() { let S { n: 1, n: 2 } = s; }", false),
        ];
        for (merged, want) in cases {
            assert_eq!(doubled(rust(), [""; 3], merged), want, "{merged}");
        }
    }

    #[test]
    fn members_under_a_cfg() {
        // (before one member, before the other, whether they are the same)
        let cases = [
            ("", "", true),
            ("#[cfg(unix)]", "#[cfg(windows)]", false),
            ("#[cfg(unix)]", "#[cfg( unix )]", true),
            ("#[cfg(unix)]", "", true),
            ("#[cfg(unix)]", "#[cfg(unix)] #[cfg(test)]", false),
            ("#[cfg(unix)] /* c */ #[doc = \"d\"]", "#[cfg(test)]", false),
            ("#[cfg(unix)] // c\n", "#[cfg(test)] /// d\n", false),
            ("#[allow(x)]", "#[allow(y)]", true),
            ("#[cfg_attr(unix, a)]", "#[cfg_attr(test, a)]", true),
        ];
        for (one, two, want) in cases {
            for (first, second) in [(one, two), (two, one)] {
                for merged in [
                    format!("struct S {{ {first} n: A, b: A, {second} n: B }}"),
                    format!("enum E {{ {first} N, B, {second} N(A) }}"),
                    format!("impl S {{ {first} fn n() {{}} {second} fn n() {{}} }}"),
                    format!("fn f() {{ S {{ {first} n: 1, b: 1, {second} n: 2 }} }}"),
                ] {
                    assert_eq!(doubled(rust(), [""; 3], &merged), want, "{merged}");
                }
            }
        }
        // Three, two of them the same.
        let three = "struct S { #[cfg(a)] n: A, #[cfg(b)] n: B, #[cfg(a)] n: C }";
        assert!(doubled(rust(), [""; 3], three));
    }

    #[test]
    fn repeats_of_the_inputs_are_explained() {
        let none = "struct S { n: A }\nstruct T { n: A }";
        let one = "struct S { n: A, n: A }\nstruct T { n: A }";
        let two = "struct S { n: A, n: A }\nstruct T { n: A, n: A }";
        for (texts, merged, want) in [
            ([none, none, none], none, false),
            ([none, none, none], one, true),
            ([one, one, one], one, false),
            ([none, one, none], one, false),
            ([none, none, one], one, false),
            ([none, one, one], two, false),
            ([one, one, one], two, true),
        ] {
            assert_eq!(
                doubled(rust(), texts, merged),
                want,
                "{texts:?} -> {merged}"
            );
        }
        // The same when the merge is neither side.
        let with = |text: &str, tail: &str| format!("{text}\n{tail}");
        assert!(!doubled(
            rust(),
            [one, &with(one, "fn f() {}"), &with(one, "fn g() {}")],
            &with(one, "fn f() {}\nfn g() {}"),
        ));
    }

    #[test]
    fn only_text_with_a_list_is_parsed() {
        for text in [
            "",
            "fn f(x: impl Fn()) { if x { g(); } }",
            "fn f() -> impl Fn() { g }",
            "fn f(x: &impl A, y: Box<impl B>) {}",
            "use a::{b, c};",
            "a.union(b)",
            "fn f() { let structure = enumerate(simple); }",
            "fn f() { if x { a::b(); } else { c } }",
            "fn f() { loop { // c\n g(); } }",
            "fn f() { match x { A => 1, B => 2 } }",
        ] {
            assert!(!may_have_list(text), "{text}");
        }
        for text in [
            "struct S { n: A }",
            "pub(crate) enum\nE { N }",
            "union U { n: A }",
            "unsafe trait T {}",
            "impl S {",
            "impl<T> S<T> {",
            "// note:\nimpl S {",
            "unsafe impl S {",
            "S { n: 1, m: 2 }",
            "S{n,m}",
            "S::<A> { n: 1 }",
            "S { 0: 1 }",
            "S { r#n: 1 }",
            "S /* c */ { n: 1 }",
            "S {\r\n  // c\r\n  // d\r\n  n: 1 }",
            "S { /* c */ n: 1 }",
            "S { n /* c */ : 1 }",
            "S { #[cfg(unix)] n: 1 }",
            "É { é: 1 }",
        ] {
            assert!(may_have_list(text), "{text}");
        }
    }
}
