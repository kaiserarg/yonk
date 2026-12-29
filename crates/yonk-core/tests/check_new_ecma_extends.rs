//! A new `class S extends K {}` of a TypeScript class whose constructor the
//! other side made private: git merges it clean and the result does not
//! compile (bead yonk-1lp83.369).
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};

/// A file as `[path, base, breaking, using, merged]`.
type File<'a> = [&'a str; 5];

const OPEN: &str = "export class K { constructor() {} static make() { return new K(); } }\n";
const PRIVATE: &str =
    "export class K { private constructor() {} static make() { return new K(); } }\n";
const NONE: &str = "export const z = 1;\n";
const NAMED: &str = "import { K } from \"./a.js\";\nexport class S extends K {}\n";
const SPACE: &str = "import * as a from \"./a.js\";\nexport class S extends a.K {}\n";
const DEFAULT: &str = "import K from \"./a.js\";\nexport class S extends K {}\n";
const CREATED: &str = "import { K } from \"./a.js\";\nexport const k = new K();\n";

/// A file only the breaking side changed.
const fn broke<'a>(path: &'a str, before: &'a str, after: &'a str) -> File<'a> {
    [path, before, after, before, after]
}

/// A file only the using side changed.
const fn used<'a>(path: &'a str, before: &'a str, after: &'a str) -> File<'a> {
    [path, before, before, after, after]
}

const MADE_PRIVATE: File = broke("a.ts", OPEN, PRIVATE);

const SIDES: [(MergeSide, &str, &str); 2] = [
    (MergeSide::Ours, "ours", "theirs"),
    (MergeSide::Theirs, "theirs", "ours"),
];

fn assert_parses(name: &str, path: &str, src: &str) {
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into())
        .expect("the grammar loads");
    let tree = parser.parse(src, None).expect("a tree");
    assert!(!tree.root_node().has_error(), "{name}: {path}\n{src}");
}

/// Every finding of the merge, `breaking` being the side given.
fn findings(name: &str, files: &[File], breaking: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|&[path, base, breaking_text, using, merged]| {
            for text in [base, breaking_text, using, merged] {
                assert_parses(name, path, text);
            }
            let (ours, theirs) = match breaking {
                MergeSide::Ours => (breaking_text, using),
                MergeSide::Theirs => (using, breaking_text),
            };
            FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            }
        })
        .collect();
    check_merge(&versions)
}

fn assert_silent(name: &str, files: &[File]) {
    for (side, _, _) in SIDES {
        assert_eq!(findings(name, files, side), [], "{name}, {side:?}");
    }
}

/// A merge with one finding: a name, the files, the file with the use, and
/// what the using side added.
type Positive = (&'static str, Vec<File<'static>>, &'static str, &'static str);

const SUBCLASS: &str = "a class that extends `K`";

fn positives() -> Vec<Positive> {
    // The bead's case, verbatim.
    let bead = "import { K } from \"./a.js\";\nexport class S extends K {}\nexport const z = 1;\n";
    let mut out: Vec<Positive> = vec![
        (
            "ts-private-ctor-extends",
            vec![MADE_PRIVATE, used("b.ts", NONE, bead)],
            "b.ts",
            SUBCLASS,
        ),
        (
            "same file",
            vec![[
                "a.ts",
                "export class K {\n  constructor() {}\n}\n\nexport const z = 1;\n",
                "export class K {\n  private constructor() {}\n}\n\nexport const z = 1;\n",
                "export class K {\n  constructor() {}\n}\n\nexport const z = 1;\n\nexport class S extends K {}\n",
                "export class K {\n  private constructor() {}\n}\n\nexport const z = 1;\n\nexport class S extends K {}\n",
            ]],
            "a.ts",
            SUBCLASS,
        ),
        (
            "generic",
            vec![
                broke(
                    "a.ts",
                    "export class K<T> {\n  constructor() {}\n  t?: T;\n}\n",
                    "export class K<T> {\n  private constructor() {}\n  t?: T;\n}\n",
                ),
                used(
                    "b.ts",
                    NONE,
                    "import { K } from './a';\nexport class S extends K<string> {}\n",
                ),
            ],
            "b.ts",
            SUBCLASS,
        ),
        (
            "default import",
            vec![
                broke(
                    "a.ts",
                    "export default class K {\n  constructor() {}\n}\n",
                    "export default class K {\n  private constructor() {}\n}\n",
                ),
                used("b.ts", NONE, DEFAULT),
            ],
            "b.ts",
            SUBCLASS,
        ),
        (
            "default class without a name",
            vec![
                broke(
                    "a.ts",
                    "export default class {\n  constructor() {}\n}\n",
                    "export default class {\n  private constructor() {}\n}\n",
                ),
                used("b.ts", NONE, DEFAULT),
            ],
            "b.ts",
            "a class that extends it",
        ),
    ];
    for (name, user, added) in [
        ("namespace", SPACE, SUBCLASS),
        (
            "another local name",
            "import { K as L } from './a';\nexport class S extends L {}\n",
            SUBCLASS,
        ),
        (
            "class expression",
            "import { K } from './a';\nexport const S = class extends K {};\n",
            SUBCLASS,
        ),
        (
            "abstract subclass",
            "import { K } from './a';\nexport abstract class S extends K {}\n",
            SUBCLASS,
        ),
        (
            "two subclasses",
            "import { K } from './a';\nexport class S extends K {}\nexport class T extends K {}\n",
            "2 classes that extend `K`",
        ),
        (
            "both kinds",
            "import { K } from './a';\nexport class S extends K {}\nexport const k = new K();\n",
            "`new K()`",
        ),
    ] {
        out.push((
            name,
            vec![MADE_PRIVATE, used("b.ts", NONE, user)],
            "b.ts",
            added,
        ));
    }
    out
}

#[test]
fn reports_a_new_subclass_of_a_class_with_a_private_constructor() {
    for (name, files, path, added) in positives() {
        let (class, symbol) = if name == "default class without a name" {
            ("the default class", "default")
        } else {
            ("`K`", "K")
        };
        for (side, by, other) in SIDES {
            let want = Finding {
                path: Some(path.to_string()),
                kind: FindingKind::MissingField, // `yonk check` exits 2 on it.
                symbol: symbol.to_string(),
                side: Some(side),
                message: format!(
                    "{by} made the constructor of {class} private, but {other} added {added}"
                ),
            };
            assert_eq!(findings(name, &files, side), [want], "{name}, {side:?}");
        }
    }
}

/// Only one side changed anything, so the merge is that side.
#[test]
fn a_one_sided_merge_is_silent() {
    for (name, files, ..) in positives() {
        let sided = |pick: fn(File<'static>) -> File<'static>| -> Vec<File> {
            files.iter().map(|f| pick(*f)).collect()
        };
        assert_silent(
            &format!("{name}: breaking side only"),
            &sided(|[path, base, breaking, _, _]| [path, base, breaking, base, breaking]),
        );
        assert_silent(
            &format!("{name}: using side only"),
            &sided(|[path, base, _, using, _]| [path, base, base, using, using]),
        );
        assert_silent(
            &format!("{name}: one side did both"),
            &sided(|[path, base, _, _, merged]| [path, base, merged, base, merged]),
        );
    }
}

#[test]
fn a_class_that_may_still_be_extended_is_silent() {
    for (name, after) in [
        ("protected", PRIVATE.replace("private", "protected")),
        ("abstract", OPEN.replace("class", "abstract class")),
        (
            "private parameter property",
            OPEN.replace("constructor()", "constructor(private x = 1)"),
        ),
        (
            "private member",
            OPEN.replace("constructor() {}", "constructor() {} private b = 1;"),
        ),
    ] {
        // A `new` in K itself is an error once K is abstract.
        let before = OPEN.replace("return new K();", "");
        let after = after.replace("return new K();", "");
        for user in [NAMED, SPACE] {
            assert_silent(
                name,
                &[broke("a.ts", &before, &after), used("b.ts", NONE, user)],
            );
        }
    }
}

#[test]
fn a_class_nested_in_the_class_is_silent() {
    for (name, nested) in [
        (
            "static method",
            "  static sub() {\n    class S extends K {}\n    return S;\n  }\n",
        ),
        ("static property", "  static S = class extends K {};\n"),
    ] {
        let class = |modifier: &str, nested: &str| {
            format!("export class K {{\n  {modifier}constructor() {{}}\n  a = 1;\n{nested}}}\n")
        };
        assert_silent(
            name,
            &[[
                "a.ts",
                &class("", ""),
                &class("private ", ""),
                &class("", nested),
                &class("private ", nested),
            ]],
        );
    }
}

#[test]
fn a_merge_that_was_already_broken_is_silent() {
    let edited = PRIVATE.replace("{}", "{ go(); }");
    for user in [NAMED, SPACE] {
        assert_silent(
            "private in base",
            &[broke("a.ts", PRIVATE, &edited), used("b.ts", NONE, user)],
        );
        assert_silent(
            "private on both sides",
            &[
                ["a.ts", OPEN, PRIVATE, PRIVATE, PRIVATE],
                used("b.ts", NONE, user),
            ],
        );
        let more = format!("{user}export const more = 1;\n");
        assert_silent(
            "the subclass is in base",
            &[MADE_PRIVATE, used("b.ts", user, &more)],
        );
        assert_silent(
            "the subclass only moved",
            &[
                MADE_PRIVATE,
                used("b.ts", user, NONE),
                used("c.ts", "", user),
            ],
        );
    }
    for (name, before, after) in [
        ("from a namespace", SPACE, NAMED),
        ("to a namespace", NAMED, SPACE),
        ("in place of a `new`", CREATED, NAMED),
        ("a `new` in its place", NAMED, CREATED),
    ] {
        assert_silent(name, &[MADE_PRIVATE, used("b.ts", before, after)]);
    }
    // The namespace is also used as a whole.
    let both = "import * as a from './a';\nimport { K } from './a';\nexport const all = f(a);\nexport class S extends K {}\n";
    for through in ["extends a.K", "extends a[\"K\"]"] {
        let before = both.replace("extends K", through);
        assert_silent(through, &[MADE_PRIVATE, used("b.ts", &before, both)]);
    }
    let twice = |class: &str| format!("{class}export default K;\n");
    let home = [twice(OPEN), twice(PRIVATE)];
    let home = broke("a.ts", &home[0], &home[1]);
    assert_silent("from the default", &[home, used("b.ts", DEFAULT, NAMED)]);
    assert_silent("to the default", &[home, used("b.ts", NAMED, DEFAULT)]);
}

#[test]
fn a_subclass_that_is_not_surely_an_error_is_silent() {
    let import = "import { K } from './a';\n";
    for (name, path, user) in [
        (
            "parameter",
            "b.ts",
            format!("{import}export const f = (K: any) => class extends K {{}};\n"),
        ),
        (
            "parameter elsewhere",
            "b.ts",
            format!("{import}export function f(K: any) {{}}\nexport class S extends K {{}}\n"),
        ),
        (
            "local class",
            "b.ts",
            format!("{import}export function f() {{\n  class K {{}}\n  return class extends K {{}};\n}}\n"),
        ),
        (
            "shadowed namespace",
            "b.ts",
            "import * as a from './a';\nexport const f = (a: any) => class extends a.K {};\n".into(),
        ),
        (
            "ts-ignore",
            "b.ts",
            NAMED.replace("export", "// @ts-ignore\nexport"),
        ),
        ("import type", "b.ts", NAMED.replace("import", "import type")),
        ("another module", "b.ts", NAMED.replace("./a.js", "./c.js")),
        ("a package", "b.ts", NAMED.replace("./a.js", "a")),
        ("another member", "b.ts", SPACE.replace("a.K", "a.L")),
        ("a member of the class", "b.ts", NAMED.replace("extends K", "extends K.L")),
        ("JavaScript", "b.js", NAMED.to_string()),
        ("a declaration file", "b.d.ts", NAMED.to_string()),
        ("mixin", "b.ts", NAMED.replace("extends K", "extends mixin(K)")),
        ("parentheses", "b.ts", NAMED.replace("extends K", "extends (K)")),
        ("interface", "b.ts", NAMED.replace("class", "interface")),
        ("implements", "b.ts", NAMED.replace("extends", "implements")),
        (
            "a comment",
            "b.ts",
            NAMED.replace("extends K {}", "{} // extends K"),
        ),
    ] {
        assert_silent(name, &[MADE_PRIVATE, used(path, NONE, &user)]);
    }
}
