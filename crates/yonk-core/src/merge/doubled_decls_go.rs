//! A name that both sides added to one Go list of declarations, at different
//! places (bead yonk-pzb8d): the parameters of a function, or a `const (` or
//! `var (` group.
//!
//! ```go
//! func f(
//!     n int, // ours
//!     b int,
//!     n string, // theirs
//! ) {}
//! ```
//!
//! The line merge keeps both, and Go refuses the second: `n redeclared`.
//! Tree-sitter accepts it. Like `go_interface_methods`, [`doubled`] matches no
//! list between versions: it looks at a clean result and asks whether more of
//! its lists repeat a name than the inputs explain, so a repeat that base or a
//! side already has is left alone. The types and values don't matter: Go
//! refuses the same declaration twice too.
//!
//! The receiver, parameters and results of one function are one list, as Go
//! gives them one scope. Two functions, or two groups, never are: one may
//! shadow the other. `_` may repeat.
//!
//! The cases of a type switch belong to `local_cases_go`, the fields of a
//! `struct` to `go_struct_fields` and the methods of an `interface` to
//! `go_interface_methods`. The parameters of an interface's method are not
//! checked.
//!
//! It can only refuse a clean result, never make one. Text that doesn't parse
//! is not judged.

use crate::parse::{named_children, parse_with_tree};
use crate::Language;
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

/// Code to put before and after a unit so that it parses, tried in order: a
/// unit may be one spec of a `type (` or `var (` group.
const WRAPS: [(&str, &str); 3] = [("", ""), ("type (\n", "\n)\n"), ("var (\n", "\n)\n")];

/// Whether the clean merge `merged` of `texts` (`[base, ours, theirs]`: one
/// unit or whole files) has a name twice in a list where no input does.
pub(super) fn doubled(lang: Language, texts: [&str; 3], merged: &str) -> bool {
    #[cfg(test)]
    if super::stand_in("doubled_decls_go", merged) {
        return true;
    }
    if lang != Language::Go || !may_repeat(merged) {
        return false;
    }
    // The inputs are parsed only when there is a repeat to explain.
    let Some(found) = repeats(merged).filter(|f| !f.is_empty()) else {
        return false;
    };
    let [Some(base), Some(ours), Some(theirs)] = texts.map(repeats) else {
        return false;
    };
    let count = |m: &HashMap<String, usize>, name: &str| m.get(name).copied().unwrap_or(0);
    found.iter().any(|(name, &n)| {
        n > (count(&ours, name) + count(&theirs, name)).saturating_sub(count(&base, name))
    })
}

/// For each name that a list of `text` declares more than once, how many lists
/// do. `None` if `text` parses in none of the wraps.
fn repeats(text: &str) -> Option<HashMap<String, usize>> {
    // A unit can start with the end of the block above it.
    let text = text.trim_start_matches(|c: char| c.is_whitespace() || "})];,".contains(c));
    WRAPS.iter().find_map(|(before, after)| {
        let wrapped = [before, text, after].concat();
        let parsed = parse_with_tree(Language::Go, &wrapped).ok()?;
        let mut out = HashMap::new();
        let mut work = vec![parsed.tree.root_node()];
        while let Some(node) = work.pop() {
            let children = named_children(node);
            let (list, declarations) = match node.kind() {
                "function_declaration"
                | "method_declaration"
                | "func_literal"
                | "function_type" => ("param", parameters(node)),
                "const_declaration" | "var_spec_list" => ("decl", children.clone()),
                _ => ("", Vec::new()),
            };
            for name in repeated(&declarations, &wrapped) {
                *out.entry(format!("{list} {name}")).or_insert(0) += 1;
            }
            work.extend(children);
        }
        Some(out)
    })
}

/// The declarations in the receiver, parameters and results of `function`.
fn parameters(function: Node) -> Vec<Node> {
    ["receiver", "parameters", "result"]
        .iter()
        .filter_map(|field| function.child_by_field_name(field))
        .filter(|list| list.kind() == "parameter_list")
        .flat_map(named_children)
        .collect()
}

/// The names that `declarations`, those of one list, declare more than once.
fn repeated<'a>(declarations: &[Node], src: &'a str) -> HashSet<&'a str> {
    let mut seen = HashSet::new();
    let mut twice = HashSet::new();
    for node in declarations {
        if !matches!(
            node.kind(),
            "const_spec" | "var_spec" | "parameter_declaration" | "variadic_parameter_declaration"
        ) {
            continue;
        }
        let mut cursor = node.walk();
        // The commas between the names can carry the field too.
        let names = node
            .children_by_field_name("name", &mut cursor)
            .filter(|n| n.kind() == "identifier")
            .filter_map(|n| src.get(n.byte_range()));
        twice.extend(names.filter(|&name| name != "_" && !seen.insert(name)));
    }
    twice
}

/// Whether a list of `text` may declare a name twice: if not, it is not
/// parsed. It reads tokens only, so it can say yes for nothing (the types of
/// `func(int, int)`), but it never misses a repeat in valid syntax.
fn may_repeat(text: &str) -> bool {
    /// An open bracket, or the text around them all.
    #[derive(Default)]
    struct Open<'a> {
        list: List,
        /// The names declared so far, if this is a list.
        names: HashSet<&'a str>,
        /// The names of the function whose header is being read in here.
        header: Option<HashSet<&'a str>>,
    }
    #[derive(Default, PartialEq)]
    enum List {
        #[default]
        No,
        Parameters,
        Group,
    }

    let mut around: Vec<Open> = Vec::new();
    let mut open = Open::default();
    // The last token, and the last that is no line end.
    let (mut last, mut before) = (Token::LineEnd, Token::LineEnd);
    for token in Tokens(text) {
        match token {
            Token::Word("func") => open.header = Some(HashSet::new()),
            Token::Word(name) => {
                let declares = match open.list {
                    List::No => false,
                    List::Parameters => matches!(before, Token::Mark('(' | ',')),
                    List::Group => {
                        matches!(last, Token::Mark('(' | ',' | ';') | Token::LineEnd)
                    }
                };
                if declares && name != "_" && !open.names.insert(name) {
                    return true;
                }
            }
            // The end of a header without a body.
            Token::LineEnd if before == Token::Mark(')') => open.header = None,
            Token::LineEnd => {}
            Token::Mark(mark @ ('(' | '[' | '{')) => {
                let mut inner = Open::default();
                if mark == '{' {
                    // A body, or the type of a result, which is the last part.
                    open.header = None;
                } else if mark == '(' {
                    if matches!(before, Token::Word("const" | "var")) {
                        inner.list = List::Group;
                    } else if let Some(names) = open.header.take() {
                        inner.list = List::Parameters;
                        inner.names = names;
                    }
                }
                around.push(std::mem::replace(&mut open, inner));
            }
            Token::Mark(')' | ']' | '}') => {
                // A unit can start with the end of the block above it.
                let outer = around.pop().unwrap_or_default();
                let inner = std::mem::replace(&mut open, outer);
                if inner.list == List::Parameters {
                    open.header = Some(inner.names);
                }
            }
            Token::Mark(_) => {}
        }
        if token != Token::LineEnd {
            before = token;
        }
        last = token;
    }
    false
}

/// What [`may_repeat`] needs to know of a piece of Go.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Token<'a> {
    /// A name or a keyword.
    Word(&'a str),
    /// Any other character. A literal is the first one of it.
    Mark(char),
    LineEnd,
}

/// The tokens of the rest of a text, without comments.
struct Tokens<'a>(&'a str);

impl<'a> Iterator for Tokens<'a> {
    type Item = Token<'a>;

    fn next(&mut self) -> Option<Token<'a>> {
        loop {
            let text = self.0;
            let first = text.chars().next()?;
            let rest = text.get(first.len_utf8()..)?;
            let (token, rest) = match first {
                '\n' => (Some(Token::LineEnd), rest),
                _ if first.is_whitespace() => (None, rest),
                '/' if rest.starts_with('/') => (
                    None,
                    rest.find('\n')
                        .and_then(|end| rest.get(end..))
                        .unwrap_or(""),
                ),
                '/' if rest.starts_with('*') => {
                    let body = rest.get(1..)?;
                    let (comment, rest) = body.split_once("*/").unwrap_or((body, ""));
                    // To Go, a comment with a line end in it is one.
                    (comment.contains('\n').then_some(Token::LineEnd), rest)
                }
                '`' => (
                    Some(Token::Mark(first)),
                    rest.split_once('`').map_or("", |(_, rest)| rest),
                ),
                '"' | '\'' => (Some(Token::Mark(first)), after_quoted(rest, first)),
                _ if is_word(first) => {
                    let end = text.find(|c| !is_word(c)).unwrap_or(text.len());
                    let (word, rest) = text.split_at_checked(end)?;
                    let token = match first.is_ascii_digit() {
                        true => Token::Mark(first),
                        false => Token::Word(word),
                    };
                    (Some(token), rest)
                }
                _ => (Some(Token::Mark(first)), rest),
            };
            self.0 = rest;
            if token.is_some() {
                return token;
            }
        }
    }
}

fn is_word(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}

/// What follows the string or rune whose content starts `text`. One that is
/// not closed ends with its line.
fn after_quoted(text: &str, quote: char) -> &str {
    let mut escaped = false;
    for (at, c) in text.char_indices() {
        if c == '\n' {
            return text.get(at..).unwrap_or("");
        }
        if c == quote && !escaped {
            return text.get(at + 1..).unwrap_or("");
        }
        escaped = c == '\\' && !escaped;
    }
    ""
}

#[cfg(test)]
mod tests {
    use super::super::assert_asked;
    use super::*;

    const GO: Language = Language::Go;

    /// Whether `text` is refused as a merge of texts without any list.
    fn refused(text: &str) -> bool {
        doubled(GO, [""; 3], text)
    }

    #[test]
    fn units_parse_in_every_wrap() {
        for shell in [
            "package p\n\nfunc f($) {}\n",
            "func f($) {}\n",
            "}\n\nfunc f($) {}\n",
            "func f[T interface{ ~int }]($) {}\n",
            "func (t *T) f($) {}\n",
            "func f() ($) { return }\n",
            "func f(g func($)) {}\n",
            "func f() { g(func($) {}) }\n",
            "func f() {\n\tvar a = \")\"\n\tg := func($) {}\n}\n",
            "var f = func($) {}\n",
            "\tf = func($) {}\n",
            "type F func($) error\n",
            "\tF func($) error\n",
            "type S struct { f func($) }\n",
            "type (\n\tF func($)\n)\n",
        ] {
            for [one, two] in [["n int", "n string"], ["n int", "n ...string"]] {
                let [b, o, t, m] = [
                    "b int".to_owned(),
                    format!("{one}, b int"),
                    format!("b int, {two}"),
                    format!("{one}, b int, {two}"),
                ]
                .map(|list| shell.replace('$', &list));
                assert!(doubled(GO, [&b, &o, &t], &m), "{m}");
                let [b, o, t, m] = [b, o, t, m].map(|s| s.replace('\n', "\r\n"));
                assert!(doubled(GO, [&b, &o, &t], &m), "{m:?}");
            }
        }
    }

    #[test]
    fn repeats_are_refused() {
        for text in [
            "func f(a, n int, n string) {}\n",
            "func f(n, a int, b, n string) {}\n",
            "func f(\n\tn int, // c\n\t// n\n\t/* , */ n string,\n) {}\n",
            "func f(/* a\n */ n /* b */, n int) {}\n",
            "func (n T) f(n int) {}\n",
            "func (n T) f() (n int) { return }\n",
            "func f(n int) (a int, n error) { return }\n",
            "func f(a interface{}, n struct{ b int }, n int) {}\n",
            "func f(é, é int) {}\n",
            "func f() {\n\tconst (\n\t\tn = 1\n\t\tb\n\t\tn\n\t)\n}\n",
            "func f() {\n\tconst (n = 1; n = 2;)\n}\n",
            "func f() {\n\tvar (\n\t\ta, n int\n\t\tn = \")\"\n\t)\n}\n",
            "func f() {\n\tvar (\n\t\ta,\n\t\tn = g(1, 2),\n\t\t2\n\t\tn string\n\t)\n}\n",
            "func f() {\n\tvar (\n\t\tn int; a = `\n)`\n\t\tn = 1\n\t)\n}\n",
            "func f() {\n\tvar (\n\t\tn = func(a int) {\n\t\t\tg()\n\t\t}\n\t\tn = 1\n\t)\n}\n",
            "const (\n\tn = 1\n\tn = 2\n)\n",
        ] {
            assert!(refused(text), "{text}");
            assert!(refused(&text.replace('\n', "\r\n")), "{text} (CRLF)");
        }
    }

    #[test]
    fn what_is_no_repeat_is_left_alone() {
        for text in [
            "",
            "func f(_ int, _ string) {}\n",
            "func f(int, int) (int, error)\n",
            "func f(n int, g func(n int)) {}\n",
            "func f(n int) { g(func(n int) {}) }\n",
            "func f(n int) { const (n = 1;) }\n",
            "func f(n int) {}\nfunc g(n int) {}\n",
            "func f() { { const (n = 1;) }; { const (n = 1;) } }\n",
            "func f() {\n\tconst (\n\t\t_ = 1\n\t\t_ = 2\n\t)\n}\n",
        ] {
            assert!(repeats(text).is_some_and(|r| r.is_empty()), "{text}");
            assert!(!refused(text), "{text}");
        }
        for text in [
            "func f(n int, n string {}\n",
            "func f() { const (\n\tn = 1\n\tn = 2\n",
        ] {
            assert!(may_repeat(text) && repeats(text).is_none(), "{text}");
            assert!(!refused(text), "{text}");
        }
        let twice = "func f(n int, n string) {}\n";
        assert!(refused(twice));
        assert!(!doubled(Language::TypeScript, [""; 3], twice));
        // An input that can't be read explains nothing: no judgement.
        assert!(!doubled(GO, ["", "func f(n int, n", ""], twice));
    }

    #[test]
    fn repeats_of_the_inputs_are_explained() {
        for [once, twice, both] in [
            [
                "func f(n int) {}\n",
                "func f(n, n int) {}\n",
                "func f(n, n int) {}\nfunc g(n, n int) {}\n",
            ],
            [
                "const (n = 1;)\n",
                "const (n = 1; n = 2;)\n",
                "const (n = 1; n = 2;)\nvar (n = 1; n = 2;)\n",
            ],
        ] {
            for (texts, merged, want) in [
                ([twice, twice, twice], twice, false),
                ([once, twice, once], twice, false),
                ([once, once, twice], twice, false),
                ([once, twice, twice], twice, false),
                ([once, once, once], twice, true),
                ([twice, twice, twice], both, true),
                ([once, twice, once], both, true),
            ] {
                assert_eq!(doubled(GO, texts, merged), want, "{texts:?} {merged}");
            }
        }
        // A parameter does not explain a constant.
        let parameters = "func f(n, n int) {}\n";
        assert!(doubled(GO, [parameters; 3], "const (n = 1; n = 2;)\n"));
    }

    #[test]
    fn only_text_with_a_repeat_is_parsed() {
        for (text, want) in [
            ("package p\n\ntype T struct {\n\tn int\n\tm int\n}\n", false),
            ("var n = 1\nvar m = f(n, n)\n", false),
            (
                "func f(a int, b string) (c int, err error) { g(a, a) }\n",
                false,
            ),
            ("func f(n int) {}\nfunc g(n int) {}\n", false),
            ("type F func(n int)\nvar x = (n)\n", false),
            ("func f() {\n\tvar (\n\t\ta = n\n\t\tb = n\n\t)\n}\n", false),
            ("// func f(n int, n int)\n", false),
            ("var s = `func f(n int, n int)`\n", false),
            ("func f(a interface{}, n int, n int)", true),
            (
                "func f() { a := \")\"; const (\nn = ')'\nn = '\\''\n) }",
                true,
            ),
            ("func f(\n\tn int,\n\tn int,\n)", true),
            ("var (\n\tn int\n\ta int /*\n*/ n int\n)", true),
            // Broken text: no panic.
            ("func f(", false),
            ("const (", false),
            (")]}func f(n int) }", false),
            ("func f(\"n", false),
            ("func f('\\", false),
            ("func f(`é", false),
            ("func f(/*é", false),
            ("func f(/", false),
            ("é", false),
        ] {
            assert_eq!(may_repeat(text), want, "{text}");
        }
    }

    #[test]
    fn renamed_container() {
        let base = "\
package p

type Kind struct {
	alpha int
	bravo int
	delta int
	gamma int
	kappa int
	omega int
	sigma int
	theta int
}
";
        // The fields have different names (`go_struct_fields` refuses a doubled
        // one): the stand-in looks for their type.
        let ours = base
            .replace("\talpha int\n", "\talpha int\n\tnova twice\n")
            .replace("Kind", "Renamed");
        let theirs = base.replace("\ttheta int\n", "\ttheta int\n\tother *twice\n");
        assert_asked("doubled_decls_go", "twice", "f.go", [base, &ours, &theirs]);
    }

    #[test]
    fn list_in_function() {
        let base = "\
package p

func f() {
	var (
		alpha int
		bravo int
		delta int
		gamma int
		kappa int
		omega int
		sigma int
		theta int
	)
}
";
        // Different names, as above.
        let ours = base.replace("\t\talpha int\n", "\t\talpha int\n\t\tnova twice\n");
        let theirs = base.replace("\t\ttheta int\n", "\t\ttheta int\n\t\tother twice\n");
        assert_asked("doubled_decls_go", "twice", "f.go", [base, &ours, &theirs]);
    }
}
