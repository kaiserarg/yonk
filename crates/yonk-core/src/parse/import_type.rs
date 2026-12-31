//! A second try for TypeScript files with `typeof import("./x")` as a type
//! argument of a call: `importOriginal<typeof import("./x")>()`, as many
//! tests that mock a module have it.
//!
//! tree-sitter-typescript reads that `<` as "less than", because it takes
//! `import(` after `typeof` for a call. Then `()` is a syntax error, and
//! `f<typeof import("./x")>(y)` is silently two comparisons. It reads
//! `f<typeof name("./x")>()` as it should, so the file is parsed once more
//! from a copy of the same length with a name for those `import`. The copy
//! never leaves the parser: only the tree's byte ranges are used, and all text
//! is read from the original source. In that tree such an `import` is an
//! `identifier` with the text `import`, see [`is_import`].

use super::{bounded_parse, with_parser, Grammar};
use crate::Language;
use tree_sitter::{Node, Tree};

const IMPORT: &str = "import";
/// As long as [`IMPORT`], and no keyword.
const NAME: &str = "xxxxxx";

/// A source with a name for some of its `import`.
pub(super) struct Masked {
    pub(super) src: String,
    at: Vec<usize>,
}

/// The tree of `src` with a name for each `import` that `first`, the tree from
/// the first parse, reads as part of an expression. It may still have errors,
/// but only if `first` has: then see [`Masked::fits`] once they are gone.
/// At most one more parse, and none for a file without a `typeof import(`
/// outside of a type.
pub(super) fn reparse(
    lang: Language,
    grammar: Grammar,
    first: &Tree,
    src: &str,
) -> Option<(Tree, Masked)> {
    if !matches!(lang, Language::TypeScript | Language::Tsx) {
        return None;
    }
    let root = first.root_node();
    let broken = root.has_error();
    let at: Vec<usize> = typeof_imports(src)
        .filter(|&i| match node_at(root, i) {
            // Around an error, any token can be misread.
            Some(node) => !in_type_query(node) && (broken || node.kind() == IMPORT),
            None => broken,
        })
        .collect();
    if at.is_empty() {
        return None;
    }
    let mut copy = src.to_string();
    for &i in &at {
        copy.replace_range(i..i + IMPORT.len(), NAME);
    }
    let tree = with_parser(lang, grammar, |parser| bounded_parse(parser, &copy))
        .ok()?
        .ok()?;
    let masked = Masked { src: copy, at };
    let good = if tree.root_node().has_error() {
        broken
    } else {
        masked.fits(&tree)
    };
    good.then_some((tree, masked))
}

impl Masked {
    /// Whether each name in `tree` that stands for an `import` is in a type and
    /// loads a string, so the tree is that of the original source: a type can't
    /// be `typeof import(x)`, but the grammar takes `typeof name(x)`. In a
    /// comment, a string or JSX text the name changes nothing.
    pub(super) fn fits(&self, tree: &Tree) -> bool {
        self.at.iter().all(|&i| {
            node_at(tree.root_node(), i).is_some_and(|n| {
                n.byte_range() != (i..i + NAME.len()) || (in_type_query(n) && loads_a_string(n))
            })
        })
    }
}

/// Whether `callee`, the function of a call, is the `import` of `import("./x")`.
pub(crate) fn is_import(callee: Node, src: &str) -> bool {
    match callee.kind() {
        IMPORT => true,
        // No name can be `import`: it was read by [`reparse`].
        "identifier" => src.get(callee.byte_range()) == Some(IMPORT),
        _ => false,
    }
}

/// Offsets of each `import` between a `typeof` and a `(`.
fn typeof_imports(src: &str) -> impl Iterator<Item = usize> + '_ {
    src.match_indices(IMPORT).map(|(i, _)| i).filter(move |&i| {
        let (before, after) = (&src[..i], &src[i + IMPORT.len()..]);
        let bare = before.trim_end();
        bare.len() < before.len() && bare.ends_with("typeof") && after.trim_start().starts_with('(')
    })
}

fn node_at(root: Node, at: usize) -> Option<Node> {
    root.descendant_for_byte_range(at, at + IMPORT.len())
}

/// Whether `node` is the `import` of the type `typeof import("./x")`, maybe
/// with members: `typeof import("./x").a`.
fn in_type_query(node: Node) -> bool {
    let mut at = node.parent();
    while let Some(n) = at {
        at = match n.kind() {
            "type_query" => return true,
            // The keyword is a node in a node.
            IMPORT => n.parent(),
            "call_expression" | "member_expression" | "subscript_expression" => n.parent(),
            _ => None,
        };
    }
    false
}

/// Whether `callee` is the function of a call whose first argument is a string.
fn loads_a_string(callee: Node) -> bool {
    let arguments = callee
        .parent()
        .and_then(|call| call.child_by_field_name("arguments"));
    arguments.is_some_and(|arguments| {
        let mut c = arguments.walk();
        let first = arguments
            .named_children(&mut c)
            .find(|n| n.kind() != "comment");
        first.is_some_and(|n| n.kind() == "string")
    })
}

#[cfg(test)]
mod tests {
    use super::super::{parse_with_tree, ParseError, CACHED_PARSES};
    use super::*;

    const LANGS: [Language; 2] = [Language::TypeScript, Language::Tsx];

    /// The tree of `src`, and how many parses it took.
    fn parse(lang: Language, src: &str) -> (Result<Tree, ParseError>, usize) {
        let before = CACHED_PARSES.with(|n| n.get());
        let tree = parse_with_tree(lang, src).map(|p| p.tree.clone());
        (tree, CACHED_PARSES.with(|n| n.get()) - before)
    }

    /// `§` stands for `import("./x")`. The tree is that of the same code with
    /// `name("./x")`, and the text of each node is still that of the file.
    #[test]
    fn an_import_type_as_a_type_argument_is_read_as_a_type() {
        for code in [
            "const a = await importOriginal<typeof §>();",
            "const a = await importOriginal<\n  typeof §\n>();",
            "const a = await vi.importActual<typeof §>('./x');",
            "f<typeof §>(a, b);",
            "f<typeof §, A>();",
            "f<typeof §, A>(b);",
            "f<typeof § | A>(b);",
            "f<typeof §.default>();",
            "f<typeof §['a']>();",
            "f<(typeof §)['a']>();",
            "f<typeof §[]>();",
            "a?.b<typeof §>();",
            "f<typeof §>;",
            "class A extends B<typeof §> {}",
            "f<typeof §>();\ng<typeof §>(a);",
        ] {
            let src = code.replace('§', "import(\"./x\")");
            let named = code.replace('§', "foobar(\"./x\")");
            for lang in LANGS {
                let (tree, parses) = parse(lang, &src);
                let tree = tree.unwrap_or_else(|e| panic!("{lang:?} {src}: {e}"));
                let want = parse(lang, &named).0.expect("the same with a name");
                let sexp = tree.root_node().to_sexp();
                assert_eq!(sexp, want.root_node().to_sexp(), "{lang:?} {src}");
                assert!(!sexp.contains("binary_expression"), "{lang:?} {sexp}");
                assert_eq!(parses, 2, "{lang:?} {src}");
                for at in typeof_imports(&src) {
                    let node = node_at(tree.root_node(), at).unwrap();
                    assert!(is_import(node, &src), "{lang:?} {src}");
                }
            }
        }
    }

    #[test]
    fn a_file_that_is_read_right_is_parsed_once() {
        for src in [
            "type T = typeof import('./x');",
            "let a: P<typeof import('./x')>;",
            "f<A, typeof import('./x')>();",
            "f<Partial<typeof import('./x')>>();",
            "// f<typeof import('./x')>()\nf('<typeof import(1)>');",
            "const a = await import('./x');",
            "const a = typeof import.meta;",
        ] {
            for lang in LANGS {
                let (tree, parses) = parse(lang, src);
                assert!(tree.is_ok(), "{lang:?} {src}");
                assert_eq!(parses, 1, "{lang:?} {src}");
            }
        }
    }

    /// `typeof` of a loaded module, as a value, is no type.
    #[test]
    fn a_comparison_stays_one() {
        for src in [
            "const a = b < typeof import('./x');",
            "const a = typeof import('./x');",
        ] {
            for lang in LANGS {
                let tree = parse(lang, src).0.unwrap();
                let sexp = tree.root_node().to_sexp();
                assert!(sexp.contains("function: (import)"), "{lang:?} {sexp}");
                assert!(!sexp.contains("type_query"), "{lang:?} {sexp}");
            }
        }
    }

    /// Only a string can name the module of a type.
    #[test]
    fn a_module_that_is_no_string_is_no_type() {
        for arg in ["common", "", "`./x`", "'./' + x", "/* './x' */ common"] {
            for lang in LANGS {
                let src = format!("const a = f<typeof import({arg})>();");
                assert!(parse(lang, &src).0.is_err(), "{lang:?} {src}");
                // Beside one that is a type.
                let src = format!("f<typeof import('./x')>();\n{src}");
                assert!(parse(lang, &src).0.is_err(), "{lang:?} {src}");
            }
        }
        for lang in LANGS {
            let src = "const a = f<typeof import(/* x */ './x')>();";
            assert!(parse(lang, src).0.is_ok(), "{lang:?}");
            // Two comparisons.
            let tree = parse(lang, "f<typeof import(x)>(y);").0.unwrap();
            let sexp = tree.root_node().to_sexp();
            assert!(!sexp.contains("type_query"), "{lang:?} {sexp}");
        }
    }

    #[test]
    fn another_error_stays_an_error_at_its_own_place() {
        let src = "const a = await f<typeof import('./x')>();\nconst b = ((;\n";
        for lang in LANGS {
            match parse(lang, src).0 {
                Err(ParseError::Syntax { offset, .. }) => {
                    assert!(offset >= src.find("const b").unwrap(), "{lang:?} {offset}");
                }
                other => panic!("{lang:?}: {other:?}"),
            }
        }
        // Two errors, of which the second is a value after `typeof`.
        let src = "f<typeof import('./x')>();\nconst a = typeof import('./y');\n";
        assert!(parse(Language::TypeScript, src).0.is_err());
    }

    #[test]
    fn with_a_bare_ampersand_in_jsx_text() {
        let src = "const a = await f<typeof import('./x')>();\nconst b = <p>A & B typeof import(c)</p>;\n";
        let (tree, parses) = parse(Language::Tsx, src);
        assert!(tree.is_ok(), "{tree:?}");
        assert_eq!(parses, 3);
    }

    #[test]
    fn javascript_has_no_types() {
        let src = "const a = f<typeof import('./x')>();";
        assert!(parse(Language::JavaScript, src).0.is_err());
    }
}
