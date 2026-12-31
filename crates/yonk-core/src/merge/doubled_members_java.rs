//! A name that both sides added to one Java list, at different places (bead
//! yonk-vd101).
//!
//! ```java
//! class T { // ours renamed it from S
//!     int n; // ours
//!     int b;
//!     String n; // theirs
//! }
//! ```
//!
//! The fields of a class are units of their own, so the entity merge sees
//! both. When a side renames the class, the merge falls back to lines, which
//! keeps both. The components of a record, the elements of an annotation type
//! and the arguments of an annotation are always merged by lines. Java
//! compiles none of the results.
//!
//! Like `go_struct_fields`, [`doubled`] matches no lists between versions: it
//! asks whether more lists of a clean result repeat a name than the inputs
//! explain. It can only refuse a clean result, never make one, and text that
//! doesn't parse is not judged.
//!
//! Methods never count (`doubled_methods` looks at those): overloads share a
//! name on purpose, and so may a field and a method. The constants of an `enum` are not checked yet.

use super::local_cases_java;
use crate::parse::{named_children, parse_with_tree};
use crate::Language;
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

/// What a name is in its list (a field and an element may share one), and the
/// name.
type Key<'a> = (&'static str, &'a str);

/// How many lists hold each name more than once.
type Repeats = HashMap<(&'static str, String), usize>;

/// Whether the clean merge `merged` of `texts` (`[base, ours, theirs]`: one
/// unit or whole files) has a name twice in a list where no input does.
pub(super) fn doubled(lang: Language, texts: [&str; 3], merged: &str) -> bool {
    #[cfg(test)]
    if super::stand_in("doubled_members_java", merged) {
        return true;
    }
    if lang.name() != "java" || !may_repeat(merged) {
        return false;
    }
    // The inputs are parsed only when there is a repeat to explain.
    let Some(found) = repeats(lang, merged).filter(|f| !f.is_empty()) else {
        return false;
    };
    let [Some(base), Some(ours), Some(theirs)] = texts.map(|t| repeats(lang, t)) else {
        return false;
    };
    found.iter().any(|(key, &n)| {
        let count = |m: &Repeats| m.get(key).copied().unwrap_or(0);
        n > (count(&ours) + count(&theirs)).saturating_sub(count(&base))
    })
}

/// Words that a name can follow without being declared: `return n;`,
/// `throws A, B`.
pub(super) const NOT_A_TYPE: [&str; 15] = [
    "assert",
    "break",
    "case",
    "continue",
    "default",
    "do",
    "else",
    "extends",
    "implements",
    "instanceof",
    "return",
    "super",
    "throw",
    "throws",
    "yield",
];

/// Words that can stand between another word and an `@` and are no names:
/// `private final @A int n;`.
const MODIFIERS: [&str; 7] = [
    "abstract",
    "final",
    "private",
    "protected",
    "public",
    "static",
    "volatile",
];

/// What `may_repeat` knows of a bracket that is open.
#[derive(Default)]
struct Open<'a> {
    /// Whether it is a `(`.
    paren: bool,
    /// Whether a `,` can go on with a declaration (`int a, n;`), or, in a
    /// `(`, an annotation with its name (`int... @A(1) n`).
    declaring: bool,
    /// The names directly in it.
    seen: HashSet<&'a str>,
}

/// Whether one bracket of `text` declares a name twice, as far as its tokens
/// tell: if not, `text` is not parsed. Java lets no block, parameter list or
/// loop header do so either, so this needn't know which brackets are lists. A
/// name too many costs a parse, one too few a wrong clean merge.
fn may_repeat(text: &str) -> bool {
    let elements = text.contains("@interface");
    // A unit can close brackets it didn't open, so the first is never popped.
    let mut outer: Vec<Open> = Vec::new();
    let mut open = Open::default();
    let mut previous = "";
    let mut rest = text;
    loop {
        let Some(token) = next_token(&mut rest) else {
            return true;
        };
        match token {
            "" => return false,
            "(" | "[" | "{" => {
                let inner = Open {
                    paren: token == "(",
                    ..Open::default()
                };
                outer.push(std::mem::replace(&mut open, inner));
            }
            ")" | "]" | "}" => {
                if let Some(around) = outer.pop() {
                    open = around;
                }
            }
            ";" => open.declaring = false,
            "..." => open.declaring = true,
            _ if is_name(token) => {
                let Some(next) = after_name(rest) else {
                    return true;
                };
                let after_type = matches!(previous, ">" | "]" | "...")
                    || (previous.starts_with(is_word) && !NOT_A_TYPE.contains(&previous));
                let goes_on = open.declaring && previous == if open.paren { ")" } else { "," };
                let declared = (after_type || goes_on)
                    && match next {
                        ";" | "," | "=" | ")" => true,
                        // `int n @A [];`
                        "@" => !MODIFIERS.contains(&token),
                        // An element of an annotation type.
                        "()" => elements,
                        _ => false,
                    };
                open.declaring |= declared && !open.paren;
                // `@A(n = 1)`
                let key = open.paren && matches!(previous, "(" | ",") && next == "=";
                if (declared || key) && !open.seen.insert(token) {
                    return true;
                }
            }
            _ => {}
        }
        previous = token;
    }
}

/// The token after a name, without the `[]` of an old-style array: `()` for
/// an empty list with no body after it. `None` as for [`next_token`].
fn after_name(mut rest: &str) -> Option<&str> {
    loop {
        let token = next_token(&mut rest)?;
        match token {
            "[" if next_token(&mut rest)? == "]" => {}
            "(" if next_token(&mut rest)? == ")" => {
                let has_body = next_token(&mut rest)? == "{";
                return Some(if has_body { token } else { "()" });
            }
            _ => return Some(token),
        }
    }
}

/// Takes the next token off `rest`, past space and comments: a word or number,
/// `->`, `==`, `...`, the opening quote of a literal, or one character. It is
/// empty at the end, and `None` if a literal or comment can't be read.
pub(super) fn next_token<'a>(rest: &mut &'a str) -> Option<&'a str> {
    loop {
        *rest = rest.trim_start();
        if let Some(comment) = rest.strip_prefix("//") {
            *rest = comment.split_once('\n').map_or("", |(_, after)| after);
        } else if let Some(comment) = rest.strip_prefix("/*") {
            *rest = comment.split_once("*/")?.1;
        } else {
            break;
        }
    }
    for quote in ["\"\"\"", "\"", "'"] {
        if let Some(literal) = rest.strip_prefix(quote) {
            *rest = after_literal(literal, quote)?;
            return Some(quote);
        }
    }
    let len = match rest.chars().next() {
        None => 0,
        Some(c) if is_word(c) => rest.find(|c| !is_word(c)).unwrap_or(rest.len()),
        Some(c) => ["->", "==", "..."]
            .iter()
            .find(|s| rest.starts_with(**s))
            .map_or(c.len_utf8(), |s| s.len()),
    };
    let (token, after) = rest.split_at(len);
    *rest = after;
    Some(token)
}

/// What follows a literal whose opening `quote` was just read. `None` if it
/// has no end, or code in it (`\{`).
fn after_literal<'a>(mut text: &'a str, quote: &str) -> Option<&'a str> {
    let first = quote.chars().next()?;
    loop {
        text = text.get(text.find(['\\', first])?..)?;
        if let Some(after) = text.strip_prefix(quote) {
            return Some(after);
        }
        let mut chars = text.chars();
        if chars.next() == Some('\\') && chars.next()? == '{' {
            return None;
        }
        text = chars.as_str();
    }
}

fn is_word(c: char) -> bool {
    match c {
        '_' | '$' => true,
        _ if c.is_ascii() => c.is_ascii_alphanumeric(),
        // No operator is outside ASCII, so what is there belongs to a name.
        _ => !c.is_whitespace(),
    }
}

fn is_name(token: &str) -> bool {
    token.starts_with(|c| is_word(c) && !c.is_ascii_digit())
}

/// For each name that a list of `text` repeats, how many lists do. `None` if
/// `text` parses in none of the wraps.
fn repeats(lang: Language, text: &str) -> Option<Repeats> {
    // A unit can start with the end of the block above it.
    let text = text.trim_start_matches(|c: char| c.is_whitespace() || "})];,".contains(c));
    let wraps = local_cases_java::RULES.wraps;
    wraps.iter().find_map(|(before, after)| {
        let wrapped = [before, text, after].concat();
        let parsed = parse_with_tree(lang, &wrapped).ok()?;
        let mut out = Repeats::new();
        let mut work = vec![parsed.tree.root_node()];
        while let Some(node) = work.pop() {
            let mut seen = HashSet::new();
            let again: HashSet<Key> = names(node, &wrapped)
                .into_iter()
                .filter(|&key| key.1 != "_" && !seen.insert(key))
                .collect();
            for (kind, name) in again {
                *out.entry((kind, name.to_owned())).or_insert(0) += 1;
            }
            work.extend(named_children(node));
        }
        Some(out)
    })
}

/// The names that `node` declares, if it is a list whose names must differ. A
/// nested type is a list of its own.
fn names<'a>(node: Node, src: &'a str) -> Vec<Key<'a>> {
    let is_list = match node.kind() {
        "class_body"
        | "interface_body"
        | "annotation_type_body"
        | "enum_body_declarations"
        | "annotation_argument_list" => true,
        // Those of a method are left to the compiler.
        "formal_parameters" => node
            .parent()
            .is_some_and(|p| p.kind() == "record_declaration"),
        _ => false,
    };
    let mut out = Vec::new();
    if !is_list {
        return out;
    }
    let mut add = |kind, name: Option<Node>| {
        out.extend(name.and_then(|n| Some((kind, src.get(n.byte_range())?))));
    };
    for item in named_children(node) {
        match item.kind() {
            "field_declaration" | "constant_declaration" => {
                // `int a, n;` has two.
                for d in item.children_by_field_name("declarator", &mut item.walk()) {
                    add("field", d.child_by_field_name("name"));
                }
            }
            "annotation_type_element_declaration" => {
                add("element", item.child_by_field_name("name"));
            }
            "formal_parameter" => add("component", item.child_by_field_name("name")),
            "spread_parameter" => {
                let declarator = named_children(item)
                    .into_iter()
                    .find(|n| n.kind() == "variable_declarator");
                add(
                    "component",
                    declarator.and_then(|d| d.child_by_field_name("name")),
                );
            }
            "element_value_pair" => add("key", item.child_by_field_name("key")),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::assert_asked;
    use super::*;

    fn java() -> Language {
        Language::from_name("java").unwrap()
    }

    /// Whether `text` is refused, with `$` replaced by the entries of base,
    /// ours, theirs and the merge of both.
    fn filled(text: &str, [first, b, last]: [&str; 3]) -> bool {
        let [b, o, t, m] = [
            b.to_owned(),
            [first, b].concat(),
            [b, last].concat(),
            [first, b, last].concat(),
        ]
        .map(|entries| text.replace('$', &entries));
        doubled(java(), [&b, &o, &t], &m)
    }

    const FIELDS: [&str; 3] = ["int n;\n", "int b;\n", "String n;\n"];
    const KEYS: [&str; 3] = ["n = 1,\n", "b = 2,\n", "n = 3,\n"];
    const PARTS: [&str; 3] = ["int n,\n", "int b,\n", "String n,\n"];

    #[test]
    fn a_name_twice_in_each_list() {
        for (text, entries) in [
            // Whole files, and units that parse in each wrap.
            ("package p;\n\nclass S {\n$}\n", FIELDS),
            ("class S {\n$", FIELDS),
            ("}\n\nclass S {\n$}\n", FIELDS),
            ("class O {\n  static class S {\n$  }\n}\n", FIELDS),
            ("class O {\n  Object o = new Object() {\n$  };\n}\n", FIELDS),
            (
                "class O {\n  void f() {\n  class S {\n$  }\n  }\n}\n",
                FIELDS,
            ),
            ("void f() {\n  class S {\n$  }\n}\n", FIELDS),
            ("enum S {\n  A, B;\n$}\n", FIELDS),
            (
                "interface S {\n$}\n",
                ["int n = 1;", "int b = 2;", "long n = 3;"],
            ),
            (
                "@interface S {\n$}\n",
                ["int n = 1;", "int b = 2;", "long n = 3;"],
            ),
            (
                "@interface S {\n$}\n",
                ["int n();", "int b();", "long n() default 3;"],
            ),
            ("record S(\n$int z) {}\n", PARTS),
            ("record S(\n$int z) {\n", PARTS),
            ("record S($) {}\n", ["int n, ", "int b", ", int... n"]),
            (
                "record S(int b$) {}\n",
                [", int n", ", int c", ", @A(1) int n"],
            ),
            ("@A(\n$z = 1)\nclass S {}\n", KEYS),
            ("@A(\n$z = 1)\nclass S {\n", KEYS),
            ("@A(\n$z = 1)\nvoid f() {}\n", KEYS),
            ("@A(\n$z = 1)\nS(int a) {\n  this.a = a;\n}\n", KEYS),
            ("@A(\n$z = 1)\nRED(1) {\n  void f() {}\n},\n", KEYS),
            ("@A($)\nclass S {}\n", ["n = 1, ", "b = 2", ", n = 3"]),
            ("@A(@B(\n$z = 1))\nclass S {}\n", KEYS),
            // How a field can be written.
            (
                "class S {\n$}\n",
                ["int a, n;\n", "int b;\n", "int n = 2, c;\n"],
            ),
            ("class S {\n$}\n", ["int n[];\n", "", "final int n = 2;\n"]),
            (
                "class S {\n$}\n",
                ["int /* c */ n /* c */;\n", "", "int // c\n n // c\n;\n"],
            ),
            (
                "class S {\n$}\n",
                ["int \u{fc}\u{304};\n", "", "long \u{fc}\u{304};\n"],
            ),
        ] {
            assert!(filled(text, entries), "{text} {entries:?}");
            let crlf = entries.map(|e| e.replace('\n', "\r\n"));
            let crlf = crlf.each_ref().map(String::as_str);
            assert!(filled(&text.replace('\n', "\r\n"), crlf), "CRLF: {text}");
        }
    }

    #[test]
    fn what_is_no_repeat_is_left_alone() {
        for merged in [
            "",
            "class S { int n; int m; }",
            "class S { int n; int N; }",
            "class S { void n(int a) {} void n(long a) {} }",
            "class S { int n; int n() { return n; } }",
            "class S { S(int n) { this.n = n; } S(long n) { this.n = n; } int n; }",
            "class S { void f(int n) {} void g(int n) { int m = n; } }",
            "class S { int n; } class T { int n; }",
            "class S { int n; class T { int n; } }",
            "class S { int n; Object o = new Object() { int n; }; }",
            "@A(n = 1) class S { @A(n = 1) int b; }",
            "@A(n = 1, b = @B(n = 1)) class S {}",
            "record S(int n) { static int m; S(int n, int m) { this(n); } }",
            "@interface S { int n = 1; int n(); }",
            // Not checked yet.
            "enum S { N, N; }",
            // What can't be read.
            "class S { int n; int n; ) }",
        ] {
            assert!(!doubled(java(), ["", "", ""], merged), "{merged}");
        }
        let twice = "class S { int n; int n; }";
        assert!(doubled(java(), ["", "", ""], twice));
        assert!(!doubled(Language::TypeScript, ["", "", ""], twice));
        // An input that can't be read explains nothing: no judgement.
        for i in 0..3 {
            let mut texts = [""; 3];
            texts[i] = "class S { int n; ) }";
            assert!(!doubled(java(), texts, twice), "{i}");
        }
    }

    #[test]
    fn repeats_of_the_inputs_are_explained() {
        let once = "class S { int n; }";
        let twice = "class S { int n; int n; }";
        let both = "class S { int n; int n; } class T { int n; int n; }";
        for (texts, merged, want) in [
            ([twice, twice, twice], twice, false),
            ([once, twice, once], twice, false),
            ([once, once, twice], twice, false),
            ([once, twice, twice], twice, false),
            ([once, once, once], twice, true),
            // Both sides removed it.
            ([twice, once, once], twice, true),
            ([twice, twice, twice], both, true),
            ([once, twice, once], both, true),
        ] {
            assert_eq!(doubled(java(), texts, merged), want, "{texts:?} {merged}");
        }
    }

    #[test]
    fn the_sign_of_a_repeat() {
        for (text, want) in [
            ("", false),
            ("int n; int m;", false),
            ("int n; long n;", true),
            ("int n = 1; int n;", true),
            ("int n[]; int a, n;", true),
            ("int n [ ] []; int[] n;", true),
            ("int n @A [] = x; List<A> n;", true),
            ("int a = f(1, 2), n; int n;", true),
            ("Object a = new X() { int b; }, n; int n;", true),
            ("(int n, int... n)", true),
            ("(int n, int ... n)", true),
            ("(int n, int... @A(1) n)", true),
            ("(final int n, @A(1) int n)", true),
            ("@A(n = 1, n = 2)", true),
            ("@A(n /* c */ = 1, n = 2)", true),
            ("int n // c\n; int n;", true),
            ("int // a =\n n; int // return\n n;", true),
            ("int /* ( { */ n; int n;", true),
            ("} int n; } int n;", true),
            // The brackets and quotes in a literal are no code.
            ("int n = '\\''; char c = '{'; int n;", true),
            ("int n = \"\\\"{\"; int n;", true),
            ("String n = \"\"\"\n \" \\\"\"\" {\n\"\"\"; int n;", true),
            ("String s = \"int n; int n;\";", false),
            ("// int n; int n;\n/* int n; int n; */", false),
            // What can't be read is left to the parser.
            ("int a = \"", true),
            ("int a = '", true),
            ("int a; /* ", true),
            ("f(\"\\{g()}\");", true),
            // Lists of their own.
            ("class S { int n; } class T { int n; }", false),
            ("void f(int n) {} void g(int n) {}", false),
            ("{ int n = 1; } { int n = 2; }", false),
            ("@A(n = 1) @B(n = 2)", false),
            // Values, types and calls.
            ("n == 1; n == 2;", false),
            ("int n = 1; n = 2; n = 3;", false),
            ("if (a) n = 1; else n = 2; if (b) c(); else n = 3;", false),
            ("a = n; b = n; a[0] = n; b[n] = n;", false),
            ("return n; return n; throw n; throw n;", false),
            ("case 1 -> n; case 2 -> n;", false),
            ("a.n; b.n; a. n;", false),
            ("f(n); g(n, 1); f(a, n, n);", false),
            ("private final int[] a; private final int[] b;", false),
            ("private final @A int a; private final @A int b;", false),
            ("Map<A, B, C> a; Map<A, B, C> b;", false),
            ("void f() throws E; void g() throws E, F;", false),
            (
                "class A implements I, J {} class B implements I, J {}",
                false,
            ),
            ("int[] a = {n, n, n};", false),
            ("return 1; return 1; f(1, 1);", false),
            ("n(); n();", false),
            ("int n(); int n(int a);", false),
            ("@interface A { int n(); long n(); }", true),
            (
                "@interface A {} class S { int n; int n() { return n; } }",
                false,
            ),
            (
                "@interface A { int n() default X; int m() default X; }",
                false,
            ),
        ] {
            assert_eq!(may_repeat(text), want, "{text}");
        }
    }

    #[test]
    fn only_a_text_with_the_sign_is_parsed() {
        let parses = |merged: &str| {
            let count = || crate::parse::CACHED_PARSES.with(|n| n.get());
            let before = count();
            assert!(!doubled(java(), [merged; 3], merged), "{merged}");
            count() - before
        };
        for text in [
            "class S {\n  int a() { return 1; }\n  int b() { return 1; }\n}\n",
            "interface S { void f(int id); void g(int id); }",
            "class S {\n  void f(int id) { h(id); }\n  void g(int id) { h(id); }\n}\n",
            "void f() {\n  int i = 0;\n  i = 1;\n}\n",
            "void f() {\n  for (int i = 0; i < 3; i++) g(i);\n  for (int i = 0; i < 4; i++) g(i);\n}\n",
            // Lists without a repeat.
            "class S { int a; int b; }",
            "class S { int n; void f(int n) {} }",
        ] {
            assert_eq!(parses(text), 0, "{text}");
        }
        // A field and an element may share a name: the inputs are still not
        // parsed.
        assert_eq!(parses("@interface S { int n = 1; int n(); }"), 1);
    }

    #[test]
    fn renamed_container() {
        let base = "\
enum Kind {
    ALPHA,
    BRAVO,
    DELTA,
    GAMMA,
    KAPPA,
    OMEGA,
    SIGMA,
    THETA,
}
";
        let ours = base
            .replace("ALPHA,\n", "ALPHA,\n    TWICE,\n")
            .replace("Kind", "Renamed");
        let theirs = base.replace("THETA,\n", "THETA,\n    TWICE(2),\n");
        assert_asked(
            "doubled_members_java",
            "TWICE",
            "F.java",
            [base, &ours, &theirs],
        );
    }

    #[test]
    fn list_in_function() {
        let base = "\
class F {
    void f() {
        enum Kind {
            ALPHA,
            BRAVO,
            DELTA,
            GAMMA,
            KAPPA,
            OMEGA,
            SIGMA,
            THETA,
        }
    }
}
";
        let ours = base.replace("ALPHA,\n", "ALPHA,\n            TWICE,\n");
        let theirs = base.replace("THETA,\n", "THETA,\n            TWICE(2),\n");
        assert_asked(
            "doubled_members_java",
            "TWICE",
            "F.java",
            [base, &ours, &theirs],
        );
    }
}
