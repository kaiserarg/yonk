//! The `match` arms of Rust for `local_cases` (bead yonk-2nwwr). rustc only
//! warns about the arm that ends up second (`unreachable_patterns`).
//!
//! An arm is its pattern, its guard and its `#[cfg]`s, compared without
//! whitespace and comments: with another guard or `cfg` it is another arm.
//! Each alternative of `8 | 9` counts as an arm, so it repeats a `9`.
//!
//! Not compared: a `match` in the arguments of a macro call and the arms of
//! `macro_rules!`, which the grammar reads as loose tokens, and equal patterns
//! spelled differently (`9` and `0x9`, `Some(x)` and `Some(y)`).

use super::local_cases::Rules;
use crate::parse::named_children;
use tree_sitter::Node;

pub(super) const RULES: Rules = Rules {
    keyword: "match",
    // The parser splits a function whose arms are all `Path::Variant` into
    // its opening and one unit for each arm (`dispatch_arms`).
    wraps: &[
        ("", ""),
        // The opening of an `impl` or a `mod`.
        ("", "\n}\n"),
        // The opening of a function, up to its first arm.
        ("", "\n}\n}\n"),
        // One arm.
        ("fn y() { match x {\n", "\n} }\n"),
        // The last arm and the rest of its function.
        ("fn y() { match x {\n", ""),
        // The same for the last method of an `impl`.
        ("impl Y { fn y() { match x {\n", ""),
    ],
    cases,
};

/// Only the direct arms: a nested `match` is one of its own.
fn cases(node: Node, src: &str) -> Option<Vec<String>> {
    (node.kind() == "match_block").then(|| {
        named_children(node)
            .into_iter()
            .filter(|n| n.kind() == "match_arm")
            .filter_map(|n| keys(n, src))
            .flatten()
            .collect()
    })
}

/// One key for each alternative of the arm's pattern, none twice.
fn keys(arm: Node, src: &str) -> Option<Vec<String>> {
    let mut cfgs = String::new();
    for attribute in named_children(arm) {
        if attribute.kind() == "attribute_item" {
            let text = code(attribute, src)?;
            // `cfg_attr` too. Others, like `allow`, don't make another arm.
            if text.starts_with("# [ cfg") {
                cfgs.push_str(&text);
                cfgs.push(' ');
            }
        }
    }
    let pattern = arm.child_by_field_name("pattern")?;
    let guard = match pattern.child_by_field_name("condition") {
        Some(condition) => format!(" if {}", code(condition, src)?),
        None => String::new(),
    };
    let mut cursor = pattern.walk();
    // `_` is not a named node.
    let first = pattern.children(&mut cursor).find(|n| !is_comment(*n))?;
    let mut keys = Vec::new();
    let mut work = vec![first];
    while let Some(node) = work.pop() {
        if node.kind() == "or_pattern" {
            let mut cursor = node.walk();
            work.extend(
                node.children(&mut cursor)
                    .filter(|n| n.kind() != "|" && !is_comment(*n)),
            );
            continue;
        }
        let key = format!("{cfgs}{}{guard}", code(node, src)?);
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    Some(keys)
}

fn is_comment(node: Node) -> bool {
    matches!(node.kind(), "line_comment" | "block_comment")
}

/// The tokens of `node` joined with one space, without comments, like `code`
/// in `checks/cases_rust.rs`. A string or character literal is one token, so
/// the space in it counts.
fn code(node: Node, src: &str) -> Option<String> {
    let mut out = String::new();
    let mut push = |text: &str| {
        let text = text.trim();
        if !text.is_empty() {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(text);
        }
    };
    let mut end = node.start_byte();
    let mut stack = vec![node];
    while let Some(n) = stack.pop() {
        let literal = matches!(
            n.kind(),
            "string_literal" | "raw_string_literal" | "char_literal"
        );
        if !is_comment(n) && !literal && n.child_count() > 0 {
            let mut cursor = n.walk();
            let from = stack.len();
            stack.extend(n.children(&mut cursor));
            stack[from..].reverse();
            continue;
        }
        // Source no leaf covers: a token the grammar hides.
        push(src.get(end..n.start_byte())?);
        if !is_comment(n) {
            push(src.get(n.byte_range())?);
        }
        end = n.end_byte();
    }
    push(src.get(end..node.end_byte())?);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::super::local_cases::doubled;
    use crate::Language;

    fn rust() -> Language {
        Language::from_name("rust").expect("rust")
    }

    #[test]
    fn keys() {
        // (one arm, another, whether they are the same)
        let cases = [
            ("\"n\"", "\"n\"", true),
            ("'n'", "'n'", true),
            ("E::A", "E::A", true),
            ("E::A { .. }", "E::A{..}", true),
            ("Some(/* c */ 9)", "Some(9)", true),
            ("/* c */ 9", "9", true),
            ("_", "_", true),
            ("| 9", "9", true),
            ("8 | 9", "9", true),
            ("7 | 8 | 9", "10 | /* c */ 7", true),
            ("8 | 9 if p", "9 if p", true),
            ("9 if p", "9 if  p /* c */", true),
            ("9 if let Some(1) = p", "9 if let Some(1) = p", true),
            ("#[cfg(unix)] 9", "#[cfg( unix )]\n9", true),
            ("#[allow(x)] 9", "9", true),
            ("\"a b\"", "\"a  b\"", false),
            ("9", "\"9\"", false),
            ("9", "-9", false),
            ("9", "8", false),
            ("8 | 9", "10", false),
            ("Some(8)", "Some(9)", false),
            ("9 if p", "9 if q", false),
            ("9 if p", "9", false),
            ("8 | 9 if p", "9", false),
            ("#[cfg(unix)] 9", "#[cfg(windows)] 9", false),
            ("#[cfg(unix)] 9", "9", false),
            ("#[cfg_attr(unix, allow(x))] 9", "9", false),
            // One arm that repeats itself is no arm of both sides.
            ("9 | 9", "8", false),
        ];
        for (one, two, want) in cases {
            for (first, second) in [(one, two), (two, one)] {
                let merged = format!("fn f() {{ match x {{ {first} => a(), {second} => b(), }} }}");
                let got = doubled(rust(), ["fn f() {}"; 3], &merged);
                assert_eq!(got, want, "{first} and {second}");
            }
        }
    }

    #[test]
    fn units_parse_in_every_wrap() {
        for text in [
            "fn f() { match x { $ } }\n",
            "}\n\npub fn f(&self) -> u8 { match x { $ } }\n",
            "const N: u8 = match X { $ };\n",
            "impl C {\n    const N: u8 = match X { $ };\n",
            "mod m {\n    fn f() { match x { $ } }\n",
            "fn f(c: E) {\n    let v = match x { $ };\n    match c {\n",
            "E::A => match x { $ },\n",
            "E::A(y) => {\n    match x { $ }\n}\n",
            "E::A => 1,\n    }\n}\n",
            "E::A => 1,\n    };\n    match x { $ }\n}\n",
            "E::A => 1,\n        };\n        match x { $ }\n    }\n}\n",
        ] {
            let [b, o, t, m] = [
                "2 => b(),",
                "1 => a(), 2 => b(),",
                "2 => b(), 1 => c(),",
                "1 => a(), 2 => b(), 1 => c(),",
            ]
            .map(|arms| text.replace('$', arms));
            let want = text.contains('$');
            assert_eq!(doubled(rust(), [&b, &o, &t], &m), want, "{text}");
        }
    }

    #[test]
    fn a_nested_match_counts_by_itself() {
        let nested = "fn f() { match x { 1 => match y { 1 => a(), _ => b() }, _ => c() } }";
        assert!(!doubled(rust(), [""; 3], nested));
    }

    #[test]
    fn repeats_of_the_inputs_are_explained() {
        let none = "fn f() { match x {} match y {} }";
        let one = "fn f() { match x { 1 => a(), 1 => b() } match y {} }";
        let two = "fn f() { match x { 1 => a(), 1 => b() } match y { 1 => a(), 1 => b() } }";
        assert!(!doubled(rust(), [one, one, one], one));
        assert!(!doubled(rust(), [none, one, none], one));
        assert!(doubled(rust(), [one, one, one], two));
    }

    #[test]
    fn what_cannot_be_read_is_not_judged() {
        let twice = "fn f() { match x { 1 => a(), 1 => b() } }";
        assert!(doubled(rust(), ["fn f() {}"; 3], twice));
        assert!(!doubled(rust(), ["fn f( {", "", ""], twice));
        assert!(!doubled(rust(), [""; 3], &twice.replace("f()", "f(")));
        // Loose tokens to the grammar.
        let call = "fn f() { m!(match x { 1 => a(), 1 => b() }); }";
        assert!(!doubled(rust(), [""; 3], call));
    }
}
