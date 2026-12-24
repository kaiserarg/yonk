//! Go composite literals (bead yonk-7c8so) and struct types (bead yonk-6l8tz)
//! for [`local_literal`](super): Go refuses to compile a constant map key, an
//! index or a field name that is there twice.
//!
//! In a struct type an embedded field is named after its type, so `a.Reader`
//! and `b.Reader` are one name, and `_` may be there many times.
//!
//! A unit can't show everything, so in a literal:
//! - Constants are compared as written: `1` and `0x1`, or `"n"` and `"\x6e"`,
//!   count as different keys.
//! - A name counts only as a struct field. In a literal whose type is written
//!   as a map, slice or array it may be a variable, so a constant's name there
//!   is not caught, nor is a qualified one (`http.StatusOK`) anywhere.
//! - A named type is taken for a struct. If it is a map (`M{k: 1, k: 9}`), a
//!   variable `k` added by both sides conflicts, though it might compile.

use super::{Entry, Key, Role, Rules};
use crate::checks::fields::go_struct_members;
use crate::parse::named_children;
use std::collections::HashSet;
use tree_sitter::Node;

pub(super) const RULES: Rules = Rules {
    open: &['{'],
    wraps: &[
        ("", ""),
        // A spec of a `var (...)` group, such as `x T = T{...}`.
        ("var (\n", "\n)\n"),
        // A field of a struct type, such as ``In struct{...} `json:"in"` ``.
        ("type Y struct {\n", "\n}\n"),
    ],
    entries,
};

/// How many literals around one with an elided type are searched for it.
const MAX_ELIDED: usize = 16;

fn entries<'a>(node: Node, src: &'a str) -> Option<Vec<Entry<'a>>> {
    match node.kind() {
        "literal_value" => {}
        "field_declaration_list" => return Some(members(node, src)),
        _ => return None,
    }
    let mut constants = Vec::new();
    let mut names = Vec::new();
    // Whether every entry is `name: value`, as in a struct literal.
    let mut all_names = true;
    for entry in code_children(node) {
        let key = key_node(entry);
        if let Some(name) = key.filter(|k| k.kind() == "identifier") {
            names.extend(src.get(name.byte_range()));
        } else {
            all_names = false;
            constants.extend(key.and_then(|k| constant(k, src)));
        }
    }
    // Looking up the type is slow in a big table, so only for a repeat.
    let mut seen = HashSet::new();
    if all_names && names.iter().any(|n| !seen.insert(*n)) && may_be_struct(node) {
        constants.extend(names.into_iter().map(|name| ("field", name)));
    }
    Some(constants.into_iter().map(|k| (k, Role::Value)).collect())
}

/// The names a struct type declares. Their sort is not that of a literal's
/// fields: a repeat in a literal explains none in a declaration.
fn members<'a>(list: Node, src: &'a str) -> Vec<Entry<'a>> {
    go_struct_members(list, src)
        .into_iter()
        .filter_map(|field| field.name)
        .filter(|&name| name != "_")
        .map(|name| (("member", name), Role::Value))
        .collect()
}

fn code_children(node: Node) -> impl Iterator<Item = Node> {
    named_children(node)
        .into_iter()
        .filter(|n| n.kind() != "comment")
}

/// The key of a `key: value` entry, `None` for an element without one.
fn key_node(entry: Node) -> Option<Node> {
    if entry.kind() != "keyed_element" {
        return None;
    }
    let mut parts = code_children(entry.child_by_field_name("key")?);
    parts.next().filter(|_| parts.next().is_none())
}

/// The constant a key is, or `None` if that isn't certain. Two results are
/// equal only for equal keys.
fn constant<'a>(key: Node, src: &'a str) -> Option<Key<'a>> {
    let text = src.get(key.byte_range())?;
    match key.kind() {
        // Without its quotes, so that `"n"` is the raw string of the same
        // text. One with an escape is compared as written.
        "interpreted_string_literal" => {
            let inner = text.strip_prefix('"')?.strip_suffix('"')?;
            Some(if inner.contains('\\') {
                ("raw", text)
            } else {
                ("str", inner)
            })
        }
        "raw_string_literal" => Some(("str", text.strip_prefix('`')?.strip_suffix('`')?)),
        "int_literal" | "float_literal" | "rune_literal" | "true" | "false" => Some(("raw", text)),
        "unary_expression" if key.child_by_field_name("operator")?.kind() == "-" => {
            let number = key.child_by_field_name("operand")?;
            if !matches!(number.kind(), "int_literal" | "float_literal") {
                return None;
            }
            Some(("neg", src.get(number.byte_range())?))
        }
        _ => None,
    }
}

/// Whether the names that key `literal`, a `literal_value`, can be fields:
/// its type is not written as a map, slice or array. An elided type
/// (`[]T{{N: 1}}`) is read from the literals around it.
fn may_be_struct(literal: Node) -> bool {
    // From `literal` outwards: whether it is a key of the literal around it.
    let mut is_key = Vec::new();
    let mut at = literal;
    let mut ty = loop {
        let Some(parent) = at.parent() else {
            return false;
        };
        if parent.kind() == "composite_literal" {
            match parent.child_by_field_name("type") {
                Some(ty) => break ty,
                None => return false,
            }
        }
        if parent.kind() != "literal_element" || is_key.len() == MAX_ELIDED {
            return false;
        }
        let Some(mut around) = parent.parent() else {
            return false;
        };
        let keyed = around.kind() == "keyed_element";
        is_key.push(keyed && around.child_by_field_name("key") == Some(parent));
        if keyed {
            let Some(outer) = around.parent() else {
                return false;
            };
            around = outer;
        }
        at = around;
    };
    for key in is_key.into_iter().rev() {
        let field = match pointee(ty).kind() {
            "map_type" if key => "key",
            "map_type" => "value",
            "slice_type" | "array_type" | "implicit_length_array_type" if !key => "element",
            // A named type: what it holds can't be seen.
            _ => return true,
        };
        let Some(inner) = pointee(ty).child_by_field_name(field) else {
            return true;
        };
        ty = inner;
    }
    !matches!(
        pointee(ty).kind(),
        "map_type" | "slice_type" | "array_type" | "implicit_length_array_type"
    )
}

/// `ty` without `*` and parentheses: `[]*T{{N: 1}}` holds literals of `T`.
fn pointee(mut ty: Node) -> Node {
    while matches!(ty.kind(), "pointer_type" | "parenthesized_type") {
        let Some(inner) = code_children(ty).next() else {
            break;
        };
        ty = inner;
    }
    ty
}

#[cfg(test)]
mod tests {
    use super::super::doubled;
    use crate::Language;

    /// Whether a clean merge to `merged` is refused when no input has a
    /// literal.
    fn refused(merged: &str) -> bool {
        doubled(Language::Go, ["var z = 0\n"; 3], merged)
    }

    #[test]
    fn keys() {
        let cases = [
            (r#""n": 1, "n": 9"#, true),
            (r#""n": 1, `n`: 9"#, true),
            (r#""a\"b": 1, "a\"b": 9"#, true),
            (r"`a\b`: 1, `a\b`: 9", true),
            ("`a\nb`: 1, `a\nb`: 9", true),
            ("1: 1, 1: 9", true),
            ("1.5: 1, 1.5: 9", true),
            ("'a': 1, 'a': 9", true),
            ("true: 1, true: 9", true),
            ("false: 1, false: 9", true),
            ("-1: 1, - 1: 9", true),
            ("-1.5: 1, -1.5: 9", true),
            ("/* a */ 1: 1, 1 /* b */: 9", true),
            // Different keys.
            (r#""n": 1, "m": 9"#, false),
            (r#""a\\b": 1, `a\\b`: 9"#, false),
            ("1: 1, -1: 9", false),
            ("true: 1, false: 9", false),
            // Different spelling: a known limit.
            ("1: 1, 0x1: 9", false),
            // Not certain to be constant.
            ("f(): 1, f(): 9", false),
            ("a.B: 1, a.B: 9", false),
            ("a[i]: 1, a[i]: 9", false),
            ("x + y: 1, x + y: 9", false),
            ("-x: 1, -x: 9", false),
            ("{1, 2}: 1, {1, 2}: 9", false),
            ("n: 1, n: 9", false),
            // No keys.
            ("1, 1", false),
            ("", false),
        ];
        for (entries, want) in cases {
            for ty in ["map[any]int", "M"] {
                // In a named type a lone name is taken for a field.
                let want = want || (ty == "M" && entries.starts_with("n:"));
                let text = format!("func f() {{\n\tg({ty}{{{entries}}})\n}}\n");
                assert_eq!(refused(&text), want, "{text}");
            }
        }
    }

    #[test]
    fn units_parse_in_every_wrap() {
        for text in [
            "package a\n\nfunc f() T { return T{$} }\n",
            "func f() T { return T{$} }\n",
            "}\n\nfunc f() T { return T{$} }\n",
            "func (r *R) m() { r.x = &T{$} }\n",
            "var x = T{$}\n",
            "\tx = T{$}\n",
            "\tx T = T{$}\n",
            "\tx *T = &T{$}\n",
        ] {
            assert!(refused(&text.replace('$', "N: 1, N: 9")), "{text}");
            assert!(!refused(&text.replace('$', "N: 1, M: 9")), "{text}");
        }
        assert!(!refused("func f( { return T{N: 1, N: 9} }\n"));
    }

    #[test]
    fn names_are_keys_only_where_they_can_be_fields() {
        let cases = [
            ("T{$}", true),
            ("&T{$}", true),
            ("p.T{$}", true),
            ("T[int]{$}", true),
            ("struct{ N int }{$}", true),
            ("map[string]int{$}", false),
            ("[]int{$}", false),
            ("[9]int{$}", false),
            ("[...]int{$}", false),
            // Elided types.
            ("[]T{{$}}", true),
            ("[]*T{{$}}", true),
            ("[2]T{1: {$}}", true),
            ("[...]T{{$}}", true),
            ("map[string]T{\"k\": {$}}", true),
            ("map[T]int{{$}: 1}", true),
            ("map[T]map[string]int{{$}: {}}", true),
            ("[][]T{{{$}}}", true),
            ("map[string][]T{\"k\": {{$}}}", true),
            ("[]map[string]int{{$}}", false),
            ("[]*map[string]int{{$}}", false),
            ("map[string]map[string]int{\"k\": {$}}", false),
            ("map[[2]int]T{{$}: {}}", false),
            // A named type around it hides what it is.
            ("M{\"k\": {$}}", true),
            // The type of the nearest literal decides.
            ("map[string]any{\"k\": T{$}}", true),
            ("T{M: map[string]int{$}}", false),
        ];
        for (shell, want) in cases {
            let value = shell.replace('$', "N: 1, N: 9");
            let text = format!("func f() {{\n\tx := {value}\n\tg(x)\n}}\n");
            assert_eq!(refused(&text), want, "{text}");
        }
    }

    #[test]
    fn names_among_other_keys_are_no_fields() {
        for entries in [
            "n: 1, n: 9, \"a\": 2",
            "n: 1, n: 9, f(): 2",
            "2, n: 1, n: 9",
            "\"n\": 1, n: 9",
        ] {
            let text = format!("func f() {{\n\tg(M{{{entries}}})\n}}\n");
            assert!(!refused(&text), "{text}");
        }
        assert!(refused("var x = M{n: 1, n: 9, \"a\": 2, \"a\": 3}\n"));
    }

    #[test]
    fn struct_members() {
        let cases = [
            ("N int; N string", true),
            ("N int; N int", true),
            ("n int; B int; n string", true),
            ("N, N int", true),
            ("N, M int; N string", true),
            ("N int `a:\"1\"`; N int `a:\"2\"`", true),
            ("a.Reader; b.Reader", true),
            ("Mutex int; sync.Mutex", true),
            ("T; *T", true),
            ("*p.T; T int", true),
            ("T[int]; T[string]", true),
            ("*p.T[int]; T int", true),
            ("A int; In struct{ N int; N string }", true),
            ("A int; In *[]struct{ N int; N string }", true),
            // Different names.
            ("N int; n int", false),
            ("a.Reader; a.Writer", false),
            ("N int; p.T[N]", false),
            ("_ int; _ string", false),
            ("_, _ int", false),
            ("N int; In struct{ N int }", false),
            ("A struct{ N int }; B struct{ N int }", false),
            ("N func(N int); M func(N int)", false),
            ("", false),
        ];
        for (fields, want) in cases {
            for text in [
                "func f() {\n\ttype T struct{ $ }\n}\n",
                "func f(x struct{ $ }) {}\n",
                "type T struct{ $ }\n",
                "\tIn struct{ $ } `json:\"in\"`\n",
                "}\n\n\tIn []struct{ $ } `json:\"in\"`\n",
            ] {
                let text = text.replace('$', fields);
                assert_eq!(refused(&text), want, "{text}");
            }
        }
        assert!(!refused("func f( { type T struct{ N int; N int } }\n"));
    }

    #[test]
    fn deep_nesting_is_bounded() {
        let nested = |depth: usize| {
            let (open, close) = ("{".repeat(depth), "}".repeat(depth));
            format!(
                "var x = {}T{open}N: 1, N: 9{close}\n",
                "[]".repeat(depth - 1)
            )
        };
        assert!(refused(&nested(super::MAX_ELIDED + 1)));
        assert!(!refused(&nested(super::MAX_ELIDED + 2)));
        // No panic, whatever the parser makes of it.
        refused(&nested(3000));
    }
}
