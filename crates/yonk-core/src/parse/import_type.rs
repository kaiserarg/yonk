//! A second try for TypeScript files with an import type as the first type
//! argument of a call: `importOriginal<typeof import("./x")>()`, as many tests
//! that mock a module have it, or `useState<import("./x").T>()`.
//!
//! tree-sitter-typescript reads that `<` as "less than", because it takes
//! `import(` there for a call. Then `()` is a syntax error, and
//! `f<typeof import("./x")>(y)` is silently two comparisons. So the file is
//! parsed once more from a copy that it reads as it should:
//!
//! - `f<typeof name("./x")>()`, with a name as long as the `import`. In that
//!   tree the `import` is an `identifier` with the text `import`, see
//!   [`is_import`].
//! - `f<|import("./x").T>()`: only a type can start with a `|`, and it means the
//!   same without it. The `|` is cut out of the tree again, which leaves a
//!   `union_type` of one member that starts with an empty `|`.
//!
//! The copy never leaves the parser: only the tree's byte ranges are used, and
//! all text is read from the original source.

use super::{bounded_parse, with_parser, Grammar};
use crate::Language;
use tree_sitter::{InputEdit, Node, Point, Tree};

const IMPORT: &str = "import";
/// As long as [`IMPORT`], and no keyword.
const NAME: &str = "xxxxxx";
const BAR: &str = "|";

/// A source with a name for some of its `import`, and a `|` before others.
/// Until [`Masked::restore`], the offsets in its tree are those of the copy.
pub(super) struct Masked {
    pub(super) src: String,
    /// Offsets in `src` of each [`NAME`], in order.
    names: Vec<usize>,
    /// Offsets in `src` of each added [`BAR`], in order.
    bars: Vec<usize>,
}

/// The tree of a copy of `src` in which each `import` that `first`, the tree
/// from the first parse, reads as part of an expression is masked. It may still
/// have errors, but only if `first` has: then see [`Masked::fits`] once they are
/// gone. At most one more parse, and none for a file without a `typeof import(`
/// or `<import(` outside of a type.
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
    let mut masked = Masked {
        src: String::new(),
        names: Vec::new(),
        bars: Vec::new(),
    };
    let mut copied = 0;
    for (at, before) in imports(src) {
        let node = node_at(root, at);
        // Around an error, any token can be misread.
        let misread = match before {
            Before::Typeof => node.map_or(broken, |node| {
                !in_type_query(node) && (broken || node.kind() == IMPORT)
            }),
            Before::Less(less) => root
                .descendant_for_byte_range(less, less + 1)
                .and_then(|less| less.parent())
                .map_or(broken, |parent| match parent.kind() {
                    "type_arguments" => false,
                    "binary_expression" => true,
                    _ => broken,
                }),
        };
        if !misread {
            continue;
        }
        masked.src.push_str(&src[copied..at]);
        copied = at;
        match before {
            Before::Typeof => {
                masked.names.push(masked.src.len());
                masked.src.push_str(NAME);
                copied += IMPORT.len();
            }
            Before::Less(_) => {
                masked.bars.push(masked.src.len());
                masked.src.push_str(BAR);
            }
        }
    }
    if masked.names.is_empty() && masked.bars.is_empty() {
        return None;
    }
    masked.src.push_str(&src[copied..]);
    let tree = with_parser(lang, grammar, |parser| bounded_parse(parser, &masked.src))
        .ok()?
        .ok()?;
    let good = if tree.root_node().has_error() {
        broken
    } else {
        masked.fits(&tree)
    };
    good.then_some((tree, masked))
}

impl Masked {
    /// Whether each mask in `tree`, a tree of the copy, is in a type and its
    /// `import` loads a string, so the tree is that of the original source: a
    /// type can't be `typeof import(x)` or `import(x).T`, but the grammar takes
    /// `typeof name(x)` and `import(x).T`. In a comment, a string or JSX text
    /// the mask changes nothing.
    pub(super) fn fits(&self, tree: &Tree) -> bool {
        let root = tree.root_node();
        let named = self.names.iter().all(|&i| {
            node_at(root, i).is_some_and(|n| {
                n.byte_range() != (i..i + NAME.len()) || (in_type_query(n) && loads_a_string(n))
            })
        });
        named
            && self.bars.iter().all(|&i| {
                root.descendant_for_byte_range(i, i + BAR.len())
                    .is_some_and(|bar| {
                        bar.kind() != BAR
                            || (bar.parent().is_some_and(|n| n.kind() == "union_type")
                                && node_at(root, i + BAR.len()).is_some_and(loads_a_string))
                    })
            })
    }

    /// Cut the added `|` out of `tree`, a tree of the copy, so that its ranges
    /// are those of the original source.
    pub(super) fn restore(&self, tree: &mut Tree) {
        let (mut row, mut line, mut seen) = (0, 0, 0);
        let mut edits = Vec::with_capacity(self.bars.len());
        for &bar in &self.bars {
            for (i, _) in self.src[seen..bar].match_indices('\n') {
                row += 1;
                line = seen + i + 1;
            }
            seen = bar;
            let column = bar - line;
            edits.push(InputEdit {
                start_byte: bar,
                old_end_byte: bar + BAR.len(),
                new_end_byte: bar,
                start_position: Point { row, column },
                old_end_position: Point {
                    row,
                    column: column + BAR.len(),
                },
                new_end_position: Point { row, column },
            });
        }
        // From the last, so that the offsets of the others still hold.
        for edit in edits.iter().rev() {
            tree.edit(edit);
        }
    }

    /// The offset in the original source of `at`, one in the copy.
    pub(super) fn original(&self, at: usize) -> usize {
        at - self.bars.iter().filter(|&&bar| bar < at).count() * BAR.len()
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

/// What comes before an `import(` that the grammar may misread.
#[derive(Clone, Copy)]
enum Before {
    Typeof,
    /// A `<`, at this offset.
    Less(usize),
}

/// Offsets of each `import` between a `typeof` or a `<` and a `(`.
fn imports(src: &str) -> impl Iterator<Item = (usize, Before)> + '_ {
    src.match_indices(IMPORT).filter_map(move |(i, _)| {
        let (before, after) = (&src[..i], &src[i + IMPORT.len()..]);
        let bare = before.trim_end();
        let found = if bare.ends_with('<') {
            Before::Less(bare.len() - 1)
        } else if bare.len() < before.len() && bare.ends_with("typeof") {
            Before::Typeof
        } else {
            return None;
        };
        after.trim_start().starts_with('(').then_some((i, found))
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
        // The keyword is a node in a node.
        .and_then(|n| {
            if n.kind() == IMPORT {
                n.parent()
            } else {
                Some(n)
            }
        })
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
                for (at, _) in imports(&src) {
                    let node = node_at(tree.root_node(), at).unwrap();
                    assert!(is_import(node, &src), "{lang:?} {src}");
                }
            }
        }
    }

    /// The point of byte `at`.
    fn point(src: &str, at: usize) -> Point {
        let before = &src[..at];
        Point {
            row: before.matches('\n').count(),
            column: at - before.rfind('\n').map_or(0, |i| i + 1),
        }
    }

    /// `§` stands for `import("./x")`. The tree is that of the same code with a
    /// `|` before it, where that `|` is empty, and everything else is in its
    /// place in the file.
    #[test]
    fn an_import_type_without_typeof_is_read_as_a_type() {
        for code in [
            "f<¦§.T>();",
            "f<¦§.T>(a, b);",
            "f<¦§>();",
            "f<¦§.a.T>();",
            "f<¦§.T, A>();",
            "f<¦§.T, A>(b);",
            "f<¦§.T, §.U>(b);",
            "f<¦§.T | null>(null);",
            "f<¦§.T & A>();",
            "f<¦§.T[]>();",
            "f<¦§.T['a']>();",
            "f<¦§.T>;",
            "a?.b<¦§.T>();",
            "const é = 'é';\nconst a = await f<\n  ¦§.T,\n  A\n>(b);\nlet c = 1;",
            "class A extends B<¦§.T> {}",
            "class A extends B<¦§.T, C> {\n  a = f<¦§.T>();\n  b() {}\n}",
            "f<¦§.T>(g<¦§.U>(), 1); h<¦§.V>(2);\n\ni<¦§.T>();",
            "f<¦import(/* c */ './x').T>();",
            "// f<import('./x').T>()\nf<¦§.T>('<import(1)>');",
        ] {
            let code = code.replace('§', "import(\"./x\")");
            let (src, barred) = (code.replace('¦', ""), code.replace('¦', "|"));
            for lang in LANGS {
                let (tree, parses) = parse(lang, &src);
                let tree = tree.unwrap_or_else(|e| panic!("{lang:?} {src}: {e}"));
                let want = parse(lang, &barred).0.expect("the same with a bar");
                let sexp = tree.root_node().to_sexp();
                assert_eq!(sexp, want.root_node().to_sexp(), "{lang:?} {src}");
                assert!(!sexp.contains("binary_expression"), "{lang:?} {sexp}");
                assert_eq!(parses, 2, "{lang:?} {src}");

                let bars: Vec<usize> = code.match_indices('¦').map(|(i, _)| i).collect();
                // `¦` has two bytes, and each one before it is not in `src`.
                let bars: Vec<usize> = (0..).zip(&bars).map(|(n, i)| i - 2 * n).collect();
                let moved = |at: usize| at - (0..).zip(&bars).filter(|(n, b)| **b + n < at).count();
                let mut todo = vec![(tree.root_node(), want.root_node())];
                while let Some((got, want)) = todo.pop() {
                    let range = moved(want.start_byte())..moved(want.end_byte());
                    assert_eq!(got.byte_range(), range, "{lang:?} {src} {want:?}");
                    assert_eq!(
                        got.start_position(),
                        point(&src, range.start),
                        "{src} {got:?}"
                    );
                    assert_eq!(got.end_position(), point(&src, range.end), "{src} {got:?}");
                    let (mut a, mut b) = (got.walk(), want.walk());
                    todo.extend(got.children(&mut a).zip(want.children(&mut b)));
                }
                for (at, _) in imports(&src) {
                    if !bars.contains(&at) {
                        continue;
                    }
                    let node = node_at(tree.root_node(), at).unwrap();
                    assert!(is_import(node, &src), "{lang:?} {src} {node:?}");
                }
            }
        }
    }

    #[test]
    fn with_and_without_typeof_in_one_file() {
        let src =
            "f<typeof import('./x')>();\nf<import('./x').T>();\ng<typeof import('./y')>(a);\n";
        for lang in LANGS {
            let (tree, parses) = parse(lang, src);
            let tree = tree.unwrap_or_else(|e| panic!("{lang:?}: {e}"));
            assert_eq!(parses, 2);
            let sexp = tree.root_node().to_sexp();
            assert_eq!(sexp.matches("type_query").count(), 2, "{lang:?} {sexp}");
            assert_eq!(sexp.matches("union_type").count(), 1, "{lang:?} {sexp}");
            for (at, _) in imports(src) {
                let node = node_at(tree.root_node(), at).unwrap();
                assert!(is_import(node, src), "{lang:?} {node:?}");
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
            "f<A, import('./x').T>();",
            "f<Partial<import('./x').T>>();",
            "let a: P<import('./x').T>;",
            "new M<import('./x').T>();",
            "// f<import('./x').T>()\nf('<import(1)>');",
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
            "const a = b < import('./x');",
            "if (a <import('./x').b) {}",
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
            for src in [
                "const a = f<import(x).T>();",
                "const a = f<import(`./x`).T>();",
                "f<import('./x').T>();\nconst a = f<import(x).T>();",
            ] {
                assert!(parse(lang, src).0.is_err(), "{lang:?} {src}");
            }
            // Two comparisons.
            for src in ["f<typeof import(x)>(y);", "f<import(x).T>(y);"] {
                let tree = parse(lang, src).0.unwrap();
                let sexp = tree.root_node().to_sexp();
                assert!(!sexp.contains("type_arguments"), "{lang:?} {sexp}");
            }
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
        // Each added `|` is taken off the offset.
        let src = "f<import('./x').T>(); g<import('./x').T>();\nconst b = ((;\n";
        let plain = "f<A>(); g<A>();\nconst b = ((;\n";
        for lang in LANGS {
            let offset = |src: &str| match parse(lang, src).0 {
                Err(ParseError::Syntax { offset, .. }) => offset - src.find("const b").unwrap(),
                other => panic!("{lang:?}: {other:?}"),
            };
            assert_eq!(offset(src), offset(plain), "{lang:?}");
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

        let src = "const a = f<import('./x').T>();\nconst b = <p>A & B</p>;\nconst c = 1;\n";
        let (tree, parses) = parse(Language::Tsx, src);
        let tree = tree.unwrap();
        assert_eq!(parses, 3);
        let last = tree.root_node().named_child(2).unwrap();
        assert_eq!(&src[last.byte_range()], "const c = 1;");
    }

    #[test]
    fn javascript_has_no_types() {
        for src in [
            "const a = f<typeof import('./x')>();",
            "const a = f<import('./x').T>();",
        ] {
            assert!(parse(Language::JavaScript, src).0.is_err(), "{src}");
        }
    }
}
