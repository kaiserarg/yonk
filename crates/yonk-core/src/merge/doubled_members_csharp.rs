//! A name that both sides added to one C# list, at different places.
//!
//! ```csharp
//! enum Kind {
//!     New, // ours
//!     Old,
//!     New = 9, // theirs
//! }
//! ```
//!
//! An enum is one unit and is merged by lines, which keeps both. So are the
//! parameters of a record and the arguments of an attribute, and the members
//! of a type once the merge falls back to lines (a side renamed the type). C#
//! compiles none of the results.
//!
//! Like `doubled_members_java`, [`doubled`] matches no lists between versions:
//! it asks whether more lists of a clean result repeat a name than the inputs
//! explain. It can only refuse a clean result, never make one, and text that
//! doesn't parse is not judged.
//!
//! A field, a property and an event share one space of names. Methods,
//! constructors, indexers and operators never count here (`doubled_methods` looks
//! at those), as overloads share a name on purpose, and neither does a nested type, which may be `partial`. A
//! `partial` property has a declaration and an implementation, one of each.
//!
//! # Directives
//!
//! What stands under different `#if` conditions may never be compiled
//! together, so it is a repeat only if one place holds whenever the other does
//! ([`together`]). The grammar reads the first branch of an `#if` and keeps the
//! others as text, so [`in_any_branch`] asks about each branch in turn.

use crate::parse::{named_children, parse_with_tree};
use crate::Language;
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

/// What a name is in its list (names of two sorts never clash), and the name.
type Key = (&'static str, String);

/// How many lists hold each name more than once.
type Repeats = HashMap<Key, usize>;

/// Code to put before and after a unit so that it parses, tried in order.
pub(super) const WRAPS: &[(&str, &str)] = &[
    // A file, a type or a method.
    ("", ""),
    // A property, a constructor or an operator.
    ("class Y {\n", "\n}\n"),
    // A type header.
    ("", "\n}\n"),
    // Enum members.
    ("enum Y {\n", "\n}\n"),
    // A member and the end of its type.
    ("class Y {\n", ""),
];

/// Whether the clean merge `merged` of `texts` (`[base, ours, theirs]`: one
/// unit or whole files) has a name twice in a list where no input does.
pub(super) fn doubled(lang: Language, texts: [&str; 3], merged: &str) -> bool {
    #[cfg(test)]
    if super::stand_in("doubled_members_csharp", merged) {
        return true;
    }
    lang.name() == "csharp"
        && may_repeat(merged)
        && in_any_branch(texts, merged, |texts, merged| {
            unexplained(lang, texts, merged)
        })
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

/// For each name that a list of `text` repeats, how many lists do. `None` if
/// `text` parses in none of the wraps.
fn repeats(lang: Language, text: &str) -> Option<Repeats> {
    // A unit can start with the end of the block above it.
    let text = text.trim_start_matches(|c: char| c.is_whitespace() || "})];,".contains(c));
    WRAPS.iter().find_map(|(before, after)| {
        let wrapped = [before, text, after].concat();
        let parsed = parse_with_tree(lang, &wrapped).ok()?;
        let mut out = Repeats::new();
        let mut work = vec![parsed.tree.root_node()];
        while let Some(node) = work.pop() {
            let mut seen = HashSet::new();
            for key in together(node, &wrapped, names(node, &wrapped)) {
                if !seen.insert(key.clone()) {
                    *out.entry(key).or_insert(0) += 1;
                }
            }
            work.extend(named_children(node));
        }
        Some(out)
    })
}

/// The names that `node` declares, if it is a list whose names must differ,
/// and where. A nested type is a list of its own.
fn names(node: Node, src: &str) -> Vec<(Key, usize)> {
    let mut out = Vec::new();
    let mut add = |sort, scope: &str, name: Option<Node>| {
        if let Some((n, text)) = name.and_then(|n| Some((n, src.get(n.byte_range())?))) {
            out.push(((sort, format!("{scope}{}", plain(text))), n.start_byte()));
        }
    };
    match node.kind() {
        "declaration_list" => {
            for item in named_children(node) {
                match item.kind() {
                    "field_declaration" | "event_field_declaration" => {
                        // `int a, n;` has two.
                        let declared = named_children(item)
                            .into_iter()
                            .filter(|n| n.kind() == "variable_declaration")
                            .flat_map(named_children)
                            .filter(|n| n.kind() == "variable_declarator");
                        for d in declared {
                            add("member", "", d.child_by_field_name("name"));
                        }
                    }
                    "property_declaration" | "event_declaration" => {
                        // `int IFoo.P` is no other than `int IFoo . P`.
                        let of = named_children(item)
                            .into_iter()
                            .find(|n| n.kind() == "explicit_interface_specifier")
                            .and_then(|n| src.get(n.byte_range()))
                            .map(|of| of.split_whitespace().collect::<String>() + ".");
                        add(
                            member_sort(item, src),
                            of.as_deref().unwrap_or_default(),
                            item.child_by_field_name("name"),
                        );
                    }
                    _ => {}
                }
            }
        }
        "enum_member_declaration_list" => {
            for item in named_children(node) {
                add("member", "", item.child_by_field_name("name"));
            }
        }
        // Those of a method are left to the compiler.
        "parameter_list"
            if node.parent().is_some_and(|p| {
                matches!(
                    p.kind(),
                    "record_declaration" | "class_declaration" | "struct_declaration"
                )
            }) =>
        {
            for item in named_children(node) {
                add("parameter", "", item.child_by_field_name("name"));
            }
            // `params int[] n` is not a node of its own.
            add("parameter", "", node.child_by_field_name("name"));
        }
        "attribute_argument_list" => {
            for item in named_children(node) {
                // `n: 1` is a parameter of the constructor, `n = 1` a property.
                let sort = match item.child(1).map(|n| n.kind()) {
                    Some(":") => "argument",
                    _ => "property",
                };
                add(sort, "", item.child_by_field_name("name"));
            }
        }
        _ => {}
    }
    out
}

/// The sort of a property or an event: a `partial` one is written twice, once
/// without code.
fn member_sort(item: Node, src: &str) -> &'static str {
    let is_partial = named_children(item)
        .iter()
        .any(|n| n.kind() == "modifier" && src.get(n.byte_range()) == Some("partial"));
    if !is_partial {
        return "member";
    }
    let has_code = item.child_by_field_name("value").is_some()
        || item
            .child_by_field_name("accessors")
            .is_some_and(|accessors| {
                named_children(accessors)
                    .iter()
                    .any(|a| a.child_by_field_name("body").is_some())
            });
    if has_code {
        "partial member with code"
    } else {
        "partial member"
    }
}

/// `n` for `@n`, which is the same name.
pub(crate) fn plain(name: &str) -> &str {
    name.strip_prefix('@').unwrap_or(name)
}

/// The keys of `items`, each once, but twice if the text holds it at two
/// places of which one is compiled whenever the other is. `list` is any node
/// of the tree and an item is a key and where it starts.
pub(crate) fn together<K: Clone + Eq + std::hash::Hash>(
    list: Node,
    src: &str,
    items: Vec<(K, usize)>,
) -> Vec<K> {
    let mut places: HashMap<K, Vec<usize>> = HashMap::new();
    let mut order = Vec::new();
    for (key, at) in items {
        let at_key = places.entry(key.clone()).or_default();
        if at_key.is_empty() {
            order.push(key);
        }
        at_key.push(at);
    }
    // Looking for the directives takes a walk, so only for a repeat.
    let conditions = if places.values().any(|p| p.len() > 1) && src.contains('#') {
        conditions(list, src)
    } else {
        Vec::new()
    };
    let around = |at: usize| -> HashSet<&str> {
        let holds = conditions
            .iter()
            .filter(|(_, from, to)| (*from..*to).contains(&at));
        holds.map(|(condition, ..)| condition.as_str()).collect()
    };
    let mut out = Vec::new();
    for key in order {
        let sets: Vec<_> = places
            .get(&key)
            .into_iter()
            .flatten()
            .map(|&at| around(at))
            .collect();
        let twice = sets.iter().enumerate().any(|(i, a)| {
            let mut others = sets.iter().skip(i + 1);
            others.any(|b| a.is_subset(b) || b.is_subset(a))
        });
        if twice {
            out.push(key.clone());
        }
        out.push(key);
    }
    out
}

/// Every `#if` of the tree that `node` is in: its condition, and from where to
/// where it holds.
fn conditions(node: Node, src: &str) -> Vec<(String, usize, usize)> {
    let mut root = node;
    while let Some(parent) = root.parent() {
        root = parent;
    }
    let mut lines = Vec::new();
    let mut work = vec![root];
    while let Some(node) = work.pop() {
        match node.kind() {
            "preproc_if" => {
                let condition = node
                    .child_by_field_name("condition")
                    .and_then(|n| src.get(n.byte_range()))
                    .unwrap_or_default();
                let condition: String = condition.split_whitespace().collect();
                lines.push((node.start_byte(), Some(condition)));
            }
            "preproc_endif" => lines.push((node.start_byte(), None)),
            _ => work.extend(named_children(node)),
        }
    }
    lines.sort_unstable();
    let mut open = Vec::new();
    let mut out = Vec::new();
    for (at, condition) in lines {
        match condition {
            Some(condition) => open.push((condition, at)),
            None => out.extend(open.pop().map(|(condition, from)| (condition, from, at))),
        }
    }
    out.extend(open.into_iter().map(|(c, from)| (c, from, src.len())));
    out
}

/// How many branches of one `#if` are looked at.
const MAX_BRANCHES: usize = 8;

/// Whether `ask` says yes to the texts as they are, or with the second branch
/// of every `#if` in place of the first, or the third, and so on.
pub(super) fn in_any_branch(
    texts: [&str; 3],
    merged: &str,
    ask: impl Fn([&str; 3], &str) -> bool,
) -> bool {
    if ask(texts, merged) {
        return true;
    }
    if !merged.contains('#') {
        return false;
    }
    (1..MAX_BRANCHES)
        .map_while(|n| Some((n, branch(merged, n)?)))
        .any(|(n, merged)| {
            // An input without such a branch has less to say, not nothing.
            let [b, o, t] = texts.map(|t| branch(t, n).unwrap_or_else(|| without_branches(t)));
            ask([&b, &o, &t], &merged)
        })
}

/// `text` with only branch `n` of each `#if`, counted from 0. `None` if no
/// `#if` has that many.
fn branch(text: &str, n: usize) -> Option<String> {
    let (out, most) = keep_branch(text, n);
    (n <= most).then_some(out)
}

fn without_branches(text: &str) -> String {
    keep_branch(text, usize::MAX).0
}

/// `text` with only branch `n` of each `#if`, and the highest branch in it.
fn keep_branch(text: &str, n: usize) -> (String, usize) {
    let mut out = String::with_capacity(text.len());
    // The branch that each open `#if` is in.
    let mut open: Vec<usize> = Vec::new();
    let mut most = 0;
    for line in text.split_inclusive('\n') {
        let word = line.trim_start().strip_prefix('#').map(|rest| {
            let rest = rest.trim_start();
            let end = rest
                .find(|c: char| !c.is_alphabetic())
                .unwrap_or(rest.len());
            rest.split_at(end).0
        });
        let keep = match word {
            Some("if") => {
                let shown = open.iter().all(|&at| at == n);
                open.push(0);
                shown
            }
            Some("elif" | "else") => {
                if let Some(at) = open.last_mut() {
                    *at += 1;
                    most = most.max(*at);
                }
                false
            }
            Some("endif") => {
                open.pop();
                open.iter().all(|&at| at == n)
            }
            _ => open.iter().all(|&at| at == n),
        };
        if keep {
            out.push_str(line);
        } else {
            out.push('\n');
        }
    }
    (out, most)
}

/// Words that a name can follow without being declared: `return n;`.
pub(super) const NOT_A_TYPE: [&str; 17] = [
    "as", "await", "break", "case", "continue", "else", "goto", "in", "is", "new", "not", "or",
    "return", "throw", "when", "yield", "and",
];

/// What [`may_repeat`] knows of a bracket that is open.
#[derive(Default)]
struct Open<'a> {
    paren: bool,
    /// The names directly in it.
    seen: HashSet<&'a str>,
}

/// Whether one bracket of `text` declares a name twice, as far as its tokens
/// tell: if not, `text` is not parsed. A name too many costs a parse, one too
/// few a wrong clean merge.
fn may_repeat(text: &str) -> bool {
    // A unit can close brackets it didn't open, so the first is never popped.
    let mut outer: Vec<Open> = Vec::new();
    let mut open = Open::default();
    let mut previous = "";
    let mut tokens = Tokens(text);
    let Some(mut token) = tokens.next() else {
        return true;
    };
    while !token.is_empty() {
        let Some(next) = tokens.next() else {
            return true;
        };
        match token {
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
            _ if is_name(token) => {
                let after_type = matches!(previous, ">" | "]" | ")" | "?" | "*")
                    || (is_name(previous) && !NOT_A_TYPE.contains(&previous));
                let declared = if open.paren {
                    (after_type && matches!(next, "," | ")" | "=" | ""))
                        // `[A(n = 1, m: 2)]`
                        || (matches!(previous, "(" | ",") && matches!(next, "=" | ":"))
                } else {
                    (after_type && matches!(next, ";" | "," | "=" | "{" | "=>" | "[" | "}" | ""))
                        // `int IFoo.n { get; }`
                        || (previous == "." && matches!(next, "{" | "=>"))
                        // `int a, n;` and the members of an enum
                        || (matches!(previous, "," | "{" | "")
                            && matches!(next, ";" | "," | "=" | "[" | "}" | ""))
                };
                if declared && !open.seen.insert(plain(token)) {
                    return true;
                }
            }
            _ => {}
        }
        previous = token;
        token = next;
    }
    false
}

/// The tokens of a C# text, past space, comments and directive lines.
pub(super) struct Tokens<'a>(pub(super) &'a str);

impl<'a> Tokens<'a> {
    /// A word (with its `@`), a number, `=>`, `==`, the quote that opened a
    /// literal, or one character. Empty at the end, and `None` if a literal or
    /// a comment has no end.
    pub(super) fn next(&mut self) -> Option<&'a str> {
        loop {
            self.0 = self.0.trim_start();
            if self.0.starts_with("//") || self.0.starts_with('#') {
                self.0 = self.0.split_once('\n').map_or("", |(_, after)| after);
            } else if let Some(comment) = self.0.strip_prefix("/*") {
                self.0 = comment.split_once("*/")?.1;
            } else {
                break;
            }
        }
        let prefix = self.0.len() - self.0.trim_start_matches(['$', '@']).len();
        if self.0.get(prefix..)?.starts_with(['"', '\'']) {
            return self.literal(prefix);
        }
        let len = match self.0.chars().next() {
            None => 0,
            Some(c) if is_word(c) || c == '@' => self
                .0
                .char_indices()
                .find(|&(i, c)| i > 0 && !is_word(c))
                .map_or(self.0.len(), |(i, _)| i),
            Some(c) => ["=>", "=="]
                .iter()
                .find(|s| self.0.starts_with(**s))
                .map_or(c.len_utf8(), |s| s.len()),
        };
        let (token, after) = self.0.split_at(len);
        self.0 = after;
        Some(token)
    }

    /// Takes a literal off that starts with `prefix` bytes of `$` and `@`.
    fn literal(&mut self, prefix: usize) -> Option<&'a str> {
        let (prefix, text) = self.0.split_at(prefix);
        let quotes = text.len() - text.trim_start_matches('"').len();
        let holes = prefix.matches('$').count();
        let (quote, body) = text.split_at(1);
        if quotes >= 3 && !prefix.contains('@') {
            // `"""`: ends at as many quotes, and `$$"""` has holes `{{x}}`.
            let (end, mut rest) = text.split_at(quotes);
            loop {
                let at = rest.find(['"', '{'])?;
                rest = rest.get(at..)?;
                let braces = rest.len() - rest.trim_start_matches('{').len();
                if rest.starts_with(end) {
                    self.0 = rest.trim_start_matches('"');
                    return Some(quote);
                }
                rest = rest.get(braces.max(1)..)?;
                if holes > 0 && braces >= holes {
                    rest = Self::hole(rest)?;
                }
            }
        }
        let verbatim = prefix.contains('@');
        let mut rest = body;
        loop {
            let at = rest.find(['\\', '"', '\'', '{', '\n'])?;
            let (found, after) = rest.get(at..)?.split_at(1);
            rest = after;
            match found {
                _ if found == quote => {
                    if verbatim && rest.starts_with('"') {
                        rest = rest.get(1..)?;
                    } else {
                        self.0 = rest;
                        return Some(quote);
                    }
                }
                "\\" if !verbatim => {
                    let mut chars = rest.chars();
                    chars.next()?;
                    rest = chars.as_str();
                }
                "{" if holes > 0 => {
                    rest = match rest.strip_prefix('{') {
                        Some(after) => after,
                        None => Self::hole(rest)?,
                    };
                }
                "\n" if !verbatim => return None,
                _ => {}
            }
        }
    }

    /// What follows the `}` of a hole whose `{` was just read.
    fn hole(text: &'a str) -> Option<&'a str> {
        let mut tokens = Tokens(text);
        let mut depth = 0usize;
        loop {
            match tokens.next()? {
                "" => return None,
                "{" => depth += 1,
                "}" if depth == 0 => return Some(tokens.0),
                "}" => depth -= 1,
                _ => {}
            }
        }
    }
}

fn is_word(c: char) -> bool {
    match c {
        '_' => true,
        _ if c.is_ascii() => c.is_ascii_alphanumeric(),
        // No operator is outside ASCII, so what is there belongs to a name.
        _ => !c.is_whitespace(),
    }
}

pub(super) fn is_name(token: &str) -> bool {
    token.starts_with(|c| c == '@' || (is_word(c) && !c.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::super::assert_asked;
    use super::*;

    fn csharp() -> Language {
        Language::from_name("csharp").unwrap()
    }

    fn new_repeat(merged: &str) -> bool {
        doubled(csharp(), [""; 3], merged)
    }

    #[test]
    fn units_parse_in_every_wrap() {
        for text in [
            "namespace N;\nclass S { int n; int n; }\n",
            "}\n\nclass S { int n; int n; }\n",
            "class S {\n  int n; int n;\n",
            "[A(n = 1, n = 2)]\npublic int P { get; set; }\n",
            "[A(n = 1, n = 2)]\npublic S(int a) { }\n",
            "[A(n = 1, n = 2)]\nRED = 1,\n",
            "[A(n = 1, n = 2)]\npublic int P { get; set; }\n}\n",
        ] {
            assert!(new_repeat(text), "{text}");
        }
    }

    #[test]
    fn what_is_a_repeat() {
        for (merged, want) in [
            ("class S { int n; string n => 1; }", true),
            ("class S { int a, n; event E n; }", true),
            ("class S { fixed int n[8]; int n; }", true),
            ("class S { int @n; int n; }", true),
            ("class S { (int, int) n; int? n; }", true),
            ("class S { int I.n => 1; int I . n => 2; }", true),
            ("class S { int I.n => 1; int J.n => 2; int n; }", false),
            ("interface S { int n { get; } int n { get; } }", true),
            ("enum S { n, n }", true),
            ("enum S { n, [A] n = 2, }", true),
            ("enum S { n, N }", false),
            ("record S(int n, string n);", true),
            ("record S(int n, params int[] n);", true),
            ("record struct S(int n, int n);", true),
            ("record S(int n) { int n { get; } = n; }", false),
            ("class S(int n, int n) { }", true),
            ("[A(n = 1, n = 2)] class S { }", true),
            ("[A(n: 1, n: 2)] class S { }", true),
            ("[A(n: 1, n = 2)] class S { }", false),
            ("[A(n = 1), B(n = 1)] class S { }", false),
            ("class S { void n(int a) { } void n(long a) { } }", false),
            ("class S { S(int a) { } S(long a) { } int a; }", false),
            (
                "class S { int this[int a] => 1; int this[long a] => 1; }",
                false,
            ),
            (
                "partial class S { int n; } partial class S { int m; }",
                false,
            ),
            ("class S { partial class T { } partial class T { } }", false),
            (
                "class S { partial int n { get; } partial int n { get => 1; } }",
                false,
            ),
            (
                "class S { partial int n { get => 2; } partial int n { get => 1; } }",
                true,
            ),
            ("class S { int n; class T { int n; } }", false),
            ("class S { void f() { int n; { int n; } } }", false),
            // What stands before a name can hide it.
            ("class S { string a = \"{\"; int n; int n; }", true),
            ("class S { string a = @\"\\\"; int n; int n; }", true),
            ("class S { string a = @\"\"\"{\"; int n; int n; }", true),
            (
                "class S { string a = $\"{b[\"}\"]} {{\"; int n; int n; }",
                true,
            ),
            ("class S { string a = $@\"{b}\n{{\"; int n; int n; }", true),
            (
                "class S { string a = \"\"\"\n \" {\n\"\"\"; int n; int n; }",
                true,
            ),
            (
                "class S { string a = $$\"\"\"{ {{b}} \"\"\"; int n; int n; }",
                true,
            ),
            ("class S { char a = '\"', b = '\\''; int n; int n; }", true),
            ("class S { // it's {\n int n; /* { */ int n; }", true),
            (
                "class S {\n#region it's {\n int n; int n;\n#endregion\n}",
                true,
            ),
            // What can't be read.
            ("class S { int n; int n; ) }", false),
        ] {
            assert_eq!(new_repeat(merged), want, "{merged}");
        }
        assert!(!doubled(Language::TypeScript, [""; 3], "enum S { n, n }"));
    }

    #[test]
    fn repeats_of_the_inputs_are_explained() {
        let once = "class S { int n; }";
        let twice = "class S { int n; int n; }";
        let both = "class S { int n; int n; } class T { int n; int n; }";
        for (texts, merged, want) in [
            ([twice, twice, twice], twice, false),
            ([once, twice, once], twice, false),
            ([once, twice, twice], twice, false),
            ([once, once, once], twice, true),
            ([twice, once, once], twice, true),
            ([twice, twice, twice], both, true),
            (["class S { int n; ) }", once, once], twice, false),
        ] {
            assert_eq!(doubled(csharp(), texts, merged), want, "{texts:?} {merged}");
        }
    }

    #[test]
    fn conditions_decide_what_is_compiled_together() {
        for (members, want) in [
            ("#if A\nint n;\n#endif\n#if B\nint n;\n#endif", false),
            ("#if A\nint n;\n#endif\n#if A\nint n;\n#endif", true),
            ("#if A\nint n;\n#endif\nint n;", true),
            ("#if A\nint n;\n#else\nint n;\n#endif", false),
            (
                "#if A\nint n;\n#elif B\nint n;\n#else\nint n;\n#endif",
                false,
            ),
            ("#if A\nint n;\nint n;\n#endif", true),
            ("#if A\n#else\nint n;\nint n;\n#endif", true),
            ("#if A\n#elif B\n#else\nint n;\nint n;\n#endif", true),
            ("#if A\nint n;\n#if B\nint n;\n#endif\n#endif", true),
            (
                "#if A\n#if B\nint n;\n#endif\n#endif\n#if B\nint n;\n#endif",
                true,
            ),
            (
                "#if A\n#if B\nint n;\n#endif\n#endif\n#if C\nint n;\n#endif",
                false,
            ),
        ] {
            for text in [
                format!("class S {{\n{members}\n}}\n"),
                format!("enum S {{\n{members}\n}}\n").replace("int n;", "n,"),
            ] {
                assert_eq!(new_repeat(&text), want, "{text}");
            }
        }
    }

    #[test]
    fn only_a_text_with_the_sign_is_parsed() {
        for text in [
            "class S {\n  int a() { return 1; }\n  int b() { return 1; }\n}\n",
            "class S {\n  void f(int id) => h(id);\n  void g(int id) => h(id);\n}\n",
            "void f() {\n  int i = 0;\n  i = 1;\n  i = 2;\n}\n",
            "void f() {\n  g($\"{id} {id}\");\n  return id;\n}\n",
            "class A : B, C { }\nclass D : B, C { }\n",
            "enum S { A, B, C }",
        ] {
            assert!(!may_repeat(text), "{text}");
        }
        for text in ["a = \"", "/* ", "a = $\"{b", "a = \"\"\" \""] {
            assert!(may_repeat(text), "{text}");
        }
    }

    #[test]
    fn is_asked_about_a_list_in_a_function_and_a_renamed_type() {
        let base = "class F\n{\n    void G()\n    {\n        A();\n        B();\n        C();\n        D();\n    }\n}\n";
        let ours = base.replace("A();\n", "TWICE();\n        A();\n");
        let theirs = base.replace("D();\n", "D();\n        TWICE(2);\n");
        let renamed = ours.replace("class F", "class Renamed");
        for ours in [&ours, &renamed] {
            let texts = [base, ours, &theirs];
            assert_asked("doubled_members_csharp", "TWICE", "F.cs", texts);
        }
    }
}
