//! The `switch` cases of Java for `local_cases`, in both forms: `case X:` and
//! `case X ->`.
//!
//! Java rejects a `switch` with the same label twice. Labels are constants,
//! so equal tokens are equal values. `RED` and `Color.RED` are equal only when
//! the selector is a parameter or a local variable declared as `Color`: then
//! Java takes a bare `RED` only as a constant of the enum `Color`. Not seen as
//! equal: a constant and its value, `'a'` and `97`, a text block and a string.
//!
//! One pattern may stand under several guards, so a guarded label is the same
//! only with the same guard. Guards are compared as tokens, once as written and
//! once with the names that the pattern binds numbered, so that `Circle c when
//! c.big()` and `Circle d when d.big()` are equal. Where it is not certain what
//! a name in the guard means, only the guard as written counts.

use super::local_cases::Rules;
use crate::parse::named_children;
use tree_sitter::Node;

pub(super) const RULES: Rules = Rules {
    keyword: "switch",
    wraps: &[
        // A file, a method or a field.
        ("", ""),
        // A constructor or an initializer.
        ("class Y {\n", "\n}\n"),
        // A type header.
        ("", "\n}\n"),
        // Enum constants with a body.
        ("enum Y {\n", "\n}\n"),
        // An initializer and the end of its class.
        ("class Y {\n", ""),
    ],
    cases,
};

/// Only the direct cases: a nested `switch` is one of its own.
fn cases(node: Node, src: &str) -> Option<Vec<String>> {
    // The grammar takes statements outside a type, which Java doesn't.
    if node.kind() != "switch_block" || node.parent()?.parent()?.kind() == "program" {
        return None;
    }
    let arms = named_children(node).into_iter().flat_map(named_children);
    let labels: Vec<_> = arms.filter(|n| n.kind() == "switch_label").collect();
    let mut found: Vec<_> = labels.iter().flat_map(|label| keys(*label, src)).collect();
    // Beside the keys above, not instead of them: this can only refuse more.
    found.extend(enum_keys(node, &labels, src));
    Some(found)
}

/// A key for each constant in `labels` that is certainly one of the selector's
/// enum, the same for `RED` and `Color.RED`. No other key starts with `enum`,
/// which is a keyword.
fn enum_keys(switch_block: Node, labels: &[Node], src: &str) -> Vec<String> {
    let values: Vec<_> = labels
        .iter()
        .map(|label| parts(*label))
        .filter(|parts| parts.iter().all(|n| n.kind() != "guard"))
        .flatten()
        .collect();
    // Bare names alone are compared as tokens already.
    if values.iter().all(|n| n.kind() != "field_access") {
        return Vec::new();
    }
    let Some(ty) = selector_type(switch_block, src) else {
        return Vec::new();
    };
    let names = values.into_iter().filter_map(|n| enum_name(n, ty, src));
    names.map(|name| format!("enum {name}")).collect()
}

/// `RED` for the label `RED`, and for `Color.RED` or `Outer.Color.RED` if `ty`
/// is `Color`.
fn enum_name(value: Node, ty: &str, src: &str) -> Option<String> {
    match value.kind() {
        "identifier" => Some(src.get(value.byte_range())?.to_owned()),
        "field_access" => {
            let text = tokens(value, src, &[])?;
            let is_name = |s: &str| {
                s.chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '_' | '$'))
            };
            if !text.split(" . ").all(is_name) {
                return None;
            }
            let mut names = text.rsplit(" . ");
            let name = names.next()?;
            (names.next()? == ty).then(|| name.to_owned())
        }
        _ => None,
    }
}

/// The last name of the type that the selector of a `switch` is declared with.
/// `None` unless the selector is a parameter or a local variable of the same
/// method, and for a type that is no enum although it can have constants.
fn selector_type<'s>(switch_block: Node, src: &'s str) -> Option<&'s str> {
    let switch = switch_block.parent()?;
    let mut selector = switch.child_by_field_name("condition")?;
    while selector.kind() == "parenthesized_expression" {
        selector = parts(selector).into_iter().next()?;
    }
    if selector.kind() != "identifier" {
        return None;
    }
    let (typed, named) = declaration(switch, src.get(selector.byte_range())?, src)?;
    // `Color c[]` is an array.
    if named.child_by_field_name("dimensions").is_some() {
        return None;
    }
    let mut ty = typed.child_by_field_name("type")?;
    if ty.kind() == "scoped_type_identifier" {
        ty = parts(ty).into_iter().next_back()?;
    }
    // Not `int`, an array or a generic type.
    if ty.kind() != "type_identifier" {
        return None;
    }
    let ty = src.get(ty.byte_range())?;
    let known = matches!(
        ty,
        "String"
            | "Character"
            | "Byte"
            | "Short"
            | "Integer"
            | "Long"
            | "Float"
            | "Double"
            | "Boolean"
            | "var"
    );
    (!known).then_some(ty)
}

/// The declaration of the variable `name` that `from` sees: the node with its
/// type and the node with its name. Java lets no local variable hide another
/// one, but a member of a class can, so this never looks out of a class body.
fn declaration<'t>(from: Node<'t>, name: &str, src: &str) -> Option<(Node<'t>, Node<'t>)> {
    let declares = |node: Node| {
        let declared = node.child_by_field_name("name");
        declared.and_then(|n| src.get(n.byte_range())) == Some(name)
    };
    let mut child = from;
    loop {
        let node = child.parent()?;
        let mut last = false;
        let found = match node.kind() {
            "block" | "constructor_body" => named_children(node)
                .into_iter()
                .take_while(|n| n.end_byte() <= child.start_byte())
                .filter(|n| n.kind() == "local_variable_declaration")
                .find_map(|local| {
                    let mut cursor = local.walk();
                    let named = local
                        .children_by_field_name("declarator", &mut cursor)
                        .find(|n| declares(*n))?;
                    Some((local, named))
                }),
            "enhanced_for_statement" => (node.child_by_field_name("body") == Some(child)
                && declares(node))
            .then_some((node, node)),
            "lambda_expression" | "method_declaration" | "constructor_declaration" => {
                last = node.kind() != "lambda_expression";
                named_children(node.child_by_field_name("parameters")?)
                    .into_iter()
                    .find(|n| n.kind() == "formal_parameter" && declares(*n))
                    .map(|n| (n, n))
            }
            "class_body" | "interface_body" | "enum_body" | "enum_body_declarations" => {
                return None;
            }
            _ => None,
        };
        if found.is_some() || last {
            return found;
        }
        child = node;
    }
}

/// The named children of `node` but for comments.
fn parts(node: Node) -> Vec<Node> {
    let mut parts = named_children(node);
    parts.retain(|n| !is_comment(*n));
    parts
}

fn is_comment(node: Node) -> bool {
    matches!(node.kind(), "line_comment" | "block_comment")
}

/// What one label matches: `case 1, 2` has two keys.
fn keys(label: Node, src: &str) -> Vec<String> {
    if label.child(0).is_some_and(|n| n.kind() == "default") {
        return vec!["default".to_owned()];
    }
    let (guards, values): (Vec<_>, Vec<_>) =
        parts(label).into_iter().partition(|n| n.kind() == "guard");
    let Some(guard) = guards.first() else {
        return values.into_iter().filter_map(|n| key(n, src)).collect();
    };
    let Some(text) = tokens(*guard, src, &[]) else {
        return Vec::new();
    };
    let patterns = values.iter().filter_map(|n| tokens(*n, src, &[]));
    let mut keys: Vec<_> = patterns.map(|p| format!("pattern {p} {text}")).collect();
    // Beside the key as written, not instead of it: else two names for one case
    // in an input would explain a case that the merge repeats as written.
    if let [value] = values.as_slice() {
        if value.kind() == "pattern" {
            keys.extend(renamed(*value, *guard, src));
        }
    }
    keys
}

/// The key of a guarded pattern with every name that it binds replaced by its
/// position in the pattern. `None` unless each use of such a name is certain.
fn renamed(pattern: Node, guard: Node, src: &str) -> Option<String> {
    let mut names: Vec<(&str, String)> = Vec::new();
    let mut swaps = Vec::new();
    for (i, node) in bindings(pattern).into_iter().enumerate() {
        let name = src.get(node.byte_range())?;
        let number = format!("#{i}");
        if name != "_" {
            if names.iter().any(|(n, _)| *n == name) {
                return None;
            }
            names.push((name, number.clone()));
        }
        swaps.push((node, number));
    }
    if swaps.is_empty() {
        return None;
    }
    let mut work = vec![guard];
    while let Some(node) = work.pop() {
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            match child.kind() {
                // These can declare a name again, or hide its use in a string.
                "class_body" | "block" | "switch_block" | "string_interpolation" => return None,
                _ if is_comment(child) => continue,
                _ if child.child_count() > 0 => {
                    work.push(child);
                    continue;
                }
                // The text of a string is no name.
                _ if node.kind() == "string_literal" => continue,
                _ => {}
            }
            let text = src.get(child.byte_range())?;
            let Some((_, number)) = names.iter().find(|(name, _)| *name == text) else {
                continue;
            };
            match role(node, child)? {
                Role::Use => swaps.push((child, number.clone())),
                Role::Member => {}
            }
        }
    }
    let pattern = tokens(pattern, src, &swaps)?;
    Some(format!("guarded {pattern} {}", tokens(guard, src, &swaps)?))
}

/// What a name that is spelled like a bound one stands for.
enum Role {
    /// The bound variable.
    Use,
    /// A field or a method of something else.
    Member,
}

/// The role of `leaf` in `parent`. `None` if it is not certain, as in a lambda,
/// a method reference or a type.
fn role(parent: Node, leaf: Node) -> Option<Role> {
    if leaf.kind() != "identifier" {
        return None;
    }
    let is = |field| parent.child_by_field_name(field) == Some(leaf);
    match parent.kind() {
        "guard"
        | "binary_expression"
        | "unary_expression"
        | "parenthesized_expression"
        | "argument_list"
        | "array_access"
        | "ternary_expression" => Some(Role::Use),
        "field_access" | "method_invocation" if is("object") => Some(Role::Use),
        "cast_expression" if is("value") => Some(Role::Use),
        "instanceof_expression" if is("left") => Some(Role::Use),
        "field_access" if is("field") => Some(Role::Member),
        "method_invocation" if is("name") => Some(Role::Member),
        _ => None,
    }
}

fn key(mut value: Node, src: &str) -> Option<String> {
    while value.kind() == "parenthesized_expression" {
        value = parts(value).into_iter().next()?;
    }
    if value.kind() == "pattern" {
        let names = bindings(value).into_iter().map(|n| (n, String::new()));
        let swaps: Vec<_> = names.collect();
        return Some(format!("pattern {}", tokens(value, src, &swaps)?));
    }
    match integer(value, src) {
        Some(n) => Some(format!("#{n}")),
        None => tokens(value, src, &[]),
    }
}

/// The value of an integer literal, which may have a sign.
fn integer(node: Node, src: &str) -> Option<i64> {
    if node.kind() == "unary_expression" {
        let n = literal(node.child_by_field_name("operand")?, src)?;
        return match node.child_by_field_name("operator")?.kind() {
            "-" => n.checked_neg(),
            "+" => Some(n),
            _ => None,
        };
    }
    literal(node, src)
}

fn literal(node: Node, src: &str) -> Option<i64> {
    if !node.kind().ends_with("_integer_literal") {
        return None;
    }
    let text = src.get(node.byte_range())?.replace('_', "").to_lowercase();
    let (digits, long) = match text.strip_suffix('l') {
        Some(digits) => (digits, true),
        None => (text.as_str(), false),
    };
    let (digits, radix) = if let Some(hex) = digits.strip_prefix("0x") {
        (hex, 16)
    } else if let Some(binary) = digits.strip_prefix("0b") {
        (binary, 2)
    } else {
        match digits.strip_prefix('0') {
            Some(octal) if !octal.is_empty() => (octal, 8),
            _ => (digits, 10),
        }
    };
    let n = i64::from_str_radix(digits, radix).ok()?;
    if radix == 10 || long {
        return Some(n);
    }
    // `0xFFFFFFFF` is the int -1.
    let bits = u32::try_from(n).ok()?;
    Some(i64::from(i32::from_ne_bytes(bits.to_ne_bytes())))
}

/// The tokens of `node` with a space between them and without comments. A node
/// in `swaps` is written as the text beside it, or left out if that is empty.
fn tokens(node: Node, src: &str, swaps: &[(Node, String)]) -> Option<String> {
    let mut out = String::new();
    let mut work = vec![node];
    while let Some(node) = work.pop() {
        if is_comment(node) {
            continue;
        }
        let swap = swaps.iter().find(|(n, _)| *n == node);
        if swap.is_some() || node.child_count() == 0 || node.kind() == "string_literal" {
            let text = match swap {
                Some((_, text)) => text.as_str(),
                None => src.get(node.byte_range())?,
            };
            if !out.is_empty() && !text.is_empty() {
                out.push(' ');
            }
            out.push_str(text);
            continue;
        }
        let mut cursor = node.walk();
        let from = work.len();
        work.extend(node.children(&mut cursor));
        if let Some(added) = work.get_mut(from..) {
            added.reverse();
        }
    }
    Some(out)
}

/// The names that `pattern` binds, in the order of the text.
fn bindings(pattern: Node) -> Vec<Node> {
    let mut found = Vec::new();
    let mut work = vec![pattern];
    while let Some(node) = work.pop() {
        found.extend(binding(node));
        work.extend(named_children(node).into_iter().rev());
    }
    found
}

/// The name in `Circle c`, which doesn't change what the pattern matches.
fn binding<'t>(node: Node<'t>) -> Option<Node<'t>> {
    if !matches!(node.kind(), "type_pattern" | "record_pattern_component") {
        return None;
    }
    let parts = parts(node);
    let last = parts.last().filter(|n| n.kind() == "identifier")?;
    (parts.len() > 1).then_some(*last)
}

#[cfg(test)]
mod tests {
    use super::super::local_cases::doubled;
    use crate::Language;

    fn java() -> Language {
        Language::from_name("java").expect("java")
    }

    /// Whether `shell` with `$` replaced by the arms of a merge is refused.
    fn filled(shell: &str) -> bool {
        let forms = [
            ["case 2: b();", "case 1: a();", "case 1: c();"],
            ["case 2 -> b();", "case 1 -> a();", "case 1 -> c();"],
        ];
        let [colon, arrow] = forms.map(|[two, one, other]| {
            let [b, o, t, m] = [
                two.to_owned(),
                format!("{one} {two}"),
                format!("{two} {other}"),
                format!("{one} {two} {other}"),
            ]
            .map(|arms| shell.replace('$', &arms));
            doubled(java(), [&b, &o, &t], &m)
        });
        assert_eq!(colon, arrow, "{shell}");
        colon
    }

    #[test]
    fn units_parse_in_every_wrap() {
        for text in [
            "class A { void m() { switch (x) { $ } } }\n",
            "  @Override\n  public void m() { switch (x) { $ } }\n",
            "  }\n\n  void m() { switch (x) { $ } }\n",
            "  private final Runnable r = () -> { switch (x) { $ } };\n",
            "  public A(int x) { switch (x) { $ } }\n",
            "  public A { switch (x) { $ } }\n",
            "  static { switch (x) { $ } }\n",
            "  { switch (x) { $ } }\n",
            "  static { switch (x) { $ } }\n}\n",
            "class A {\n  static { switch (x) { $ } }\n",
            "  RED { void m() { switch (x) { $ } } },\n",
            "  RED { void m() { switch (x) { $ } } },\n  BLUE;\n",
        ] {
            assert!(filled(text), "{text}");
        }
    }

    #[test]
    fn what_cannot_be_read_is_not_judged() {
        assert!(!filled("void m( { switch (x) { $ }"));
        // Not Java: a statement needs a method around it.
        assert!(!filled("switch (x) { $ }\n"));
    }

    #[test]
    fn keys() {
        let cases = [
            ("10", "0xA", true),
            ("10", "1_0", true),
            ("10", "0b1010", true),
            ("8", "010", true),
            ("0", "0x0", true),
            ("-1", "0xFFFFFFFF", true),
            ("(9)", "9", true),
            ("((/* a */ 9))", "9 /* b */", true),
            ("-1", "- 1", true),
            ("+1", "1", true),
            ("99999999999999999999", "99999999999999999999", true),
            ("\"n\"", "\"n\"", true),
            ("'n'", "'n'", true),
            ("n", "n", true),
            ("A.B", "A . /* c */ B", true),
            ("A + 1", "A+1", true),
            ("null", "null", true),
            ("1, 2", "3, 2", true),
            ("Circle c", "Circle d", true),
            ("P(int a, Q(var b))", "P(int c, Q(var d))", true),
            ("1", "-1", false),
            ("10", "010", false),
            ("1", "\"1\"", false),
            ("n", "\"n\"", false),
            ("'n'", "\"n\"", false),
            ("\"a b\"", "\"ab\"", false),
            ("\"a b\"", "\"a  b\"", false),
            ("A.X", "B.X", false),
            ("1, 2", "3, 4", false),
            ("Circle c", "Square c", false),
            ("Circle c when p", "Circle c when p", true),
            (
                "Circle c when c.r() > 1",
                "Circle  c when c.r()>/* a */1",
                true,
            ),
            ("P(int a) when a > 1", "P(int a) when a > 1", true),
            (
                "P(int a, int b) when a > 1",
                "P(int b, int a) when a > 1",
                false,
            ),
            ("Circle c when c.r() > 1", "Circle c when c.r() > 2", false),
            (
                "Circle c when s == \"a b\"",
                "Circle c when s == \"ab\"",
                false,
            ),
            ("Circle c when p", "Square c when p", false),
            ("Circle c when p", "Circle c", false),
            ("Circle c when p", "Circle c when q", false),
            ("P(int a)", "P(long a)", false),
            // One case under two names.
            ("Circle c when c.r() > 1", "Circle d when d.r() > 1", true),
            ("Circle c when p", "Circle d when p", true),
            ("Boolean b when b", "Boolean c when c", true),
            (
                "P(int a, Q(var b)) when a > b",
                "P(int c, Q(var d)) when c > d",
                true,
            ),
            (
                "P(int a, int b) when a > 1",
                "P(int b, int a) when b > 1",
                true,
            ),
            ("Circle c when c.c() > 1", "Circle d when d.c() > 1", true),
            (
                "Circle c when o.has(x -> x > 1) && c.b()",
                "Circle d when o.has(x -> x > 1) && d.b()",
                true,
            ),
            (
                "Circle c when !(f(c) || a[c] > (int) c)",
                "Circle d when !(f(d) || a[d] > (int) d)",
                true,
            ),
            (
                "Circle c when c instanceof Big",
                "Circle d when d instanceof Big",
                true,
            ),
            (
                "Circle c when c.s() == \"c\"",
                "Circle d when d.s() == \"c\"",
                true,
            ),
            (
                "P(int _, int a) when a > 1",
                "P(int _, int b) when b > 1",
                true,
            ),
            ("Circle c when f((c) + 1)", "Circle d when f((d) + 1)", true),
            // Another case, though the text is alike.
            ("Circle c when d.big()", "Circle d when d.big()", false),
            ("Circle c when c.r() > d", "Circle d when d.r() > d", false),
            ("Circle c when p", "Circle p when p", false),
            ("Circle c when c.c() > 1", "Circle d when d.d() > 1", false),
            (
                "Circle c when c.r() > this.c",
                "Circle d when d.r() > this.d",
                false,
            ),
            (
                "Circle c when c.s() == \"c\"",
                "Circle d when d.s() == \"d\"",
                false,
            ),
            (
                "P(int a, int b) when a > b",
                "P(int a, int b) when b > a",
                false,
            ),
            ("Circle c when c.r() > 1", "Square d when d.r() > 1", false),
            ("P(int a) when a > 1", "P(var b) when b > 1", false),
            // Not certain.
            ("Circle c when f(c::r)", "Circle d when f(d::r)", false),
            ("Circle c when f(c -> c)", "Circle d when f(d -> d)", false),
            (
                "Circle c when f(\"\\{c}\")",
                "Circle d when f(\"\\{d}\")",
                false,
            ),
            (
                "Circle c when f(new F() { int g() { return c.r(); } })",
                "Circle d when f(new F() { int g() { return d.r(); } })",
                false,
            ),
        ];
        let swapped = cases.map(|(one, two, want)| (two, one, want));
        for (one, two, want) in cases.into_iter().chain(swapped) {
            for arrow in [":", " ->"] {
                let text = |arms: &str| format!("void m() {{ switch (x) {{ {arms} }} }}");
                let merged = text(&format!("case {one}{arrow} a(); case {two}{arrow} b();"));
                let base = text("");
                // Else the pair below would pass for the wrong reason.
                let parsed = crate::parse::parse_with_tree(java(), &merged);
                assert!(parsed.is_ok(), "{merged}");
                let got = doubled(java(), [&base; 3], &merged);
                assert_eq!(got, want, "{one} and {two} with {arrow}");
            }
        }
    }

    /// `shell` with `$` replaced by `arms`, which must parse.
    fn shelled(shell: &str, arms: &str) -> String {
        let text = shell.replace('$', arms);
        // Constructors only parse in a class.
        let parsed = [text.clone(), format!("class Y {{ {text} }}")]
            .iter()
            .any(|t| crate::parse::parse_with_tree(java(), t).is_ok());
        assert!(parsed, "{text}");
        text
    }

    #[test]
    fn enum_constants_with_and_without_their_type() {
        const COLOR: &str = "void m(Color c) { switch (c) { $ } }";
        let red = ("RED", "Color.RED");
        let max = ("MAX_VALUE", "Integer.MAX_VALUE");
        let cases = [
            (COLOR, red, true),
            (COLOR, ("RED", "Outer.Color.RED"), true),
            (COLOR, ("Color.RED", "a.b.Color.RED"), true),
            (COLOR, ("RED, BLUE", "Color.BLUE"), true),
            (COLOR, ("RED", "Color . /* x */ RED"), true),
            ("void m(Outer.Color c) { switch (c) { $ } }", red, true),
            ("void m(final Color c) { switch (c) { $ } }", red, true),
            ("void m(int a, Color c) { switch ((c)) { $ } }", red, true),
            (
                "void m() { int a; Color b, c = f(); if (a) { switch (c) { $ } } }",
                red,
                true,
            ),
            (
                "void m() { for (Color c : cs) { switch (c) { $ } } }",
                red,
                true,
            ),
            (
                "void m() { f((Color c) -> { switch (c) { $ } }); }",
                red,
                true,
            ),
            (
                "void m(Color c) { f(() -> { switch (c) { $ } }); }",
                red,
                true,
            ),
            ("Y(Color c) { switch (c) { $ } }", red, true),
            (
                "Y() { this(1); Color c = f(); switch (c) { $ } }",
                red,
                true,
            ),
            // Other labels.
            (COLOR, ("RED", "Color.BLUE"), false),
            (COLOR, ("RED", "Shade.RED"), false),
            (COLOR, ("RED", "Color.Shade.RED"), false),
            (COLOR, ("RED", "f().Color.RED"), false),
            (COLOR, ("RED", "\"RED\""), false),
            // Types that are no enum, or not certain.
            ("void m(int c) { switch (c) { $ } }", red, false),
            (
                "void m(String c) { switch (c) { $ } }",
                ("RED", "String.RED"),
                false,
            ),
            ("void m(Integer c) { switch (c) { $ } }", max, false),
            (
                "void m(java.lang.Integer c) { switch (c) { $ } }",
                max,
                false,
            ),
            ("void m() { var c = f(); switch (c) { $ } }", red, false),
            (
                "void m() { var c = f(); switch (c) { $ } }",
                ("RED", "var.RED"),
                false,
            ),
            ("void m(Color[] c) { switch (c) { $ } }", red, false),
            ("void m(Color c[]) { switch (c) { $ } }", red, false),
            ("void m() { Color c[] = f(); switch (c) { $ } }", red, false),
            ("void m(Color<A> c) { switch (c) { $ } }", red, false),
            // Selectors that are not certain.
            ("void m(Color d) { switch (c) { $ } }", red, false),
            ("void m(Color c) { switch (this.c) { $ } }", red, false),
            ("void m(Color c) { switch (c.get()) { $ } }", red, false),
            ("void m() { f(c -> { switch (c) { $ } }); }", red, false),
            (
                "void m() { f((c, d) -> { switch (c) { $ } }); }",
                red,
                false,
            ),
            ("void m() { switch (c) { $ } Color c = f(); }", red, false),
            (
                "void m() { { Color c = f(); } switch (c) { $ } }",
                red,
                false,
            ),
            (
                "void m() { for (Color c : cs) { } switch (c) { $ } }",
                red,
                false,
            ),
            (
                "void m(Color c) { f(new F() { int c; void g() { switch (c) { $ } } }); }",
                red,
                false,
            ),
            (
                "void m(Color c) { f(new F() { int c; { switch (c) { $ } } }); }",
                red,
                false,
            ),
            (
                "class A { Color c; void m() { switch (c) { $ } } }",
                red,
                false,
            ),
        ];
        for (shell, (one, two), want) in cases {
            for arrow in [":", " ->"] {
                let arm = |label: &str| format!("case {label}{arrow} a(); ");
                let base = shelled(shell, "");
                let (ours, theirs) = (shelled(shell, &arm(one)), shelled(shell, &arm(two)));
                for arms in [[one, two], [two, one]] {
                    let merged = shelled(shell, &arms.map(arm).concat());
                    let how = format!("{one} and {two} in {merged}");
                    let got = doubled(java(), [&base, &ours, &theirs], &merged);
                    assert_eq!(got, want, "{how}");
                    let got = doubled(java(), [&base, &theirs, &ours], &merged);
                    assert_eq!(got, want, "swapped, {how}");
                    // An input that has both already explains them.
                    assert!(!doubled(java(), [&merged; 3], &merged), "{how}");
                }
            }
        }
    }

    #[test]
    fn a_renamed_repeat_does_not_explain_a_new_one() {
        for arrow in [":", " ->"] {
            let arm = |name: &str| format!("case C {name} when {name}.big(){arrow} a(); ");
            let text = |first: &str, last: &str| {
                let old = [arm("c"), arm("d")].concat();
                format!("void m() {{ switch (x) {{ {first}{old}{last} }} }}")
            };
            let new = arm("e");
            let (base, ours, theirs) = (text("", ""), text(&new, ""), text("", &new));
            let merged = text(&new, &new);
            assert!(doubled(java(), [&base, &ours, &theirs], &merged));
            assert!(doubled(java(), [&base, &theirs, &ours], &merged));
            assert!(!doubled(java(), [&base; 3], &base));
        }
    }

    #[test]
    fn two_defaults_are_one_case() {
        let base = "void m() { switch (x) {} }";
        for merged in [
            "void m() { switch (x) { default: a(); case 1: default: b(); } }",
            "void m() { switch (x) { default -> a(); default -> b(); } }",
        ] {
            assert!(doubled(java(), [base; 3], merged), "{merged}");
        }
    }

    #[test]
    fn a_nested_switch_counts_by_itself() {
        let base = "void m() {}";
        for merged in [
            "void m() { switch (x) { case 1: switch (y) { case 1: } } }",
            "void m() { switch (x) { case 1 -> { switch (y) { case 1 -> a(); } } } }",
        ] {
            assert!(!doubled(java(), [base; 3], merged), "{merged}");
        }
    }
}
