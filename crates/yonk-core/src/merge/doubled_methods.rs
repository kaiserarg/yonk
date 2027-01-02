//! A method that both sides added to one Java or C# type, at different places.
//!
//! ```csharp
//! class A {
//!     void F(string a) { } // ours
//!     void F(int a) { }
//!     A() { }
//!     void F(string b) { } // theirs
//! }
//! ```
//!
//! Overloads share a name on purpose, so the entity merge tells them apart by
//! their order and keeps both. The compiler goes by the signature: the name
//! and the types of the parameters. It takes no two of the same, whatever the
//! parameters are called and the method returns.
//!
//! Like `doubled_members_java` and `doubled_members_csharp`, which look at the
//! other members, [`doubled`] matches no lists between versions: it asks
//! whether more types of a clean result repeat a signature than the inputs
//! explain. It can only refuse a clean result, never make one, and text that
//! doesn't parse is not judged.
//!
//! Types are compared as they are written, past what the compiler ignores: type
//! arguments in Java, which erases them, and in C# the names in a tuple and
//! the `?` of a `string`. Two spellings of one type that take an import to see
//! through (`Entry` and `Map.Entry`, `string` and `String`) still pass for two.

use super::doubled_csharp::{self, Rule};
use super::doubled_members_csharp::{self as csharp, plain, together, Tokens};
use super::{doubled_members_java as java, local_cases_java};
use crate::parse::{named_children, parse_with_tree};
use crate::Language;
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

/// How many types hold each signature more than once.
type Repeats = HashMap<String, usize>;

/// Whether the clean merge `merged` of `texts` (`[base, ours, theirs]`: one
/// unit or whole files) has a method twice in a type where no input does.
pub(super) fn doubled(lang: Language, texts: [&str; 3], merged: &str) -> bool {
    #[cfg(test)]
    if super::stand_in("doubled_methods", merged) {
        return true;
    }
    match lang.name() {
        "java" => may_repeat(true, merged) && unexplained(lang, texts, merged),
        "csharp" => doubled_csharp::doubled(lang, &[Rule::Method], texts, merged),
        _ => false,
    }
}

fn unexplained(lang: Language, texts: [&str; 3], merged: &str) -> bool {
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

/// For each signature that a type of `text` repeats, how many types do. `None`
/// if `text` parses in none of the wraps.
fn repeats(lang: Language, text: &str) -> Option<Repeats> {
    // A unit can start with the end of the block above it.
    let text = text.trim_start_matches(|c: char| c.is_whitespace() || "})];,".contains(c));
    local_cases_java::RULES
        .wraps
        .iter()
        .find_map(|(before, after)| {
            let wrapped = [before, text, after].concat();
            let parsed = parse_with_tree(lang, &wrapped).ok()?;
            let mut out = Repeats::new();
            let mut work = vec![parsed.tree.root_node()];
            while let Some(node) = work.pop() {
                let children = named_children(node);
                let signatures = match node.kind() {
                    "class_body" | "interface_body" | "enum_body_declarations" => children
                        .iter()
                        .filter_map(|&item| {
                            Some((java_signature(item, &wrapped)?, item.start_byte()))
                        })
                        .collect(),
                    _ => Vec::new(),
                };
                for key in csharp::twice(together(node, &wrapped, signatures)) {
                    *out.entry(key).or_insert(0) += 1;
                }
                work.extend(children);
            }
            Some(out)
        })
}

/// Whether a type of the C# code `text` may have two methods of one name.
pub(super) fn csharp_may_repeat(text: &str) -> bool {
    may_repeat(false, text)
}

/// The signatures that `node` has more than once, if it is the body of a type of
/// `src`, which is C#.
pub(super) fn csharp_repeated(node: Node, src: &str) -> Vec<(&'static str, String)> {
    if node.kind() != "declaration_list" {
        return Vec::new();
    }
    let items = named_children(node).into_iter();
    let signatures =
        items.filter_map(|item| Some((csharp_signature(item, src)?, item.start_byte())));
    let twice = csharp::twice(together(node, src, signatures.collect()));
    twice.into_iter().map(|key| ("method", key)).collect()
}

/// The type parameters that `item` declares: their names, and in Java the
/// first bound of each.
fn type_parameters<'t, 's>(item: Node<'t>, src: &'s str) -> Vec<(&'s str, Option<Node<'t>>)> {
    let list = item.child_by_field_name("type_parameters");
    let parameters = list.map(named_children).unwrap_or_default().into_iter();
    parameters
        .filter(|p| p.kind() == "type_parameter")
        .filter_map(|p| {
            let children = named_children(p);
            let name = children
                .iter()
                .find(|n| matches!(n.kind(), "type_identifier" | "identifier"))?;
            let bound = children.iter().find(|n| n.kind() == "type_bound");
            let bound = bound.and_then(|&b| {
                let mut types = named_children(b).into_iter();
                types.find(|n| !n.is_extra())
            });
            Some((plain(src.get(name.byte_range())?), bound))
        })
        .collect()
}

/// The signature of a Java method or constructor, after erasure.
fn java_signature(item: Node, src: &str) -> Option<String> {
    let mut out = match item.kind() {
        "method_declaration" => {
            let name = item.child_by_field_name("name")?;
            format!("{}(", src.get(name.byte_range())?)
        }
        "constructor_declaration" => "constructor (".to_owned(),
        _ => return None,
    };
    let variables = type_parameters(item, src);
    for p in named_children(item.child_by_field_name("parameters")?) {
        let children = named_children(p);
        match p.kind() {
            "formal_parameter" => {
                java_type(p.child_by_field_name("type")?, src, &variables, &mut out)?;
                // `int a[]`
                if let Some(dimensions) = p.child_by_field_name("dimensions") {
                    java_type(dimensions, src, &variables, &mut out)?;
                }
            }
            "spread_parameter" => {
                let of = children.iter().find(|n| {
                    !n.is_extra()
                        && !matches!(n.kind(), "modifiers" | "annotation" | "marker_annotation")
                })?;
                java_type(*of, src, &variables, &mut out)?;
                // `int...` is an `int[]`.
                out.push_str("[ ] ");
            }
            // `S this` is no parameter.
            _ => continue,
        }
        out.push(',');
    }
    Some(out)
}

/// Writes the erasure of a type to `out`.
fn java_type(
    of: Node,
    src: &str,
    variables: &[(&str, Option<Node>)],
    out: &mut String,
) -> Option<()> {
    let mut work = vec![of];
    // A bound can be another variable, but none of them comes twice.
    let mut left = variables.len();
    while let Some(node) = work.pop() {
        if node.is_extra()
            || matches!(
                node.kind(),
                "type_arguments" | "annotation" | "marker_annotation"
            )
        {
            continue;
        }
        if node.child_count() > 0 {
            push_children(&mut work, node);
            continue;
        }
        let text = src.get(node.byte_range())?;
        let in_path = || {
            node.parent()
                .is_some_and(|p| p.kind() == "scoped_type_identifier")
        };
        match variables.iter().find(|(name, _)| *name == text) {
            Some((_, bound)) if node.kind() == "type_identifier" && !in_path() => match bound {
                Some(bound) if left > 0 => {
                    left -= 1;
                    work.push(*bound);
                }
                _ => out.push_str("Object "),
            },
            _ => {
                out.push_str(text);
                out.push(' ');
            }
        }
    }
    Some(())
}

/// Puts the children of `node` on a stack, the first on top.
fn push_children<'t>(work: &mut Vec<Node<'t>>, node: Node<'t>) {
    let from = work.len();
    work.extend(node.children(&mut node.walk()));
    if let Some(added) = work.get_mut(from..) {
        added.reverse();
    }
}

/// The signature of a C# method, constructor, finalizer, indexer or operator.
fn csharp_signature(item: Node, src: &str) -> Option<String> {
    let children = named_children(item);
    let text = |n: Node| src.get(n.byte_range());
    let has = |modifier: &str| {
        children
            .iter()
            .any(|&n| n.kind() == "modifier" && text(n) == Some(modifier))
    };
    let variables: Vec<_> = type_parameters(item, src)
        .into_iter()
        .map(|(name, _)| (name, is_value(name, &children, src)))
        .collect();
    let mut out = String::new();
    // `void I.F()` is no other than `void I . F()`.
    if let Some(&of) = children
        .iter()
        .find(|n| n.kind() == "explicit_interface_specifier")
    {
        out.extend(text(of)?.split_whitespace());
        out.push('.');
    }
    match item.kind() {
        "method_declaration" => {
            out.push_str(plain(text(item.child_by_field_name("name")?)?));
            if !variables.is_empty() {
                out.push_str(&format!("<{}>", variables.len()));
            }
        }
        // `static A()` stands beside `A()`.
        "constructor_declaration" if has("static") => out.push_str("static constructor "),
        "constructor_declaration" => out.push_str("constructor "),
        "destructor_declaration" => out.push_str("finalizer "),
        "indexer_declaration" => out.push_str("this "),
        "operator_declaration" => {
            out.push_str("operator ");
            // `operator checked +` stands beside `operator +`.
            if item
                .children(&mut item.walk())
                .any(|n| n.kind() == "checked")
            {
                out.push_str("checked ");
            }
            out.push_str(text(item.child_by_field_name("operator")?)?);
        }
        "conversion_operator_declaration" => {
            out.push_str("operator ");
            if item
                .children(&mut item.walk())
                .any(|n| n.kind() == "checked")
            {
                out.push_str("checked ");
            }
            csharp_type(item.child_by_field_name("type")?, src, &variables, &mut out)?;
        }
        _ => return None,
    }
    // One of a partial method declares it, another has its code.
    if has("partial") {
        let has_code = ["body", "accessors", "value"]
            .iter()
            .filter_map(|field| item.child_by_field_name(field))
            .any(|n| {
                n.kind() != "accessor_list"
                    || named_children(n)
                        .iter()
                        .any(|a| a.child_by_field_name("body").is_some())
            });
        out.push_str(if has_code { " with code" } else { " partial" });
    }
    out.push('(');
    let list = item.child_by_field_name("parameters")?;
    for p in named_children(list) {
        if p.kind() != "parameter" {
            continue;
        }
        // No two methods differ only in `ref`, `out` and `in`.
        let by_reference = named_children(p)
            .into_iter()
            .any(|n| n.kind() == "modifier" && matches!(text(n), Some("ref" | "out" | "in")));
        let of = p.child_by_field_name("type");
        if by_reference && !of.is_some_and(|n| n.kind() == "ref_type") {
            out.push_str("ref ");
        }
        // `__arglist` has no type.
        match of {
            Some(of) => csharp_type(of, src, &variables, &mut out)?,
            None => out.push_str(text(p)?),
        }
        out.push(',');
    }
    // `params int[] a` is not a node of its own.
    if let Some(of) = list.child_by_field_name("type") {
        csharp_type(of, src, &variables, &mut out)?;
        out.push(',');
    }
    Some(out)
}

/// Whether the `T?` of a method with the type parameter `name` and the nodes
/// `children` is another type than `T`, as `int?` is another than `int`.
/// `F<T>(T? a) where T : struct` stands beside `F<T>(T? a) where T : class`.
fn is_value(name: &str, children: &[Node], src: &str) -> bool {
    let text = |n: Node| src.get(n.byte_range());
    let constraints: Vec<&str> = children
        .iter()
        .filter(|n| n.kind() == "type_parameter_constraints_clause")
        .map(|&n| named_children(n))
        .filter(|nodes| {
            let of = nodes.iter().find(|n| n.kind() == "identifier");
            of.and_then(|&n| text(n)).map(plain) == Some(name)
        })
        .flatten()
        .filter_map(text)
        .collect();
    // An override inherits its constraints, and a bare `T?` in it is a value.
    let inherits = children.iter().any(|&n| {
        n.kind() == "explicit_interface_specifier"
            || (n.kind() == "modifier" && text(n) == Some("override"))
    });
    if inherits {
        !constraints
            .iter()
            .any(|c| matches!(*c, "class" | "default"))
    } else {
        constraints
            .iter()
            .any(|c| matches!(*c, "struct" | "unmanaged"))
    }
}

/// Writes a type to `out`, one way for all that the compiler takes for one.
fn csharp_type(of: Node, src: &str, variables: &[(&str, bool)], out: &mut String) -> Option<()> {
    let mut work = vec![of];
    while let Some(node) = work.pop() {
        if node.is_extra() {
            continue;
        }
        match node.kind() {
            // `(int a, int b)`
            "tuple_element" => {
                work.push(node.child_by_field_name("type")?);
                continue;
            }
            // `ref readonly int`
            "ref_type" => {
                out.push_str("ref ");
                work.push(node.child_by_field_name("type")?);
                continue;
            }
            "scoped_type" => {
                work.push(node.child_by_field_name("type")?);
                continue;
            }
            // `string?` is a `string`, but `int?` is no `int`. Of the name of a
            // type we can't tell which it is.
            "nullable_type" => {
                let inner = node.child_by_field_name("type")?;
                let name = src.get(inner.byte_range())?;
                let is_reference = inner.kind() == "array_type"
                    || matches!(name, "string" | "object" | "dynamic")
                    || variables.contains(&(plain(name), false));
                if is_reference {
                    work.push(inner);
                    continue;
                }
            }
            _ => {}
        }
        if node.child_count() > 0 {
            push_children(&mut work, node);
            continue;
        }
        let name = plain(src.get(node.byte_range())?);
        let in_path = || {
            node.parent()
                .is_some_and(|p| matches!(p.kind(), "qualified_name" | "generic_name"))
        };
        match variables.iter().position(|(v, _)| *v == name) {
            // `F<T>(T a)` is no other than `F<U>(U a)`.
            Some(i) if node.kind() == "identifier" && !in_path() => {
                out.push_str(&format!("!{i} "));
            }
            _ if name == "dynamic" => out.push_str("object "),
            _ => {
                out.push_str(name);
                out.push(' ');
            }
        }
    }
    Some(())
}

/// What [`may_repeat`] knows of a bracket that is open.
#[derive(Default)]
struct Open<'a> {
    /// The name before it, and whether a type stands before that.
    of: Option<(&'a str, bool)>,
    /// The names of the methods directly in it.
    seen: HashSet<&'a str>,
}

/// Whether one bracket of `text` declares two methods of one name, as far as
/// its tokens tell: if not, `text` is not parsed. A name too many costs a
/// parse, one too few a wrong clean merge.
fn may_repeat(is_java: bool, text: &str) -> bool {
    // Branches can open one bracket each, and close it together.
    let branches = |line: &str| {
        let directive = line.trim_start().strip_prefix('#');
        directive.is_some_and(|d| d.trim_start().starts_with("el"))
    };
    if !is_java && text.contains('#') && text.lines().any(branches) {
        return true;
    }
    may_repeat_name(is_java, text).unwrap_or(true)
}

/// [`may_repeat`], or `None` if a literal or a comment has no end.
fn may_repeat_name(is_java: bool, text: &str) -> Option<bool> {
    let mut rest = text;
    // A unit can close brackets it didn't open, so the first is never popped.
    let mut outer: Vec<Open> = Vec::new();
    let mut open = Open::default();
    let mut previous = "";
    // The name whose bracket opens next, and the one whose bracket just closed.
    let mut opens = None;
    let mut closed: Option<(&str, bool)> = None;
    loop {
        let token = next_token(is_java, &mut rest)?;
        if let Some((name, after_type)) = closed.take() {
            // `return` has no type before `F(1);`, and `A(int a) {` none either.
            let has_code = matches!(token, "{" | "throws" | "=>" | ":" | "where");
            if (after_type || has_code) && !open.seen.insert(name) {
                return Some(true);
            }
        }
        match token {
            "" => return Some(false),
            "(" | "[" | "{" => {
                let inner = Open {
                    of: opens.take(),
                    ..Open::default()
                };
                outer.push(std::mem::replace(&mut open, inner));
            }
            ")" | "]" | "}" => {
                if let Some(around) = outer.pop() {
                    closed = std::mem::replace(&mut open, around).of;
                }
            }
            "operator" if !is_java => {
                let mut ahead = rest;
                let mut of = next_token(is_java, &mut ahead)?;
                if of == "checked" {
                    of = next_token(is_java, &mut ahead)?;
                }
                if !open.seen.insert(plain(of)) {
                    return Some(true);
                }
            }
            _ if is_word(token) => {
                let mut ahead = rest;
                let mut next = next_token(is_java, &mut ahead)?;
                if next == "<" && !is_java {
                    // `F<T>(`: go on at the bracket.
                    if let Some(after) = after_type_parameters(ahead) {
                        rest = after;
                        next = "(";
                    }
                }
                if next == "(" || (next == "[" && token == "this") {
                    let not_a_type: &[&str] = if is_java {
                        &java::NOT_A_TYPE
                    } else {
                        &csharp::NOT_A_TYPE
                    };
                    let after_type = matches!(previous, ">" | "]" | ")" | "?" | "*")
                        || (is_word(previous)
                            && !not_a_type.contains(&previous)
                            && previous != "new");
                    opens = Some((plain(token), after_type));
                }
            }
            _ => {}
        }
        previous = token;
    }
}

/// Whether a token is a word of any kind, not the lone `@` of an annotation.
fn is_word(token: &str) -> bool {
    token != "@" && (csharp::is_name(token) || token.starts_with('$'))
}

/// `text` from the `(` on, if it is what follows the `<` of `F<A, B>(`.
fn after_type_parameters(mut text: &str) -> Option<&str> {
    // Attributes stand in brackets of their own: `F<[A(1)] T>(`.
    let (mut angles, mut brackets) = (1usize, 0usize);
    while angles > 0 {
        match next_token(false, &mut text)? {
            "" => return None,
            "[" => brackets += 1,
            "]" => brackets = brackets.checked_sub(1)?,
            _ if brackets > 0 => {}
            "<" => angles += 1,
            ">" => angles -= 1,
            "," | "." | "?" => {}
            token if csharp::is_name(token) => {}
            _ => return None,
        }
    }
    let mut ahead = text;
    (next_token(false, &mut ahead)? == "(").then_some(text)
}

/// Takes the next token off `rest`: empty at the end, and `None` if a literal
/// or a comment has no end.
fn next_token<'a>(is_java: bool, rest: &mut &'a str) -> Option<&'a str> {
    if is_java {
        return java::next_token(rest);
    }
    let mut tokens = Tokens(rest);
    let token = tokens.next();
    *rest = tokens.0;
    token
}

#[cfg(test)]
mod tests {
    use super::super::assert_asked;
    use super::*;

    fn language(name: &str) -> Language {
        Language::from_name(name).unwrap()
    }

    /// Whether two members of one type are the same method.
    fn same(lang: &str, first: &str, last: &str) -> bool {
        let text = format!("class S {{\n{first}\nint z;\n{last}\n}}\n");
        let found = match lang {
            "java" => repeats(language(lang), &text).map(|f| !f.is_empty()),
            _ => doubled_csharp::finds(language(lang), Rule::Method, &text),
        };
        let got = doubled(language(lang), [""; 3], &text);
        assert_eq!(Some(got), found, "missed by its tokens: {text}");
        got
    }

    #[test]
    fn java_signatures() {
        for (first, last, want) in [
            ("void f(int a) {}", "int f(int b) { return b; }", true),
            ("void f() {}", "static void f() {}", true),
            ("void f(int a) {}", "void f(long a) {}", false),
            ("void f(int a) {}", "void f(int a, int b) {}", false),
            ("void f(int a) {}", "void g(int a) {}", false),
            ("void f(int a) {}", "void F(int a) {}", false),
            ("abstract void f(int a);", "abstract int f(int a);", true),
            (
                "native void f(int a);",
                "void f(final int a) throws E {}",
                true,
            ),
            ("void f(@A(1) int a) {}", "void f(int /* c */ a) {}", true),
            ("void f(int[] a) {}", "void f(int a[]) {}", true),
            ("void f(int[] a) {}", "void f(int... a) {}", true),
            ("void f(int[] a) {}", "void f(int... @A a) {}", true),
            ("void f(int[] a) {}", "void f(int a) {}", false),
            ("void f(int[][] a) {}", "void f(int[]... a) {}", true),
            ("void f(int[][] a) {}", "void f(int[] a) {}", false),
            ("void f(List<A> a) {}", "void f(List<B> a) {}", true),
            (
                "void f(Map.Entry<A, B> a) {}",
                "void f(Map . Entry a) {}",
                true,
            ),
            ("void f(a.B a) {}", "void f(c.B a) {}", false),
            ("<T> void f(T a) {}", "<U> void f(U a) {}", true),
            ("<T> void f(T a) {}", "void f(Object a) {}", true),
            ("<T extends A & B> void f(T a) {}", "void f(A a) {}", true),
            (
                "<T extends A> void f(T a) {}",
                "<T extends B> void f(T a) {}",
                false,
            ),
            (
                "<T extends A, U extends T> void f(U a) {}",
                "void f(A a) {}",
                true,
            ),
            ("<T extends T> void f(T a) {}", "void f(A a) {}", false),
            ("<T> void f(a.T a) {}", "void f(Object a) {}", false),
            ("void f(S this, int a) {}", "void f(int a) {}", true),
            ("void $f(int a) {}", "void $f(int a) {}", true),
            ("void _f(int a) {}", "void _f(int a) {}", true),
            (
                "int[] f(int a) { return x; }",
                "List<A> f(int a) { return y; }",
                true,
            ),
            (
                "int f(int a)[] { return x; }",
                "int f(int a) { return 1; }",
                true,
            ),
            ("S(int a) {}", "public S(int b) {}", true),
            ("S(int a) throws E {}", "@A(1) S(int b) {}", true),
            ("<T> S(T a) {}", "S(Object b) {}", true),
            ("S(int a) {}", "S(long a) {}", false),
            ("S(int a) {}", "void S(int a) {}", false),
            ("int f;", "int f() { return 1; }", false),
            ("void f() { g(1); g(1); }", "void h() { g(1); }", false),
            ("class T { void f() {} }", "void f() {}", false),
            (
                "Object o = new Object() { void f() {} };",
                "void f() {}",
                false,
            ),
        ] {
            assert_eq!(same("java", first, last), want, "{first} {last}");
            assert_eq!(same("java", last, first), want, "{last} {first}");
        }
    }

    #[test]
    fn csharp_signatures() {
        for (first, last, want) in [
            ("void F(int a) { }", "int F(int b) => b;", true),
            ("void F() { }", "static void F() { }", true),
            ("void F(int a) { }", "void F(long a) { }", false),
            ("void F(int a) { }", "void F(int a, int b) { }", false),
            ("void F(int a) { }", "void f(int a) { }", false),
            ("void F(int a) { }", "void @F([A(1)] int a = 2) { }", true),
            ("abstract void F(int a);", "extern void F(int a);", true),
            ("void F(A a) { }", "void F(@A /* c */ a) { }", true),
            (
                "void F(ref int a) { }",
                "void F(out int a) { a = 1; }",
                true,
            ),
            ("void F(ref int a) { }", "void F(in int a) { }", true),
            (
                "void F(ref readonly int a) { }",
                "void F(in int a) { }",
                true,
            ),
            ("void F(ref int a) { }", "void F(int a) { }", false),
            ("void F(scoped A a) { }", "void F(A a) { }", true),
            (
                "static void F(this A a) { }",
                "static void F(A a) { }",
                true,
            ),
            ("void F(params int[] a) { }", "void F(int[] a) { }", true),
            (
                "void F(int b, params int[] a) { }",
                "void F(int b) { }",
                false,
            ),
            ("void F(int[,] a) { }", "void F(int[] a) { }", false),
            ("void F(string? a) { }", "void F(string a) { }", true),
            ("void F(object[]? a) { }", "void F(dynamic[] a) { }", true),
            ("void F(int? a) { }", "void F(int a) { }", false),
            ("void F(int? a) { }", "void F(int ? b) { }", true),
            (
                "void F((int a, int b) c) { }",
                "void F((int, int) c) { }",
                true,
            ),
            (
                "void F((int, int) c) { }",
                "void F((int, long) c) { }",
                false,
            ),
            ("void F(List<A> a) { }", "void F(List<B> a) { }", false),
            ("void F(List<A> a) { }", "void F(List< A > a) { }", true),
            ("void F(A.B a) { }", "void F(C.B a) { }", false),
            ("void F<T>(T a) { }", "void F<U>(U a) where U : A { }", true),
            ("void F<T>(List<T> a) { }", "void F<U>(List<U> a) { }", true),
            ("void F<T, U>(T a) { }", "void F<T, U>(U a) { }", false),
            ("void F<T>(T a) { }", "void F<T>(T? a) { }", true),
            (
                "void F<T>(T? a) where T : class { }",
                "void F<T>(T? a) where T : struct { }",
                false,
            ),
            (
                "void F<T>(T? a) { }",
                "void F<T>(T? a) where T : unmanaged { }",
                false,
            ),
            (
                "void F<T>(T? a) where T : struct { }",
                "void F<U>(U? a) where U : struct { }",
                true,
            ),
            (
                "void F<T>(T a) where T : class { }",
                "void F<T>(T a) where T : struct { }",
                true,
            ),
            (
                "override void F<T>(T? a) { }",
                "override void F<T>(T? a) where T : default { }",
                false,
            ),
            (
                "void I.F<T>(T? a) { }",
                "void I.F<T>(T? a) where T : class { }",
                false,
            ),
            (
                "override void F<T>(T? a) { }",
                "override void F<T>(T? b) { }",
                true,
            ),
            ("void F<T>(int a) { }", "void F(int a) { }", false),
            ("void F<T>(int a) { }", "void F<T, U>(int a) { }", false),
            ("void F<T>(N.T a) { }", "void F<U>(N.U a) { }", false),
            (
                "void F<[A(1)] T>(T a) { }",
                "(int, int) F<T>(T a) => x;",
                true,
            ),
            ("void I.F(int a) { }", "void I . F(int b) { }", true),
            ("void I.F(int a) { }", "void J.F(int a) { }", false),
            ("void I.F(int a) { }", "void F(int a) { }", false),
            ("partial void F(int a);", "partial void F(int a) { }", false),
            ("partial void F(int a);", "partial void F(int a);", true),
            (
                "partial void F(int a) { }",
                "partial void F(int a) { }",
                true,
            ),
            ("S(int a) { }", "public S(int b) : this() { }", true),
            ("S(int a) { }", "S(int b) => c = b;", true),
            ("S(int a) { }", "S(long a) { }", false),
            ("S() { }", "static S() { }", false),
            ("static S() { }", "static S() { }", true),
            ("S() { }", "~S() { }", false),
            ("~S() { }", "~S() { }", true),
            (
                "int this[int a] => 1;",
                "int this[int b] { get => 1; }",
                true,
            ),
            ("int this[int a] => 1;", "int this[long a] => 1;", false),
            ("int I.this[int a] => 1;", "int I.this[int a] => 1;", true),
            ("int I.this[int a] => 1;", "int this[int a] => 1;", false),
            (
                "public static S operator +(S a, S b) => a;",
                "public static int operator +(S c, S d) => 1;",
                true,
            ),
            (
                "public static S operator +(S a, S b) => a;",
                "public static S operator checked +(S a, S b) => a;",
                false,
            ),
            (
                "public static S operator +(S a) => a;",
                "public static S operator +(S a, S b) => a;",
                false,
            ),
            (
                "public static implicit operator int(S a) => 1;",
                "public static explicit operator int(S a) => 1;",
                true,
            ),
            (
                "public static implicit operator int(S a) => 1;",
                "public static implicit operator long(S a) => 1;",
                false,
            ),
            ("int F;", "int F() => 1;", false),
            ("class T { void F() { } }", "void F() { }", false),
            ("void F() { G(1); G(1); }", "void H() { G(1); }", false),
        ] {
            assert_eq!(same("csharp", first, last), want, "{first} {last}");
            assert_eq!(same("csharp", last, first), want, "{last} {first}");
        }
    }

    #[test]
    fn every_type_is_a_list() {
        for (lang, text) in [
            ("java", "class S { $ }"),
            ("java", "class S { $"),
            ("java", "interface S { $ }"),
            ("java", "enum S { A, B; $ }"),
            ("java", "record S(int a) { $ }"),
            ("java", "class O { class S { $ } }"),
            ("java", "class O { Object o = new Object() { $ }; }"),
            ("csharp", "class S { $ }"),
            ("csharp", "class S { $"),
            ("csharp", "namespace N { struct S { $ } }"),
            ("csharp", "interface S { $ }"),
            ("csharp", "record S(int A) { $ }"),
            ("csharp", "record struct S { $ }"),
        ] {
            let text = |members| text.replace('$', members);
            let twice = text("void f(int a) { } void f(int b) { }");
            assert!(doubled(language(lang), [""; 3], &twice), "{lang} {twice}");
            let once = text("void f(int a) { } void f(long b) { }");
            assert!(!doubled(language(lang), [""; 3], &once), "{lang} {once}");
        }
        let text = "class S { void f(int a) { } void f(int b) { } }";
        assert!(!doubled(Language::TypeScript, [""; 3], text));
    }

    #[test]
    fn repeats_of_the_inputs_are_explained() {
        let once = "class S { void f() { } }";
        let twice = "class S { void f() { } void f() { } }";
        let both = "class S { void f() { } void f() { } } class T { void f() { } void f() { } }";
        for (texts, merged, want) in [
            ([twice, twice, twice], twice, false),
            ([once, twice, once], twice, false),
            ([once, twice, twice], twice, false),
            ([once, once, once], twice, true),
            ([twice, once, once], twice, true),
            ([twice, twice, twice], both, true),
            // What can't be read explains nothing.
            (["class S { ) }", once, once], twice, false),
        ] {
            for lang in ["java", "csharp"] {
                let got = doubled(language(lang), texts, merged);
                assert_eq!(got, want, "{lang} {texts:?} {merged}");
            }
        }
    }

    #[test]
    fn conditions_decide_what_is_compiled_together() {
        for (members, want) in [
            ("#if A\nvoid F() { }\n#else\nvoid F() { }\n#endif", false),
            (
                "#if A\nvoid F() { }\n#endif\n#if B\nvoid F() { }\n#endif",
                false,
            ),
            ("#if A\nvoid F() { }\n#endif\nvoid F() { }", true),
            ("#if A\n#else\nvoid F() { }\n#endif\nvoid F() { }", true),
            (
                "#if A\nvoid G() {\n#else\nvoid G(int a) {\n#endif\n}\nvoid F() { }\nvoid F() { }",
                true,
            ),
        ] {
            let text = format!("class S {{\n{members}\n}}\n");
            assert_eq!(doubled(language("csharp"), [""; 3], &text), want, "{text}");
        }
    }

    #[test]
    fn only_a_text_with_the_sign_is_parsed() {
        for (is_java, text) in [
            (
                true,
                "class S { int a() { return f(1); } int b() { return f(1); } }",
            ),
            (
                true,
                "void a() { f(1); f(2); x.g(); x.g(); new T(1); new T(2); }",
            ),
            (true, "class S { @A(1) void a() {} @A(1) void b() {} }"),
            (true, "class S { void a() {} } class T { void a() {} }"),
            (false, "class S { int A() => F(1); int B() => F(1); }"),
            (
                false,
                "void A() { F(1); F(2); x.G(); x.G<T>(); await H(); await H(); }",
            ),
            (false, "class S { [A(1)] void A() { } [A(1)] void B() { } }"),
            (
                false,
                "class S { List<int> a = new(); List<int> b = new(); }",
            ),
            (false, "void A() { this[0] = 1; this[0] = 2; }"),
        ] {
            assert!(!may_repeat(is_java, text), "{text}");
        }
        for text in ["a = \"", "/* "] {
            assert!(may_repeat(true, text) && may_repeat(false, text), "{text}");
        }
    }

    #[test]
    fn is_asked_about_a_list_in_a_function_and_a_renamed_type() {
        let base = "class F\n{\n    void G()\n    {\n        A();\n        B();\n        C();\n        D();\n    }\n}\n";
        let ours = base.replace("A();\n", "TWICE();\n        A();\n");
        let theirs = base.replace("D();\n", "D();\n        TWICE(2);\n");
        let renamed = ours.replace("class F", "class Renamed");
        for ours in [&ours, &renamed] {
            for path in ["F.cs", "F.java"] {
                assert_asked("doubled_methods", "TWICE", path, [base, ours, &theirs]);
            }
        }
    }
}
