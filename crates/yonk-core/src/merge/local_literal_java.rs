//! The keys of a Java `Map.of(...)` or `Map.ofEntries(...)` for
//! [`local_literal`](super) (bead yonk-hp5sc): both throw
//! `IllegalArgumentException: duplicate key` when a key is there twice, in a
//! static field as soon as the class loads.
//!
//! Only string, character and number literals and enum constants count as
//! keys. That a name is an enum constant can't be seen, so it goes by its
//! spelling: `Color.RED`, or `RED` alone in capitals.
//!
//! Another class than `java.util.Map` may be called `Map`, and only the file's
//! imports tell. So a plain `Map` is judged in a whole file only, not in a
//! member by itself: the merge asks about both.
//!
//! Known limits:
//! - Keys are compared as written. Two spellings of one value (`10` and `1_0`,
//!   `RED` and `Color.RED`) are not seen as one key.
//! - A top-level type looks the same with and without the rest of its file, so
//!   one that is merged as a single unit is judged as if nothing were
//!   imported. If its `Map` is another class, a repeat may conflict.
//! - A plain `Map` more than [`MAX_AROUND`] syntax nodes deep is not judged.

use super::{Entry, Key, Role, Rules};
use crate::parse::named_children;
use std::collections::HashSet;
use tree_sitter::Node;

pub(super) const RULES: Rules = Rules {
    open: &['('],
    // No class around a member: it would then look like a whole file.
    wraps: &[("", "")],
    entries,
};

/// How many nodes around a call are searched for its file: finding a node's
/// parent takes longer the deeper it is.
const MAX_AROUND: usize = 128;

/// How a class or method is named in a call.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Named {
    /// With its package: `java.util.Map`.
    InFull,
    /// By a name that an import may give another meaning.
    Plainly,
}

fn entries<'a>(node: Node, src: &'a str) -> Option<Vec<Entry<'a>>> {
    if node.kind() != "method_invocation" {
        return None;
    }
    let map = map_class(node.child_by_field_name("object")?, src)?;
    let args = arguments(node)?;
    // Each key, and whether it is that of a plain `entry(...)`.
    let keys: Vec<(Key, bool)> = match field(node, "name", src)? {
        "of" if args.len() % 2 == 0 => args
            .into_iter()
            .step_by(2)
            .filter_map(|k| Some((key(k, src)?, false)))
            .collect(),
        "ofEntries" => args.into_iter().filter_map(|e| entry(e, src)).collect(),
        _ => return None,
    };
    // Looking up the class is slow in a big file, so only for a repeat.
    let mut seen = HashSet::new();
    if keys.iter().all(|(key, _)| seen.insert(*key)) {
        return None;
    }
    if map == Named::Plainly && !map_is_java_util(node, src) {
        return None;
    }
    let plain_entry = keys.iter().any(|&(_, plain)| plain) && entry_is_java_util(node, src);
    Some(
        keys.into_iter()
            .filter(|&(_, plain)| !plain || plain_entry)
            .map(|(key, _)| (key, Role::Value))
            .collect(),
    )
}

/// How `class` names `Map`, or `None` if it is something else.
fn map_class(class: Node, src: &str) -> Option<Named> {
    let text = src.get(class.byte_range())?;
    match class.kind() {
        "identifier" if text == "Map" => Some(Named::Plainly),
        "field_access" if reads(text, "java.util.Map") => Some(Named::InFull),
        _ => None,
    }
}

/// Whether `text` is `want`, whitespace aside.
fn reads(text: &str, want: &str) -> bool {
    text.chars().filter(|c| !c.is_whitespace()).eq(want.chars())
}

fn field<'a>(node: Node, name: &str, src: &'a str) -> Option<&'a str> {
    src.get(node.child_by_field_name(name)?.byte_range())
}

/// The arguments of a call, without comments.
fn arguments(call: Node) -> Option<Vec<Node>> {
    let mut args = named_children(call.child_by_field_name("arguments")?);
    args.retain(|n| !n.is_extra());
    Some(args)
}

/// The key of an `entry(key, value)`, and whether `entry` stands alone, or
/// `None` for any other argument.
fn entry<'a>(call: Node, src: &'a str) -> Option<(Key<'a>, bool)> {
    if call.kind() != "method_invocation" || field(call, "name", src)? != "entry" {
        return None;
    }
    let object = call.child_by_field_name("object");
    if let Some(class) = object {
        map_class(class, src)?;
    }
    match arguments(call)?.as_slice() {
        [first, _] => Some((key(*first, src)?, object.is_none())),
        _ => None,
    }
}

/// The constant a key is, or `None` if that isn't certain. Two results are
/// equal only for equal keys: `"1"`, `'1'`, `1` and `1L` are four.
fn key<'a>(node: Node, src: &'a str) -> Option<Key<'a>> {
    let text = src.get(node.byte_range())?;
    match node.kind() {
        "string_literal" => named_children(node)
            .iter()
            .all(|part| part.kind() != "string_interpolation")
            .then_some(("string", text)),
        "character_literal" => Some(("character", text)),
        "unary_expression" if field(node, "operator", src)? == "-" => {
            let number = node.child_by_field_name("operand")?;
            is_number(number).then_some(("negative", src.get(number.byte_range())?))
        }
        "identifier" => {
            let constant = text.starts_with(|c: char| c.is_ascii_uppercase())
                && text
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_');
            constant.then_some(("name", text))
        }
        "field_access" => is_enum_constant(node, src)?.then_some(("name", text)),
        _ if is_number(node) => Some(("number", text)),
        _ => None,
    }
}

fn is_number(node: Node) -> bool {
    matches!(
        node.kind(),
        "decimal_integer_literal"
            | "hex_integer_literal"
            | "octal_integer_literal"
            | "binary_integer_literal"
            | "decimal_floating_point_literal"
            | "hex_floating_point_literal"
    )
}

/// Whether a `field_access` is spelled like a constant of a class:
/// `Color.RED` or `a.Color.RED`, names only.
fn is_enum_constant(access: Node, src: &str) -> Option<bool> {
    let upper = |name: Node| {
        let text = src.get(name.byte_range())?;
        Some(name.kind() == "identifier" && text.starts_with(char::is_uppercase))
    };
    let mut object = access.child_by_field_name("object")?;
    let class = match object.kind() {
        "field_access" => object.child_by_field_name("field")?,
        _ => object,
    };
    if !upper(access.child_by_field_name("field")?)? || !upper(class)? {
        return Some(false);
    }
    while object.kind() == "field_access" {
        object = object.child_by_field_name("object")?;
    }
    Some(object.kind() == "identifier")
}

/// What is around `node`, from the inside out to the top level of its file, or
/// `None` if the text shows only a member of a type.
fn file_around<'t>(node: Node<'t>) -> Option<Vec<Node<'t>>> {
    let mut around = vec![node];
    while around.len() <= MAX_AROUND {
        let at = *around.last()?;
        let parent = at.parent()?;
        around.push(parent);
        if parent.kind() == "program" {
            return is_top_level_type(at).then_some(around);
        }
    }
    None
}

fn is_type(node: Node) -> bool {
    matches!(
        node.kind(),
        "class_declaration"
            | "interface_declaration"
            | "enum_declaration"
            | "record_declaration"
            | "annotation_type_declaration"
    )
}

/// Whether a declaration that is directly in the text can be a type of a
/// file. One with these modifiers is a member of a type.
fn is_top_level_type(node: Node) -> bool {
    is_type(node)
        && named_children(node)
            .into_iter()
            .filter(|n| n.kind() == "modifiers")
            .all(|modifiers| {
                let mut cursor = modifiers.walk();
                let member = modifiers
                    .children(&mut cursor)
                    .any(|m| matches!(m.kind(), "static" | "private" | "protected"));
                !member
            })
}

/// Whether `body` is that of a type or file and declares a type `Map`.
fn declares_map(body: Node, src: &str) -> bool {
    (body.kind() == "program" || body.kind().ends_with("_body"))
        && named_children(body)
            .into_iter()
            .any(|n| is_type(n) && field(n, "name", src) == Some("Map"))
}

/// An import: whether it is static, its name, and whether `.*` follows.
struct Import {
    is_static: bool,
    name: String,
    all: bool,
}

/// The imports of the file that `around` ends with.
fn imports(around: &[Node], src: &str) -> Vec<Import> {
    around
        .last()
        .map_or_else(Vec::new, |&file| named_children(file))
        .into_iter()
        .filter(|n| n.kind() == "import_declaration")
        .filter_map(|import| {
            let mut cursor = import.walk();
            let is_static = import.children(&mut cursor).any(|n| n.kind() == "static");
            let parts = named_children(import);
            let name = parts
                .iter()
                .find(|n| matches!(n.kind(), "identifier" | "scoped_identifier"))?;
            let text = src.get(name.byte_range())?;
            Some(Import {
                is_static,
                name: text.chars().filter(|c| !c.is_whitespace()).collect(),
                all: parts.iter().any(|n| n.kind() == "asterisk"),
            })
        })
        .collect()
}

/// Whether a plain `Map` at `node` is `java.util.Map`, as far as its file
/// shows. False where the text is no whole file.
fn map_is_java_util(node: Node, src: &str) -> bool {
    let Some(around) = file_around(node) else {
        return false;
    };
    // A type `Map` of the file, or of a type around `node`, wins over imports.
    if around.iter().any(|&body| declares_map(body, src)) {
        return false;
    }
    let mut imports = imports(&around, src);
    imports.retain(|i| !i.is_static);
    // An import of the name wins over those of a whole package.
    if let Some(import) = imports.iter().find(|i| !i.all && i.name.ends_with(".Map")) {
        return import.name == "java.util.Map";
    }
    let mut packages = imports.iter().filter(|i| i.all).peekable();
    packages.peek().is_none() || packages.any(|i| i.name == "java.util")
}

/// Whether a plain `entry(...)` at `node` is that of `java.util.Map`, as far
/// as its file shows. False where the text is no whole file.
fn entry_is_java_util(node: Node, src: &str) -> bool {
    let Some(around) = file_around(node) else {
        return false;
    };
    let mut named = imports(&around, src);
    named.retain(|i| i.is_static && !i.all && i.name.ends_with(".entry"));
    named.is_empty() || named.iter().any(|i| i.name == "java.util.Map.entry")
}

#[cfg(test)]
mod tests {
    use super::super::doubled;
    use crate::Language;

    /// Whether a clean merge to `merged` is refused when no input has a map.
    fn refused(merged: &str) -> bool {
        let java = Language::from_name("java").expect("built in");
        doubled(java, ["class Z {}\n"; 3], merged)
    }

    /// `call` in a method of a file with `imports`.
    fn in_file(imports: &str, call: &str) -> String {
        format!("package a;\n{imports}\nclass A {{\n  void f() {{\n    g({call});\n  }}\n}}\n")
    }

    #[test]
    fn keys() {
        let cases = [
            (r#""n""#, r#""n""#, true),
            (r#""a\"b""#, r#""a\"b""#, true),
            ("\"\"\"\n  n\"\"\"", "\"\"\"\n  n\"\"\"", true),
            (r#""""#, r#""""#, true),
            ("'n'", "'n'", true),
            ("1", "1", true),
            ("1L", "1L", true),
            ("0x1F", "0x1F", true),
            ("017", "017", true),
            ("0b11", "0b11", true),
            ("1.5", "1.5", true),
            ("0x1p3", "0x1p3", true),
            ("-1", "- 1", true),
            ("-1.5", "-1.5", true),
            ("Color.RED", "Color.RED", true),
            ("a.b.Color.RED", "a.b.Color.RED", true),
            ("RED", "RED", true),
            ("DARK_RED2", "DARK_RED2", true),
            // Different keys.
            (r#""n""#, r#""m""#, false),
            (r#""1""#, "1", false),
            ("'1'", "1", false),
            (r#""n""#, "'n'", false),
            ("1", "1L", false),
            ("1", "-1", false),
            ("Color.RED", "Color.BLUE", false),
            (r#""RED""#, "RED", false),
            // Different spelling: a known limit.
            ("10", "1_0", false),
            ("RED", "Color.RED", false),
            // Not certain to be constant.
            ("n", "n", false),
            ("Red", "Red", false),
            ("x.n", "x.n", false),
            ("x.N", "x.N", false),
            ("this.N", "this.N", false),
            ("f().A.N", "f().A.N", false),
            ("f()", "f()", false),
            ("-x", "-x", false),
            ("+1", "+1", false),
            ("1 + 2", "1 + 2", false),
            ("(long) 1", "(long) 1", false),
            ("null", "null", false),
            ("true", "true", false),
        ];
        for (one, two, want) in cases {
            for call in [
                format!("Map.of({one}, 1, {two}, 9)"),
                format!("Map.ofEntries(entry({one}, 1), entry({two}, 9))"),
                format!("Map.ofEntries(Map.entry({one}, 1), java.util.Map.entry({two}, 9))"),
            ] {
                assert_eq!(refused(&in_file("", &call)), want, "{call}");
            }
        }
    }

    #[test]
    fn calls() {
        let cases = [
            ("Map.<String, Integer>of(\"n\", 1, \"n\", 9)", true),
            ("java.util.Map.of(\"n\", 1, \"n\", 9)", true),
            ("java\n.util\n.Map.of(\"n\", 1, \"n\", 9)", true),
            ("Map.of(/* a */ \"n\", // b\n 1, /* c */ \"n\", 9)", true),
            (
                "Map.ofEntries(/* a */ entry(\"n\", 1), // b\n entry(/* c */ \"n\", 9))",
                true,
            ),
            ("Map.of(\"m\", Map.of(\"n\", 1, \"n\", 9))", true),
            (
                "Map.ofEntries(x, entry(\"n\", 1), f(), entry(\"n\", 9))",
                true,
            ),
            // Values are no keys, nor are the keys of another map.
            ("Map.of(\"a\", \"n\", \"b\", \"n\")", false),
            ("Map.of(\"n\", Map.of(\"n\", 1))", false),
            // Not a list of pairs.
            ("Map.of(\"n\", 1, \"n\")", false),
            ("Map.of()", false),
            ("Map.ofEntries(entry(\"n\"), entry(\"n\"))", false),
            (
                "Map.ofEntries(entry(\"n\", 1, 2), entry(\"n\", 1, 2))",
                false,
            ),
            // Other methods and classes.
            ("Map.copyOf(\"n\", 1, \"n\", 9)", false),
            ("Map.ofEntries(pair(\"n\", 1), pair(\"n\", 9))", false),
            ("Map.ofEntries(E.entry(\"n\", 1), E.entry(\"n\", 9))", false),
            ("List.of(\"n\", 1, \"n\", 9)", false),
            ("x.Map.of(\"n\", 1, \"n\", 9)", false),
            ("of(\"n\", 1, \"n\", 9)", false),
        ];
        for (call, want) in cases {
            assert_eq!(refused(&in_file("", call)), want, "{call}");
        }
    }

    const PLAIN: &str = "Map.of(\"n\", 1, \"n\", 9)";
    const FULL: &str = "java.util.Map.of(\"n\", 1, \"n\", 9)";

    #[test]
    fn imports_tell_which_map_it_is() {
        let cases = [
            ("", true),
            ("import java.util.Map;", true),
            ("import java.util.*;", true),
            ("import java.util.List;", true),
            ("import java.util.*; import b.*;", true),
            ("import b.*; import java.util.Map;", true),
            ("import static b.C.*;", true),
            ("import static b.C.Map;", true),
            ("import b.HashMap;", true),
            ("import b.Map;", false),
            ("import b.*;", false),
            ("import b.Map; import java.util.*;", false),
        ];
        for (imports, want) in cases {
            assert_eq!(refused(&in_file(imports, PLAIN)), want, "{imports}");
            assert!(refused(&in_file(imports, FULL)), "{imports}");
        }
    }

    #[test]
    fn a_map_of_the_file_is_another_class() {
        for text in [
            format!("class A {{ Object m = {PLAIN}; }}\nclass Map {{}}\n"),
            format!("class A {{ Object m = {PLAIN}; interface Map {{}} }}\n"),
            format!("class A {{ record Map() {{}} class B {{ Object m = {PLAIN}; }} }}\n"),
        ] {
            assert!(!refused(&text), "{text}");
            assert!(refused(&text.replace(PLAIN, FULL)), "{text}");
        }
        // Out of scope at the call.
        let text = format!("class A {{ Object m = {PLAIN}; }}\nclass B {{ class Map {{}} }}\n");
        assert!(refused(&text));
    }

    #[test]
    fn imports_tell_which_entry_it_is() {
        for map in ["Map", "java.util.Map"] {
            let call = format!("{map}.ofEntries(entry(\"n\", 1), entry(\"n\", 9))");
            for (imports, want) in [
                ("", true),
                ("import static java.util.Map.entry;", true),
                ("import static java.util.Map.*;", true),
                ("import static b.C.entry;", false),
                (
                    "import static b.C.entry; import static java.util.Map.entry;",
                    true,
                ),
            ] {
                assert_eq!(refused(&in_file(imports, &call)), want, "{imports} {call}");
            }
        }
    }

    #[test]
    fn a_member_alone_does_not_show_its_imports() {
        for shell in [
            "static final Object M = $;\n",
            "  void f() {\n    g($);\n  }\n",
            "}\n\n  void f() {\n    g($);\n  }\n",
            "private class B { Object m = $; }\n",
            "protected class B { Object m = $; }\n",
            "public static class B { Object m = $; }\n",
        ] {
            assert!(!refused(&shell.replace('$', PLAIN)), "{shell}");
            assert!(refused(&shell.replace('$', FULL)), "{shell}");
            let entries = "java.util.Map.ofEntries(entry(\"n\", 1), entry(\"n\", 9))";
            assert!(!refused(&shell.replace('$', entries)), "{shell}");
        }
    }

    #[test]
    fn what_cannot_be_read_is_not_judged() {
        assert!(!refused(&format!("class A {{ Object m = ( {PLAIN}; }}")));
        assert!(!refused("class A { Object m = Map.of(\"n\", 1, \"n\", ; }"));
        assert!(!refused("Map"));
        assert!(!refused(""));
    }

    #[test]
    fn deep_nesting_is_bounded() {
        let nested = |depth: usize| {
            let (open, close) = ("Map.of(\"m\", ".repeat(depth), ")".repeat(depth));
            in_file("", &format!("{open}{PLAIN}{close}"))
        };
        assert!(refused(&nested(40)));
        assert!(!refused(&nested(super::MAX_AROUND)));
        // A repeat at every level: no panic, and no long search for each.
        let open = "Map.of(\"n\", 1, \"n\", ".repeat(200);
        let text = in_file("", &format!("{open}1{}", ")".repeat(200)));
        assert!(refused(&text));
    }

    #[test]
    fn repeats_of_the_inputs_are_explained() {
        let java = Language::from_name("java").expect("built in");
        let one = in_file("", PLAIN);
        let none = in_file("", "Map.of()");
        assert!(!doubled(java, [&one, &one, &one], &one));
        assert!(!doubled(java, [&none, &one, &none], &one));
        assert!(doubled(java, [&none, &none, &none], &one));
    }
}
