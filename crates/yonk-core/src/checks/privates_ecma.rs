//! Part of check 1, [`FindingKind::BrokenReference`]: a use of a JavaScript
//! or TypeScript private name (`this.#k()`, `#k in o`) that no class around
//! it declares in the merge, as when one side deletes `#k` from a class and
//! the other adds a use of it there (bead yonk-5jx1g).
//!
//! The name-only rules of check 1 ask whether *any* class still declares the
//! name, so they leave private names to this module. A private name is
//! lexical: only the bodies of the classes around a use can declare it, never
//! a base class, another class or another file. The answer is exact, and a
//! use without a declaration is a syntax error.

use super::{
    node_field, walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS,
};
use crate::matching::Sources;
use crate::parse::Parsed;
use crate::Language;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], _opaque: &[&str], out: &mut Vec<Finding>) {
    for f in files {
        check_file(f, out);
    }
}

/// Whether `lang` has private names (`#k`).
pub(crate) fn has_privates(lang: Language) -> bool {
    matches!(
        lang,
        Language::TypeScript | Language::Tsx | Language::JavaScript
    )
}

/// Whether a side changed which private names the classes of base declare:
/// the way one can go missing with no entity deleted, as when its class is
/// inside a function or an expression and so part of a larger unit (bead
/// yonk-n2pow). The classes' declarations are compared in source order, not
/// counted: a name that moves to another class keeps its count.
pub(crate) fn declarations_changed(lang: Language, src: Sources, parsed: [&Parsed; 3]) -> bool {
    if !has_privates(lang) || !src.base.contains('#') {
        return false;
    }
    let base = Privates::new(&parsed[0].tree, src.base);
    if base.declared.is_empty() {
        return false;
    }
    [(1, src.ours), (2, src.theirs)]
        .into_iter()
        .any(|(v, text)| {
            let side = Privates::new(&parsed[v].tree, text);
            let declares = side.bodies.iter().map(|(_, names)| names);
            !declares.eq(base.bodies.iter().map(|(_, names)| names))
        })
}

fn check_file(f: &FileAnalysis, out: &mut Vec<Finding>) {
    let text = f.src[MERGED];
    if !has_privates(f.lang)
        || !text.contains('#')
        || [BASE, OURS, THEIRS].iter().any(|&v| f.src[v] == text)
    {
        return;
    }
    let scan = |v: usize| Some(Privates::new(f.trees[v].as_deref()?, f.src[v]));
    let Some(merged) = scan(MERGED).filter(|m| !m.unresolved.is_empty()) else {
        return;
    };
    let (Some(base), Some(ours), Some(theirs)) = (scan(BASE), scan(OURS), scan(THEIRS)) else {
        return;
    };
    // Unresolved uses in the merge, by name and the side that removed the
    // declaration.
    let mut broken: BTreeMap<(&str, Option<MergeSide>), usize> = BTreeMap::new();
    for u in &merged.unresolved {
        let side = removed_by(u, &base, &ours, &theirs);
        *broken.entry((u.name, side)).or_insert(0) += 1;
    }
    for ((name, side), uses) in broken {
        // An input that was already broken is not the merge's doing.
        let known = ours.broken_uses(name).max(theirs.broken_uses(name));
        let extra = merged.broken_uses(name).saturating_sub(known).min(uses);
        if extra == 0 {
            continue;
        }
        let s = if extra == 1 { "" } else { "s" };
        let message = match side {
            Some(side) => format!(
                "`{name}` was renamed or deleted by {}, but {} added {extra} use{s} of it that \
                 the merge kept",
                side.name(),
                side.other().name(),
            ),
            None => format!(
                "no class around it declares `{name}` in the merged result, which has {extra} \
                 more use{s} of it like that than either side"
            ),
        };
        out.push(Finding {
            path: f.path.map(str::to_string),
            kind: FindingKind::BrokenReference,
            symbol: name.to_string(),
            side,
            message,
        });
    }
}

/// The side that removed the declaration `u` needs: from a class of the same
/// name as one around `u`, or else (the class was renamed, has no name or
/// shares it) the only side that declares the name less often than base.
fn removed_by(u: &Use, base: &Privates, ours: &Privates, theirs: &Privates) -> Option<MergeSide> {
    for &class in &u.classes {
        let key = (class, u.name);
        if !base.declared.contains(&key) {
            continue;
        }
        match (ours.declared.contains(&key), theirs.declared.contains(&key)) {
            (false, true) => return Some(MergeSide::Ours),
            (true, false) => return Some(MergeSide::Theirs),
            _ => {}
        }
    }
    let count = |p: &Privates| p.counts.get(u.name).copied().unwrap_or(0);
    match (count(ours) < count(base), count(theirs) < count(base)) {
        (true, false) => Some(MergeSide::Ours),
        (false, true) => Some(MergeSide::Theirs),
        _ => None,
    }
}

/// A use of a private name that no class around it declares.
struct Use<'s> {
    name: &'s str,
    /// The names of the classes around it, innermost first.
    classes: Vec<&'s str>,
}

/// A class body [`Privates::new`] is inside of.
struct Body<'s> {
    end: usize,
    class: &'s str,
    declares: HashSet<&'s str>,
}

/// The private names of one version of a file.
#[derive(Default)]
pub(crate) struct Privates<'s> {
    /// (class, `#name`) of each declaration.
    declared: HashSet<(&'s str, &'s str)>,
    /// How many classes declare each `#name`.
    counts: HashMap<&'s str, usize>,
    unresolved: Vec<Use<'s>>,
    /// Each class body and the names it declares, in source order.
    pub(crate) bodies: Vec<(Range<usize>, HashSet<&'s str>)>,
    /// Each use, resolved or not: its offset and name.
    pub(crate) uses: Vec<(usize, &'s str)>,
}

impl<'s> Privates<'s> {
    pub(crate) fn new(tree: &Tree, src: &'s str) -> Self {
        let mut out = Self::default();
        if !src.contains('#') {
            return out;
        }
        let mut around: Vec<Body<'s>> = Vec::new();
        walk(tree, |node| {
            if !node.is_named() {
                return;
            }
            match node.kind() {
                "class_body" => {
                    leave(&mut around, node);
                    let class = class_name(node, src);
                    let declares = declarations(node, src);
                    for &name in &declares {
                        out.declared.insert((class, name));
                        *out.counts.entry(name).or_insert(0) += 1;
                    }
                    out.bodies.push((node.byte_range(), declares.clone()));
                    around.push(Body {
                        end: node.end_byte(),
                        class,
                        declares,
                    });
                }
                "private_property_identifier" if is_use(node) => {
                    leave(&mut around, node);
                    let Some(name) = src.get(node.byte_range()) else {
                        return;
                    };
                    out.uses.push((node.start_byte(), name));
                    if !around.iter().any(|b| b.declares.contains(name)) {
                        let classes = around.iter().rev().map(|b| b.class).collect();
                        out.unresolved.push(Use { name, classes });
                    }
                }
                _ => {}
            }
        });
        out
    }

    fn broken_uses(&self, name: &str) -> usize {
        self.unresolved.iter().filter(|u| u.name == name).count()
    }
}

/// Drop the bodies that end before `node`, which the walk has left.
fn leave(around: &mut Vec<Body>, node: Node) {
    while around.last().is_some_and(|b| b.end <= node.start_byte()) {
        around.pop();
    }
}

/// The name of the class with the body `body`, as entities spell it:
/// `default` for an unnamed default export, empty for another unnamed class.
fn class_name<'s>(body: Node, src: &'s str) -> &'s str {
    let Some(class) = body.parent() else {
        return "";
    };
    node_field(class, "name", src).unwrap_or_else(|| {
        let exported = class
            .parent()
            .is_some_and(|p| p.kind() == "export_statement");
        if exported {
            "default"
        } else {
            ""
        }
    })
}

/// The private names `body` itself declares: methods, accessors and fields
/// (whose name is the field `property` in the JavaScript grammar).
fn declarations<'s>(body: Node, src: &'s str) -> HashSet<&'s str> {
    let mut cursor = body.walk();
    body.named_children(&mut cursor)
        .filter_map(|m| {
            m.child_by_field_name("name")
                .or_else(|| m.child_by_field_name("property"))
        })
        .filter(|n| n.kind() == "private_property_identifier")
        .filter_map(|n| src.get(n.byte_range()))
        .collect()
}

/// Whether the private name `node` is read, written, called or tested for
/// (`o.#k`, `#k in o`), not declared.
fn is_use(node: Node) -> bool {
    node.parent().is_some_and(|p| {
        let field = match p.kind() {
            "member_expression" => "property",
            "binary_expression" => "left",
            _ => return false,
        };
        p.child_by_field_name(field) == Some(node)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::{check, check_merge, FileVersions};

    const OURS_SIDE: Option<MergeSide> = Some(MergeSide::Ours);
    const THEIRS_SIDE: Option<MergeSide> = Some(MergeSide::Theirs);
    type Found = Vec<(String, Option<MergeSide>)>;

    fn broken(findings: Vec<Finding>) -> Found {
        findings
            .into_iter()
            .filter(|f| f.kind == FindingKind::BrokenReference)
            .map(|f| (f.symbol, f.side))
            .collect()
    }

    struct Case {
        what: &'static str,
        /// base, ours, theirs, merged
        src: [&'static str; 4],
        want: &'static [(&'static str, Option<MergeSide>)],
    }

    #[test]
    fn uses_are_resolved_by_the_classes_around_them() {
        for Case { what, src, want } in [
            Case {
                what: "another class declares it",
                src: [
                    "class K { #k() {} }\nclass L { #k() {} }\n",
                    "class K { }\nclass L { #k() {} }\n",
                    "class K { #k() {} p() { this.#k(); } }\nclass L { #k() {} }\n",
                    "class K { p() { this.#k(); } }\nclass L { #k() {} }\n",
                ],
                want: &[("#k", OURS_SIDE)],
            },
            Case {
                what: "each side deletes one",
                src: [
                    "class K { #k() {} }\nclass L { #k() {} }\n",
                    "class K { }\nclass L { #k() {} q() { this.#k(); } }\n",
                    "class K { #k() {} p() { this.#k(); } }\nclass L { }\n",
                    "class K { p() { this.#k(); } }\nclass L { q() { this.#k(); } }\n",
                ],
                want: &[("#k", OURS_SIDE), ("#k", THEIRS_SIDE)],
            },
            Case {
                what: "the removing side renames the class",
                src: [
                    "class K { #k() {} }\nclass L { #k() {} }\n",
                    "class K { #k() {} p() { this.#k(); } }\nclass L { #k() {} }\n",
                    "class J { }\nclass L { #k() {} }\n",
                    "class J { p() { this.#k(); } }\nclass L { #k() {} }\n",
                ],
                want: &[("#k", THEIRS_SIDE)],
            },
            Case {
                what: "class expressions",
                src: [
                    "const K = class { #k = 1; };\nconst L = class { #k = 1; };\n",
                    "const K = class { };\nconst L = class { #k = 1; };\n",
                    "const K = class { #k = 1; p() { return this.#k; } };\nconst L = class { #k = 1; };\n",
                    "const K = class { p() { return this.#k; } };\nconst L = class { #k = 1; };\n",
                ],
                want: &[("#k", OURS_SIDE)],
            },
            Case {
                what: "a class in a function",
                src: [
                    "function f() { class K { #k() {} } }\nclass L { #k() {} }\n",
                    "function f() { class K { } }\nclass L { #k() {} }\n",
                    "function f() { class K { #k() {} p(o) { return #k in o; } } }\nclass L { #k() {} }\n",
                    "function f() { class K { p(o) { return #k in o; } } }\nclass L { #k() {} }\n",
                ],
                want: &[("#k", OURS_SIDE)],
            },
            Case {
                what: "an unnamed default export",
                src: [
                    "export default class { #k() {} }\nclass L { #k() {} }\n",
                    "export default class { }\nclass L { #k() {} }\n",
                    "export default class { #k() {} p() { this.#k(); } }\nclass L { #k() {} }\n",
                    "export default class { p() { this.#k(); } }\nclass L { #k() {} }\n",
                ],
                want: &[("#k", OURS_SIDE)],
            },
            Case {
                what: "an inner class's own",
                src: [
                    "class K { #k() {} }\n",
                    "class K { }\n",
                    "class K { #k() {} p() { return class { #k() {} q() { this.#k(); } }; } }\n",
                    "class K { p() { return class { #k() {} q() { this.#k(); } }; } }\n",
                ],
                want: &[],
            },
            Case {
                what: "after an inner class that declares it",
                src: [
                    "class K { #k() {} I = class { #k() {} }; }\n",
                    "class K { I = class { #k() {} }; }\n",
                    "class K { #k() {} I = class { #k() {} }; p() { this.#k(); } }\n",
                    "class K { I = class { #k() {} }; p() { this.#k(); } }\n",
                ],
                want: &[("#k", OURS_SIDE)],
            },
            Case {
                what: "an outer class's",
                src: [
                    "class O { #k() {} I = class K { #k() {} }; }\n",
                    "class O { #k() {} I = class K { }; }\n",
                    "class O { #k() {} I = class K { #k() {} p(o) { o.#k(); } }; }\n",
                    "class O { #k() {} I = class K { p(o) { o.#k(); } }; }\n",
                ],
                want: &[],
            },
            Case {
                what: "one side was broken already",
                src: [
                    "class K { a() {} }\n",
                    "class K { a() { this.#k(); } }\n",
                    "class K { a() {} b() {} }\n",
                    "class K { a() { this.#k(); } b() {} }\n",
                ],
                want: &[],
            },
            Case {
                what: "a comment and a string",
                src: [
                    "class K { #k() {} }\n",
                    "class K { }\n",
                    "class K { #k() {} p() { /* this.#k() */ return 'this.#k()'; } }\n",
                    "class K { p() { /* this.#k() */ return 'this.#k()'; } }\n",
                ],
                want: &[],
            },
            Case {
                what: "half of an accessor pair is left",
                src: [
                    "class K { get #k() { return 1; } set #k(v) {} }\n",
                    "class K { set #k(v) {} }\n",
                    "class K { get #k() { return 1; } set #k(v) {} p() { this.#k = 1; } }\n",
                    "class K { set #k(v) {} p() { this.#k = 1; } }\n",
                ],
                want: &[],
            },
            Case {
                what: "the resolution drops what both sides kept",
                src: [
                    "class K { #k() {} p() { this.#k(); } }\n",
                    "class K { #k() {} p() { this.#k(); } a() {} }\n",
                    "class K { #k() {} p() { this.#k(); } b() {} }\n",
                    "class K { p() { this.#k(); } a() {} b() {} }\n",
                ],
                want: &[("#k", None)],
            },
            Case {
                what: "the resolution drops what one side added",
                src: [
                    "class K { }\nclass L { #k() {} }\n",
                    "class K { #k() {} p() { this.#k(); } }\nclass L { #k() {} }\n",
                    "class K { b() {} }\nclass L { #k() {} }\n",
                    "class K { p() { this.#k(); } b() {} }\nclass L { #k() {} }\n",
                ],
                want: &[("#k", None)],
            },
        ] {
            for lang in [Language::JavaScript, Language::TypeScript, Language::Tsx] {
                let [base, ours, theirs, merged] = src;
                let found = broken(check(lang, base, ours, theirs, merged));
                let want: Found = want.iter().map(|(n, s)| (n.to_string(), *s)).collect();
                assert_eq!(found, want, "{what} ({lang:?})");
            }
        }
    }

    #[test]
    fn a_class_in_another_file_does_not_declare_it() {
        let l = "class L { #k() {} }\n";
        let l2 = "class L { #k() {} z() {} }\n";
        // `x.vue` is no supported language: its text can't declare it either.
        for other in ["l.ts", "x.vue"] {
            let findings = check_merge(&[
                FileVersions {
                    path: "k.ts",
                    base: "class K { #k() {} }\n",
                    ours: "class K { }\n",
                    theirs: "class K { #k() {} p() { this.#k(); this.#k(); } }\n",
                    merged: "class K { p() { this.#k(); this.#k(); } }\n",
                },
                FileVersions {
                    path: other,
                    base: l,
                    ours: l2,
                    theirs: l,
                    merged: l2,
                },
            ]);
            let broken: Vec<_> = findings
                .iter()
                .filter(|f| f.kind == FindingKind::BrokenReference)
                .collect();
            let [f] = broken[..] else {
                panic!("{other}: {findings:?}");
            };
            assert_eq!(f.path.as_deref(), Some("k.ts"));
            assert_eq!((f.symbol.as_str(), f.side), ("#k", OURS_SIDE));
            assert_eq!(
                f.message,
                "`#k` was renamed or deleted by ours, but theirs added 2 uses of it that the \
                 merge kept"
            );
        }
    }

    #[test]
    fn declaration_changes_are_seen_in_every_class() {
        let base = "f(class { #k() {} }, class { z() {} });\n";
        let deleted = "f(class { }, class { z() {} });\n";
        let moved = "f(class { }, class { #k() {} z() {} });\n";
        let edited = "f(class { #k() { g(); } p() { this.#k(); } }, class { z() {} });\n";
        let js = Language::JavaScript;
        for (what, lang, base, side, want) in [
            ("deleted", js, base, deleted, true),
            ("moved between unnamed classes", js, base, moved, true),
            ("unchanged", js, base, base, false),
            ("edited", js, base, edited, false),
            ("no private name in base", js, deleted, base, false),
            ("# in a string only", js, "f('#k');\n", base, false),
            ("python", Language::Python, "x = 1  # k\n", "x = 2\n", false),
        ] {
            let parse = |s| crate::parse::parse_with_tree(lang, s).expect("parses");
            let (b, s) = (parse(base), parse(side));
            let ours = Sources {
                base,
                ours: side,
                theirs: base,
            };
            assert_eq!(
                declarations_changed(lang, ours, [&b, &s, &b]),
                want,
                "{what}"
            );
            let theirs = Sources {
                base,
                ours: base,
                theirs: side,
            };
            assert_eq!(
                declarations_changed(lang, theirs, [&b, &b, &s]),
                want,
                "{what}"
            );
        }
    }
}
