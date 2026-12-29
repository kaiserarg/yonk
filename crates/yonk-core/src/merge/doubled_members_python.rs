//! One parameter that both sides added to a Python `def`, or one attribute
//! that both added to a class, at different places (bead yonk-rb04e).
//!
//! ```python
//! class T:
//!     n = 1  # ours, which also renamed the class
//!     b = 0
//!     n = 2  # theirs
//! ```
//!
//! The line merge keeps both. Python refuses a file with a parameter twice,
//! and silently keeps the last of two attributes. Like `local_cases`,
//! [`doubled`] matches no list between versions: it looks at a clean result
//! and asks whether more of its lists repeat a name than the inputs explain,
//! so a repeat that base or a side already has is left alone. The values
//! don't matter: the same line twice is refused too.
//!
//! Only plain assignments and annotations directly in a class body count as
//! attributes. Definitions never do: a property and its setter, and
//! overloads, share a name on purpose. Nor does what an `if` in the class
//! assigns.
//!
//! Not seen: a name that only a later target of a chain (`a = n = 1`) or a
//! tuple (`a, n = 1, 2`) assigns, and the parameters of a `lambda`.
//!
//! It also sees a class that annotates a field which a class it extends, in
//! the same file, annotates with another type (bead yonk-kwoef): type
//! checkers reject that.
//!
//! ```python
//! class Meta(TypedDict):  # theirs, which also made `Part` extend it
//!     n: bytes
//! class Part(Meta):
//!     n: str  # ours
//! ```
//!
//! Types are compared as text without its whitespace. Not seen: a base class
//! from another file, written with a dot (`m.Meta`) or defined after the
//! class; a field under an `if`; a class with its body on the header's line;
//! and one type with two defaults.
//!
//! It can only refuse a clean result, never make one. Text that doesn't parse
//! is not judged.

use super::local_cases_python::RULES;
use crate::parse::{named_children, parse_with_tree};
use crate::Language;
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

/// What a list holds: a parameter never explains an attribute.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
enum What {
    Parameter,
    Attribute,
    /// A field that an ancestor of the class annotates with another type.
    Inherited,
}

/// How many lists repeat each name, or classes change an inherited field.
type Repeats = HashMap<(What, String), usize>;

/// Whether the clean merge `merged` of `texts` (`[base, ours, theirs]`: one
/// unit or whole files) has a name twice in a list, or a class and its
/// ancestor give a field two types, where no input does.
pub(super) fn doubled(lang: Language, texts: [&str; 3], merged: &str) -> bool {
    #[cfg(test)]
    if super::stand_in("doubled_members_python", merged) {
        return true;
    }
    if lang != Language::Python || !may_repeat(merged) {
        return false;
    }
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

/// Whether a list of `text` could repeat a name: if not, it is not parsed.
/// When in doubt, yes.
fn may_repeat(text: &str) -> bool {
    may_repeat_parameter(text) || may_repeat_attribute(text)
}

/// Whether a `def` has a second parameter, or can't be read this simply.
fn may_repeat_parameter(text: &str) -> bool {
    let mut rest = text;
    while let Some((_, after)) = rest.split_once("def") {
        rest = after;
        if !after.starts_with(|c: char| c.is_whitespace() || c == '\\') {
            continue;
        }
        let mut depth = 0_usize;
        let mut end = None;
        for (at, c) in after.char_indices() {
            match c {
                '(' | '{' => depth += 1,
                // Type parameters, before the list.
                '[' if depth == 0 => return true,
                '[' => depth += 1,
                ')' | ']' | '}' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        end = Some(at);
                        break;
                    }
                }
                ',' if depth > 0 => return true,
                '\'' | '"' | '#' | '\\' => return true,
                _ => {}
            }
        }
        let Some(next) = end.and_then(|at| after.get(at..)) else {
            return true;
        };
        rest = next;
    }
    false
}

/// Whether two lines after the first `class` assign or annotate one name, or
/// a line can hold more than one statement.
fn may_repeat_attribute(text: &str) -> bool {
    let Some((_, body)) = text.split_once("class") else {
        return false;
    };
    if body.contains([';', '\\']) {
        return true;
    }
    let mut seen = HashSet::new();
    body.split(['\n', '\r']).map(str::trim).any(|line| {
        let end = line.find(|c: char| c.is_whitespace() || c == '=' || c == ':');
        let Some((name, rest)) = end.and_then(|at| line.split_at_checked(at)) else {
            return false;
        };
        let rest = rest.trim_start();
        let binds = rest.starts_with(':') || (rest.starts_with('=') && !rest.starts_with("=="));
        binds && !matches!(name, "" | "else" | "try" | "finally") && !seen.insert(name)
    })
}

/// For each name that a list of `text` has more than once, how many lists do,
/// and for each field with another type in an ancestor, how many classes.
/// `None` if `text` parses in none of the wraps.
fn repeats(text: &str) -> Option<Repeats> {
    // A unit can start with the end of the block above it.
    let text = text.trim_start_matches(|c: char| c.is_whitespace() || "})];,".contains(c));
    RULES.wraps.iter().find_map(|(before, after)| {
        let wrapped = [before, text, after].concat();
        let parsed = parse_with_tree(Language::Python, &wrapped).ok()?;
        let mut out = Repeats::new();
        let mut classes = Vec::new();
        let mut work = vec![parsed.tree.root_node()];
        while let Some(node) = work.pop() {
            let children = named_children(node);
            match node.kind() {
                "parameters" => {
                    let names = children.iter().filter_map(|&n| parameter(n, &wrapped));
                    record(What::Parameter, names, &mut out);
                }
                "class_definition" => {
                    let body = node.child_by_field_name("body").map(named_children);
                    let names = body.iter().flatten();
                    let names = names.filter_map(|&n| attribute(n, &wrapped));
                    record(What::Attribute, names, &mut out);
                    classes.push(node);
                }
                _ => {}
            }
            work.extend(children);
        }
        inherited(classes, &wrapped, &mut out);
        Some(out)
    })
}

/// Count one list in `out` for each of its `names` that repeats.
fn record<'a>(what: What, names: impl Iterator<Item = &'a str>, out: &mut Repeats) {
    let mut seen = HashSet::new();
    let twice: HashSet<_> = names.filter(|&name| !seen.insert(name)).collect();
    for name in twice {
        *out.entry((what, name.to_owned())).or_insert(0) += 1;
    }
}

/// A class, as [`inherited`] reads it.
struct Class<'a> {
    /// The start of the class or function it stands in, if any.
    scope: Option<usize>,
    /// The scopes its bases are looked up in, innermost first.
    scopes: Vec<Option<usize>>,
    bases: Vec<&'a str>,
    /// The type of each annotated field, without whitespace.
    fields: HashMap<&'a str, String>,
}

impl<'a> Class<'a> {
    fn read(node: Node, src: &'a str) -> Option<(&'a str, Self)> {
        let name = identifier(node.child_by_field_name("name")?, src)?;
        let bases = node.child_by_field_name("superclasses").map(named_children);
        let bases = bases.into_iter().flatten().filter_map(|n| match n.kind() {
            "subscript" => identifier(n.child_by_field_name("value")?, src),
            _ => identifier(n, src),
        });
        let body = node.child_by_field_name("body").map(named_children);
        let fields = body.into_iter().flatten();
        let mut scope = None;
        let mut scopes = Vec::new();
        let mut outer = node.parent();
        while let Some(at) = outer {
            let is_class = at.kind() == "class_definition";
            if is_class || at.kind() == "function_definition" {
                scope = scope.or(Some(at.start_byte()));
                // Python sees the names of a class only directly in its body.
                if !is_class || scopes.is_empty() {
                    scopes.push(Some(at.start_byte()));
                }
            }
            outer = at.parent();
        }
        scopes.push(None);
        let class = Self {
            scope,
            scopes,
            bases: bases.collect(),
            fields: fields.filter_map(|n| annotated(n, src)).collect(),
        };
        Some((name, class))
    }
}

/// Count in `out`, for each class of `nodes`, the fields it annotates with
/// another type than the nearest ancestor that annotates them.
fn inherited(mut nodes: Vec<Node>, src: &str, out: &mut Repeats) {
    if nodes
        .iter()
        .all(|n| n.child_by_field_name("superclasses").is_none())
    {
        return;
    }
    nodes.sort_unstable_by_key(Node::start_byte);
    let mut by_name: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut classes: Vec<Class> = Vec::with_capacity(nodes.len());
    // The classes that each class extends. They all come before it.
    let mut parents: Vec<Vec<usize>> = Vec::with_capacity(nodes.len());
    for (name, class) in nodes.into_iter().filter_map(|n| Class::read(n, src)) {
        let find = |base: &&str| {
            let named = by_name.get(base)?;
            class.scopes.iter().find_map(|&scope| {
                let mut last_first = named.iter().rev().copied();
                last_first.find(|&at| classes.get(at).is_some_and(|c| c.scope == scope))
            })
        };
        parents.push(class.bases.iter().filter_map(find).collect());
        by_name.entry(name).or_default().push(classes.len());
        classes.push(class);
    }
    for (class, direct) in classes.iter().zip(&parents) {
        if direct.is_empty() {
            continue;
        }
        for (&field, ty) in &class.fields {
            let mut seen = HashSet::new();
            let mut work = direct.clone();
            while let Some(at) = work.pop() {
                if !seen.insert(at) {
                    continue;
                }
                match classes.get(at).and_then(|c| c.fields.get(field)) {
                    Some(other) if other != ty => {
                        let key = (What::Inherited, field.to_owned());
                        *out.entry(key).or_insert(0) += 1;
                        break;
                    }
                    Some(_) => {}
                    None => work.extend(parents.get(at).into_iter().flatten()),
                }
            }
        }
    }
}

/// The name and the type, without whitespace, of a field that a statement of
/// a class body annotates.
fn annotated<'a>(node: Node, src: &'a str) -> Option<(&'a str, String)> {
    let name = attribute(node, src)?;
    let ty = first_child(node)?.child_by_field_name("type")?;
    let ty = src.get(ty.byte_range())?;
    Some((name, ty.split_whitespace().collect()))
}

/// The name a parameter binds. `_` counts: Python rejects it twice too.
fn parameter<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    match node.kind() {
        "identifier" => identifier(node, src),
        "default_parameter" | "typed_default_parameter" => {
            identifier(node.child_by_field_name("name")?, src)
        }
        "typed_parameter" => {
            let inner = first_child(node)?;
            match inner.kind() {
                "list_splat_pattern" | "dictionary_splat_pattern" => {
                    identifier(first_child(inner)?, src)
                }
                _ => identifier(inner, src),
            }
        }
        "list_splat_pattern" | "dictionary_splat_pattern" => identifier(first_child(node)?, src),
        _ => None,
    }
}

/// The name that a statement of a class body assigns or annotates, unless it
/// is `_`, which is there to be thrown away.
fn attribute<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    if node.kind() != "expression_statement" {
        return None;
    }
    let assignment = first_child(node).filter(|n| n.kind() == "assignment")?;
    identifier(assignment.child_by_field_name("left")?, src).filter(|&name| name != "_")
}

fn first_child(node: Node) -> Option<Node> {
    named_children(node)
        .into_iter()
        .find(|n| n.kind() != "comment")
}

fn identifier<'a>(node: Node, src: &'a str) -> Option<&'a str> {
    (node.kind() == "identifier")
        .then(|| src.get(node.byte_range()))
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PY: Language = Language::Python;

    /// Whether `shell` is refused, with `$` replaced by the entries of base,
    /// ours, theirs and the merge of both.
    fn filled(shell: &str, [base, ours, theirs, merged]: [&str; 4]) -> bool {
        let [b, o, t, m] = [base, ours, theirs, merged].map(|list| shell.replace('$', list));
        doubled(PY, [&b, &o, &t], &m)
    }

    const PARAMETERS: [&str; 4] = ["b=0", "n=1, b=0", "b=0, n=2", "n=1, b=0, n=2"];
    const ATTRIBUTES: [&str; 4] = [
        "b = 0",
        "n = 1; b = 0",
        "b = 0; n = 2",
        "n = 1; b = 0; n = 2",
    ];

    #[test]
    fn units_parse_in_every_wrap() {
        for shell in [
            "def f($): pass\n",
            "def f($) -> int:\n    return 1\n",
            "def f[T]($): pass\n",
            "async def f($): pass\n",
            "@a\n@b(1)\ndef f($): pass\n",
            "class C:\n    def m($): pass\n",
            "    def m($):\n        return 1\n",
            "\tdef m($):\n\t\treturn 1\n",
            "    # About m.\n    @a\n    async def m($):\n        return 1\n",
            "def g():\n    def f($): pass\n    return f\n",
            "if A:\n    def f($): pass\n",
            "else:\n    def f($): pass\n",
            "except E:\n    def f($): pass\n",
            "    def f($):\n        pass\nelse:\n    pass\n",
        ] {
            assert!(filled(shell, PARAMETERS), "{shell}");
        }
        for shell in [
            "class S: $\n",
            "class S(A, k=1):\n    $\n",
            "class S:\n    '''Doc.'''\n\n    $\n",
            "@a\nclass S:\n    $\n",
            "class A:\n    class S:\n        $\n",
            "    class S:\n        $\n",
            "def f():\n    class S:\n        $\n    return S\n",
            "else:\n    class S:\n        $\n",
        ] {
            assert!(filled(shell, ATTRIBUTES), "{shell}");
        }
    }

    #[test]
    fn every_form_binds_its_name() {
        for one in ["n", "n=1", "n: int", "n: int = 1", "*n", "**n", "*n: int"] {
            let merged = format!("def f({one}, b=0, n=2): pass\n");
            assert!(doubled(PY, ["", "", ""], &merged), "{merged}");
        }
        assert!(doubled(PY, ["", "", ""], "def f(_, b, _): pass\n"));
        for one in ["n = 1", "n: int", "n: int = 1", "n = m = 1", "n=1"] {
            let merged = format!("class S:\n    {one}\n    b = 0\n    n = 2\n");
            assert!(doubled(PY, ["", "", ""], &merged), "{merged}");
        }
    }

    #[test]
    fn comments_and_crlf_are_read() {
        for merged in [
            "def f(\n    n=1,  # one\n    # b\n    b=0,\n    n=2,\n):\n    pass\n",
            "class S:\n    n = 1  # one\n    # b\n    b = 0\n\n    n = 2\n",
        ] {
            assert!(doubled(PY, ["", "", ""], merged), "{merged}");
            let crlf = merged.replace('\n', "\r\n");
            assert!(doubled(PY, ["", "", ""], &crlf), "{crlf}");
        }
    }

    #[test]
    fn what_is_no_repeat_is_left_alone() {
        for merged in [
            "",
            "def f(a, b): pass\n",
            "def f(a, *, b, **c): pass\n",
            "def f(a, /, b): pass\n",
            // Two lists, side by side and nested.
            "def f(n, a): pass\ndef g(n, a): pass\n",
            "def f(n, a):\n    def g(n, a): pass\n",
            "class S: n = 1\nclass T: n = 1\n",
            "class S:\n    n = 1\n    class T:\n        n = 1\n",
            "class S:\n    n = 1\n    def m(self, n=1): pass\n",
            // One name on purpose.
            "class S:\n    @property\n    def n(self): pass\n    @n.setter\n    def n(self, v): pass\n",
            "class S:\n    @overload\n    def n(self, v: int): ...\n    @overload\n    def n(self, v: str): ...\n",
            "class S:\n    _ = 1\n    _ = 2\n",
            // Not a plain assignment in the class body.
            "class S:\n    n = 1\n    n += 1\n",
            "class S:\n    n = 1\n    if A:\n        n = 2\n",
            "class S:\n    n = 1\n    n.a = 2\n    n.a = 3\n",
            "def f():\n    n = 1\n    n = 2\n",
            // The documented gaps.
            "class S:\n    a = n = 1\n    n = 2\n",
            "class S:\n    a, n = 1, 2\n    n = 2\n",
            "f = lambda n, n: 1\n",
        ] {
            assert!(!doubled(PY, ["", "", ""], merged), "{merged}");
        }
    }

    #[test]
    fn repeats_of_the_inputs_are_explained() {
        for (once, twice, other) in [
            (
                "def f(n, a): pass\n",
                "def f(n, a, n): pass\n",
                "def g(n, a, n): pass\n",
            ),
            (
                "class S:\n    n = 1\n",
                "class S:\n    n = 1\n    n = 2\n",
                "class T:\n    n = 1\n    n = 2\n",
            ),
        ] {
            let both = &[twice, other].concat();
            for (texts, merged, want) in [
                ([twice, twice, twice], twice, false),
                ([once, twice, once], twice, false),
                ([once, once, twice], twice, false),
                ([once, twice, twice], twice, false),
                ([once, once, once], twice, true),
                ([twice, twice, twice], both, true),
                ([once, twice, once], both, true),
            ] {
                assert_eq!(doubled(PY, texts, merged), want, "{texts:?} {merged}");
            }
        }
        // A parameter explains no attribute.
        let parameter = "def f(n, n): pass\n";
        let attribute = "class S:\n    n = 1\n    n = 2\n";
        assert!(doubled(PY, [parameter; 3], attribute));
        assert!(doubled(PY, [attribute; 3], parameter));
    }

    #[test]
    fn a_field_with_another_type_in_an_ancestor_is_seen() {
        for merged in [
            "class B:\n    n: int\nclass C(B):\n    n: str\n",
            "class B:\n    n: int = 1\nclass C(A, B, k=1):\n    n: str = ''\n",
            // Generic, on either side.
            "class B(Generic[T]):\n    n: T\nclass C(B[int]):\n    n: str\n",
            "class B[T]:\n    n: T\nclass C[T](B[T]):\n    n: str\n",
            // Through a class without the field.
            "class A:\n    n: int\nclass B(A): pass\nclass C(B):\n    n: str\n",
            // One arm of a diamond.
            "class A:\n    n: int\nclass L(A):\n    m: int\nclass R(A):\n    m: int\nclass C(L, R):\n    n: str\n",
            // In a class, in a function, and from inside them.
            "class O:\n    class B:\n        n: int\n    class C(B):\n        n: str\n",
            "def f():\n    class B:\n        n: int\n    class C(B):\n        n: str\n",
            "class B:\n    n: int\nclass O:\n    def f(self):\n        class C(B):\n            n: str\n",
            // The last class of the name counts, and so does the last type.
            "class B: pass\nclass B:\n    n: int\nclass C(B):\n    n: str\n",
            // A class that extends the one it replaces.
            "class C:\n    n: int\nclass C(C):\n    n: str\n",
        ] {
            assert!(doubled(PY, ["", "", ""], merged), "{merged}");
            let crlf = merged.replace('\n', "\r\n");
            assert!(doubled(PY, ["", "", ""], &crlf), "{crlf}");
        }
    }

    #[test]
    fn a_field_no_ancestor_gives_another_type_is_left_alone() {
        for merged in [
            "class B:\n    n: dict[str, int]\nclass C(B):\n    n: dict[str,int]\n",
            "class B:\n    n: int\nclass C(B):\n    n = 1\n",
            "class B:\n    n: int\nclass C:\n    n: str\n",
            "class B:\n    _: int\nclass C(B):\n    _: str\n",
            // The nearest type is the same: that override was there.
            "class A:\n    m: int\nclass B(A):\n    n: str\nclass C(B):\n    n: str\n",
            // No cycle to follow.
            "class C(C):\n    n: int\n    m: int\nclass D:\n    n: str\n",
            "class A(B):\n    n: int\nclass B(C):\n    m: str\nclass C(A):\n    n: int\n",
            // Another class of the name is nearer, or not in sight.
            "class B:\n    n: int\ndef f():\n    class B: pass\n    class C(B):\n        n: str\n",
            "def f():\n    class B:\n        n: int\nclass C(B):\n    n: str\n",
            "class O:\n    class B:\n        n: int\n    def f(self):\n        class C(B):\n            n: str\n",
            // The documented gaps.
            "class C(B):\n    n: str\nclass B:\n    n: int\n",
            "class B:\n    n: int\nclass C(m.B):\n    n: str\n",
            "class B:\n    n: int\nclass C(B):\n    if A:\n        n: str\n",
            "class B: n: int\nclass C(B): n: str\n",
            "class B:\n    n: int = 1\nclass C(B):\n    n: int = 2\n",
        ] {
            assert!(!doubled(PY, ["", "", ""], merged), "{merged}");
        }
    }

    #[test]
    fn overrides_of_the_inputs_are_explained() {
        let none = "class B:\n    m: int\nclass C(B):\n    n: str\n";
        let one = "class B:\n    n: int\nclass C(B):\n    n: str\n";
        let two = &[one, "class D(B):\n    n: str\n"].concat();
        for (texts, merged, want) in [
            ([one, one, one], one, false),
            ([none, one, none], one, false),
            ([none, none, one], one, false),
            // One side renamed the class.
            ([one, &one.replace("C(", "E("), one], one, false),
            ([none, none, none], one, true),
            ([one, one, one], two, true),
        ] {
            assert_eq!(doubled(PY, texts, merged), want, "{texts:?} {merged}");
        }
        // A repeat in one class body explains no override.
        let twice = "class S:\n    n: int\n    n: str\n";
        assert!(doubled(PY, [twice; 3], one));
        // What doesn't parse is not judged.
        assert!(!doubled(PY, ["", "", ""], &[one, "def f(:\n"].concat()));
        assert!(!doubled(PY, ["class B(", "", ""], one));
    }

    #[test]
    fn what_cannot_be_read_is_not_judged() {
        let twice = "def f(n, n): pass\n";
        assert!(doubled(PY, ["", "", ""], twice));
        assert!(!doubled(PY, ["", "", ""], "def f(n, n: pass\n"));
        for texts in [["def f(", "", ""], ["", "def f(", ""], ["", "", "def f("]] {
            assert!(!doubled(PY, texts, twice), "{texts:?}");
        }
        for lang in [Language::TypeScript, Language::Go] {
            assert!(!doubled(lang, ["", "", ""], twice), "{lang:?}");
        }
    }

    #[test]
    fn only_text_that_may_repeat_a_name_is_parsed() {
        for (text, want) in [
            ("", false),
            ("x = 1\n", false),
            ("x = 1\nx = 2\n", false),
            ("def f(): pass\n", false),
            ("def f(a):\n    return g(a, 1)\n", false),
            ("def f(a: (int)) -> dict[str, int]: pass\n", false),
            ("undefined, default = a, b\n", false),
            ("class S:\n    def m(self): pass\n", false),
            ("class S:\n    n = 1\n    m: int\n    n == 1\n", false),
            (
                "class S:\n    def m(self):\n        try:\n            a()\n        finally:\n            b()\n\n    def k(self):\n        try:\n            a()\n        finally:\n            b()\n",
                false,
            ),
            ("def f(a, b): pass\n", true),
            ("def f(a): pass\ndef g(a, b): pass\n", true),
            ("def f(a=(), n=1): pass\n", true),
            ("def f(a=')', n=1): pass\n", true),
            ("def f(a  # )\n    , n): pass\n", true),
            ("def \\\n  f(a): pass\n", true),
            ("def\\\n  f(a, b): pass\n", true),
            ("def f[T: (int)](a, b): pass\n", true),
            ("def f(a", true),
            ("class S: n = 1; n = 2\n", true),
            ("class S:\n    n = 1\n    n = 2\n", true),
            ("class S:\n    n: int\n    n=2\n", true),
            ("class S:\r    n : int\r    n = 2\r", true),
            ("class S:\n    n \\\n    = 1\n", true),
        ] {
            assert_eq!(may_repeat(text), want, "{text}");
        }
    }
}
