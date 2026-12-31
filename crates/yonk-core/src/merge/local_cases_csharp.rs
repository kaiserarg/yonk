//! The cases of C# for `local_cases`: the labels of a `switch` statement and
//! the arms of a `switch` expression.
//!
//! C# rejects a label or an arm that an earlier one covers. Labels are
//! constants or patterns, so equal tokens match the same. Integers and strings
//! are compared by value (`10` and `0xA`, `"a\\b"` and `@"a\b"`). Not seen as
//! equal: a constant and its value, `Color.Red` and `Red`, `'a'` and `97`.
//!
//! `1 or 2` counts as a case for each: which arm is taken for `2` would depend
//! on the order that the merge picked.
//!
//! The name that a pattern binds doesn't count: `Circle c` and `Circle d` match
//! the same. A case with a `when` is the same only with the same condition,
//! compared as written and with the bound names numbered.
//!
//! Cases under different `#if` conditions are no repeat (see `together` in
//! `doubled_members_csharp`).

use super::doubled_members_csharp::{plain, together, WRAPS};
use super::local_cases::Rules;
use crate::parse::named_children;
use tree_sitter::Node;

pub(super) const RULES: Rules = Rules {
    keyword: "switch",
    wraps: WRAPS,
    cases,
};

/// Only the direct cases: a nested `switch` is one of its own.
fn cases(node: Node, src: &str) -> Option<Vec<String>> {
    let case = match node.kind() {
        "switch_body" => "switch_section",
        "switch_expression" => "switch_expression_arm",
        _ => return None,
    };
    let mut found = Vec::new();
    for case in named_children(node)
        .into_iter()
        .filter(|n| n.kind() == case)
    {
        let mut own = keys(case, src);
        own.sort_unstable();
        own.dedup();
        found.extend(own.into_iter().map(|key| (key, case.start_byte())));
    }
    Some(together(node, src, found))
}

/// What one label or arm matches.
fn keys(case: Node, src: &str) -> Vec<String> {
    if case.child(0).is_some_and(|n| n.kind() == "default") {
        return vec!["default:".to_owned()];
    }
    let parts = parts(case);
    let Some(&pattern) = parts.first() else {
        return Vec::new();
    };
    let guard = parts.iter().find(|n| n.kind() == "when_clause");
    let mut keys = Vec::new();
    for pattern in alternatives(pattern) {
        let mut bound = Vec::new();
        bindings(pattern, &mut bound);
        let Some(guard) = guard else {
            let unnamed: Vec<_> = bound.iter().map(|&n| (n, String::new())).collect();
            keys.extend(
                tokens(pattern, src, &unnamed).map(|key| match key.as_str() {
                    // `var x` matches all that `_` does.
                    "var" => "_".to_owned(),
                    _ => key,
                }),
            );
            continue;
        };
        let texts = (tokens(pattern, src, &[]), tokens(*guard, src, &[]));
        if let (Some(pattern), Some(guard)) = texts {
            keys.push(format!("{pattern} {guard}"));
        }
        // Beside the key as written, not instead of it: else two names for one
        // case in an input would explain one that the merge repeats.
        keys.extend(numbered(pattern, &bound, *guard, src));
    }
    keys
}

/// The patterns that `a or b` is made of, or `pattern` itself.
fn alternatives(pattern: Node) -> Vec<Node> {
    let mut out = Vec::new();
    let mut work = vec![pattern];
    while let Some(node) = work.pop() {
        match node.kind() {
            "or_pattern" | "parenthesized_pattern" => work.extend(parts(node).into_iter().rev()),
            _ => out.push(node),
        }
    }
    out
}

/// The key of a guarded pattern with every name that it binds replaced by its
/// position. `None` if it binds none, or if a name in the guard may be
/// another one.
fn numbered(pattern: Node, bound: &[Node], guard: Node, src: &str) -> Option<String> {
    let mut names = Vec::new();
    for (i, node) in bound.iter().enumerate() {
        names.push((plain(src.get(node.byte_range())?), format!("#{i}")));
    }
    if names.is_empty() {
        return None;
    }
    let mut swaps: Vec<_> = bound
        .iter()
        .copied()
        .zip(names.iter().map(|(_, number)| number.clone()))
        .collect();
    let mut work = vec![guard];
    while let Some(node) = work.pop() {
        match node.kind() {
            // These can declare names of their own.
            "lambda_expression"
            | "anonymous_method_expression"
            | "query_expression"
            | "initializer_expression"
            | "with_expression"
            | "anonymous_object_creation_expression"
            | "switch_expression" => return None,
            "identifier" => {
                let text = plain(src.get(node.byte_range())?);
                let number = names.iter().find(|(name, _)| *name == text);
                let is_member = node.parent().is_some_and(|p| {
                    matches!(
                        p.kind(),
                        "member_access_expression" | "member_binding_expression" | "argument"
                    ) && p.child_by_field_name("name") == Some(node)
                });
                if let Some((_, number)) = number.filter(|_| !is_member) {
                    swaps.push((node, number.clone()));
                }
            }
            _ => work.extend(named_children(node)),
        }
    }
    let pattern = tokens(pattern, src, &swaps)?;
    Some(format!("{pattern} {}", tokens(guard, src, &swaps)?))
}

/// The names that `pattern` binds, in the order of the text.
fn bindings<'t>(pattern: Node<'t>, out: &mut Vec<Node<'t>>) {
    let mut work = vec![pattern];
    while let Some(node) = work.pop() {
        match node.kind() {
            // A name in a tuple is an expression to the grammar.
            "declaration_pattern"
            | "declaration_expression"
            | "recursive_pattern"
            | "var_pattern"
            | "list_pattern" => {
                out.extend(node.child_by_field_name("name"));
                out.extend(parts(node).into_iter().filter(|n| n.kind() == "discard"));
            }
            "parenthesized_variable_designation" => out.extend(
                parts(node)
                    .into_iter()
                    .filter(|n| matches!(n.kind(), "identifier" | "discard")),
            ),
            _ => {}
        }
        work.extend(named_children(node).into_iter().rev());
    }
    out.sort_unstable_by_key(|n| n.start_byte());
}

/// The named children of `node` but for comments.
fn parts(node: Node) -> Vec<Node> {
    let mut parts = named_children(node);
    parts.retain(|n| !n.is_extra());
    parts
}

/// The tokens of `node` with a space between them and without comments, a
/// literal spelled by its value. A node in `swaps` is written as the text
/// beside it, or left out if that is empty. `None` if a directive is in it.
pub(super) fn tokens(node: Node, src: &str, swaps: &[(Node, String)]) -> Option<String> {
    let mut out: Vec<String> = Vec::new();
    let mut work = vec![node];
    while let Some(mut node) = work.pop() {
        if node.kind().starts_with("preproc_") {
            return None;
        }
        if node.is_extra() {
            continue;
        }
        while node.kind() == "parenthesized_expression" {
            node = parts(node).into_iter().next()?;
        }
        let swap = swaps.iter().find(|(n, _)| *n == node);
        if let Some((_, text)) = swap {
            if !text.is_empty() {
                out.push(text.clone());
            }
            continue;
        }
        if let Some(value) = literal(node, src) {
            out.push(value);
            continue;
        }
        if node.child_count() == 0 {
            out.push(plain(src.get(node.byte_range())?).to_owned());
            continue;
        }
        let mut cursor = node.walk();
        let from = work.len();
        work.extend(node.children(&mut cursor));
        if let Some(added) = work.get_mut(from..) {
            added.reverse();
        }
    }
    Some(out.join(" "))
}

/// The value of a literal as text, the same for two spellings of one value and
/// never that of a name. `None` if `node` is no literal, or one with code.
fn literal(node: Node, src: &str) -> Option<String> {
    let text = src.get(node.byte_range())?;
    match node.kind() {
        "integer_literal" => {
            let digits = text.replace('_', "").to_lowercase();
            let digits = digits.trim_end_matches(['u', 'l']);
            let value = if let Some(hex) = digits.strip_prefix("0x") {
                u64::from_str_radix(hex, 16)
            } else if let Some(binary) = digits.strip_prefix("0b") {
                u64::from_str_radix(binary, 2)
            } else {
                digits.parse()
            };
            Some(value.map_or_else(|_| text.to_owned(), |n| n.to_string()))
        }
        "string_literal" => Some(string(text, unescaped)),
        "verbatim_string_literal" => Some(string(text, |text| {
            let content = text.strip_prefix("@\"")?.strip_suffix('"')?;
            Some(content.replace("\"\"", "\""))
        })),
        "raw_string_literal" => Some(string(text, |text| {
            let quotes = text.len() - text.trim_start_matches('"').len();
            let content = text.get(quotes..text.len().checked_sub(quotes)?)?;
            // One of several lines has its margin removed.
            (!content.contains('\n')).then(|| content.to_owned())
        })),
        "character_literal" => Some(text.to_owned()),
        _ => None,
    }
}

/// `text` by the value that `read` finds, or as written.
fn string(text: &str, read: impl Fn(&str) -> Option<String>) -> String {
    read(text).map_or_else(|| text.to_owned(), |value| format!("{value:?}"))
}

/// The value of a `"..."`, if it has only the usual escapes.
fn unescaped(text: &str) -> Option<String> {
    let mut chars = text.strip_prefix('"')?.strip_suffix('"')?.chars();
    let mut out = String::new();
    while let Some(c) = chars.next() {
        out.push(match c {
            '\\' => match chars.next()? {
                c @ ('\\' | '"' | '\'') => c,
                'n' => '\n',
                'r' => '\r',
                't' => '\t',
                '0' => '\0',
                _ => return None,
            },
            c => c,
        });
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::super::local_cases::doubled;
    use crate::Language;

    fn refused(merged: &str) -> bool {
        let csharp = Language::from_name("csharp").expect("csharp");
        doubled(csharp, [""; 3], merged)
    }

    #[test]
    fn units_parse_in_every_wrap() {
        for text in [
            "class A { void m() { switch (x) { $ } } }\n",
            "  }\n\n  public void m() { switch (x) { $ } }\n",
            "  public A(int x) { switch (x) { $ } }\n",
            "  static A() { switch (x) { $ } }\n",
            "  ~A() { switch (x) { $ } }\n",
            "  int P { get { switch (x) { $ } return 1; } }\n",
            "  int P { get { switch (x) { $ } return 1; } }\n}\n",
            "class A {\n  void m() { switch (x) { $ } }\n",
            "switch (x) { $ }\n",
        ] {
            let text = text.replace('$', "case 1: a(); break; case 1: b(); break;");
            assert!(refused(&text), "{text}");
        }
        assert!(!refused("void m( { switch (x) { case 1: case 1: }"));
    }

    #[test]
    fn keys() {
        for (one, two, want) in [
            ("10", "0xA", true),
            ("10", "1_0L", true),
            ("0b11", "3u", true),
            ("-1", "- 1", true),
            ("1", "-1", false),
            ("99999999999999999999", "99999999999999999999", true),
            ("(9)", "9 /* a */", true),
            ("\"n\"", "@\"n\"", true),
            ("\"n\"", "\"\"\"n\"\"\"", true),
            ("\"a\\\\b\"", "@\"a\\b\"", true),
            ("\"a\\\"b\"", "@\"a\"\"b\"", true),
            ("\"a\\tb\"", "@\"a\\tb\"", false),
            ("\"\\u0041\"", "\"\\u0041\"", true),
            ("\"a b\"", "\"ab\"", false),
            ("\"1\"", "1", false),
            ("\"n\"", "n", false),
            ("'n'", "\"n\"", false),
            ("'n'", "'n'", true),
            ("null", "null", true),
            ("A.B", "A . B", true),
            ("A.B", "A.C", false),
            ("@n", "n", true),
            ("nameof(A)", "nameof(A)", true),
            ("> 5", ">5", true),
            ("> 5", ">= 5", false),
            ("not null", "not null", true),
            ("1 or 2", "2", true),
            ("1 or 2", "3 or (4 or 1)", true),
            ("1 or 2", "3", false),
            ("Foo a", "Foo b", true),
            ("Foo a", "Foo _", true),
            ("Foo a", "Bar a", false),
            ("Foo { X: 1 } a", "Foo { X: 1 }", true),
            ("Foo { X: 1 }", "Foo { X: 2 }", false),
            ("Foo { X: var a }", "Foo { X: var b }", true),
            ("(1, var a)", "(1, var b)", true),
            ("[1, ..]", "[1, .. ]", true),
            ("Foo a when a.X", "Foo b when b.X", true),
            ("Foo a when a.X", "Foo b when b.Y", false),
            ("Foo a when a.X", "Foo b", false),
            ("Foo a when a.b", "Foo b when b.a", false),
            ("Foo a when c.X", "Foo b when c.X", true),
            ("Foo a when b.X", "Foo b when b.X", false),
            (
                "Foo a when l.Any(b => b > a.X)",
                "Foo b when l.Any(a => a > b.X)",
                false,
            ),
            ("1 when y", "1 when y", true),
            ("1 when y", "1 when z", false),
        ] {
            let merged = format!("var v = x switch {{ {one} => 1, {two} => 2, _ => 0 }};\n");
            assert_eq!(refused(&merged), want, "{merged}");
            let merged = format!(
                "switch (x) {{ case {one}: a(); break; case {two}: b(); break; default: break; }}\n"
            );
            assert_eq!(refused(&merged), want, "{merged}");
        }
        for (arms, want) in [
            ("_ => 1, _ => 2", true),
            ("_ => 1, var a => 2", true),
            ("1 => 1, _ => 2", false),
            ("1 => y switch { 1 => 2, _ => 3 }, _ => 2", false),
            (
                "\n#if A\n1 => 1,\n#endif\n#if B\n1 => 2,\n#endif\n_ => 3",
                false,
            ),
            ("\n#if A\n1 => 1,\n#endif\n1 => 2,\n_ => 3", true),
            ("\n#if A\n#else\n1 => 1,\n1 => 2,\n#endif\n_ => 3", true),
        ] {
            let merged = format!("var v = x switch {{ {arms} }};\n");
            assert_eq!(refused(&merged), want, "{merged}");
        }
        assert!(refused("switch (x) { default: break; default: return; }"));
    }
}
