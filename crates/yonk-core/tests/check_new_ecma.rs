//! A `new K()` one side adds of a TypeScript class the other side made
//! abstract or gave a private constructor: git merges it clean and it no
//! longer compiles (bead yonk-45ji2).
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};

/// A file as `[path, base, breaking, using, merged]`.
type File<'a> = [&'a str; 5];

const OPEN: &str = "export class K {\n  a() {\n    return 1;\n  }\n}\n";
const ABSTRACT: &str = "export abstract class K {\n  a() {\n    return 1;\n  }\n}\n";
const PUBLIC: &str = "export class K {\n  constructor() {}\n}\n";
const PRIVATE: &str =
    "export class K {\n  private constructor() {}\n  static make() {\n    return new K();\n  }\n}\n";
const USE: &str = "import { K } from \"./k\";\n\nexport const k = new K();\n";

/// A file only the breaking side changed.
const fn broke<'a>(path: &'a str, before: &'a str, after: &'a str) -> File<'a> {
    [path, before, after, before, after]
}

/// A file only the using side changed.
const fn used<'a>(path: &'a str, before: &'a str, after: &'a str) -> File<'a> {
    [path, before, before, after, after]
}

/// `k.ts` made abstract.
const MADE_ABSTRACT: File = broke("k.ts", OPEN, ABSTRACT);
/// `k.ts` given a private constructor.
const MADE_PRIVATE: File = broke("k.ts", PUBLIC, PRIVATE);

const SIDES: [(MergeSide, &str, &str); 2] = [
    (MergeSide::Ours, "ours", "theirs"),
    (MergeSide::Theirs, "theirs", "ours"),
];

fn assert_parses(name: &str, path: &str, src: &str) {
    let grammar = if path.ends_with(".tsx") {
        tree_sitter_typescript::LANGUAGE_TSX
    } else {
        tree_sitter_typescript::LANGUAGE_TYPESCRIPT
    };
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&grammar.into())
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

/// The merges with one finding: a name, the files, the file with the `new`,
/// what the breaking side made of `K`, and what the other side added.
fn positives() -> Vec<(&'static str, Vec<File<'static>>, &'static str, &'static str, &'static str)>
{
    let abstract_ = "`K` abstract";
    let private = "the constructor of `K` private";
    let one = "`new K()`";
    vec![
        (
            "class became abstract",
            vec![MADE_ABSTRACT, used("b.ts", "", USE)],
            "b.ts",
            abstract_,
            one,
        ),
        (
            "constructor became private",
            vec![MADE_PRIVATE, used("b.ts", "", USE)],
            "b.ts",
            private,
            one,
        ),
        (
            "the class is also a type annotation",
            vec![
                MADE_ABSTRACT,
                used(
                    "b.ts",
                    "",
                    "import { K } from \"./k\";\n\nexport const k: K = new K();\n",
                ),
            ],
            "b.ts",
            abstract_,
            one,
        ),
        (
            "a private constructor where there was none",
            vec![broke("k.ts", OPEN, PRIVATE), used("b.ts", "", USE)],
            "b.ts",
            private,
            one,
        ),
        (
            "aliased import, two uses, in a tsx file",
            vec![
                MADE_ABSTRACT,
                used(
                    "src/b.tsx",
                    "",
                    "import { K as L } from \"../k\";\n\nexport const k = [new L(), new L()];\n",
                ),
            ],
            "src/b.tsx",
            abstract_,
            "2 uses of `new K()`",
        ),
        (
            "export clause",
            vec![
                broke(
                    "k.ts",
                    "class K {}\n\nexport { K };\n",
                    "abstract class K {}\n\nexport { K };\n",
                ),
                used("b.ts", "", USE),
            ],
            "b.ts",
            abstract_,
            one,
        ),
        (
            "one more use in a file that had one",
            vec![
                MADE_ABSTRACT,
                [
                    "b.ts",
                    USE,
                    "import { K } from \"./k\";\n\nexport const k = 1;\n",
                    "import { K } from \"./k\";\n\nexport const k = new K();\nexport const l = new K();\n",
                    "import { K } from \"./k\";\n\nexport const k = 1;\nexport const l = new K();\n",
                ],
            ],
            "b.ts",
            abstract_,
            one,
        ),
        (
            "in the file of the class",
            vec![[
                "k.ts",
                "export class K {\n  constructor() {}\n}\n\nexport const z = 1;\n",
                "export class K {\n  private constructor() {}\n}\n\nexport const z = 1;\n",
                "export class K {\n  constructor() {}\n}\n\nexport const z = 1;\n\nexport const k = new K();\n",
                "export class K {\n  private constructor() {}\n}\n\nexport const z = 1;\n\nexport const k = new K();\n",
            ]],
            "k.ts",
            private,
            one,
        ),
        (
            "abstract, in the class itself",
            vec![[
                "k.ts",
                "export class K {\n  a = 1;\n}\n",
                "export abstract class K {\n  a = 1;\n}\n",
                "export class K {\n  a = 1;\n  static make() {\n    return new K();\n  }\n}\n",
                "export abstract class K {\n  a = 1;\n  static make() {\n    return new K();\n  }\n}\n",
            ]],
            "k.ts",
            abstract_,
            one,
        ),
    ]
}

#[test]
fn reports_the_new_of_a_closed_class() {
    for (name, files, path, change, added) in positives() {
        for (side, by, other) in SIDES {
            let want = Finding {
                path: Some(path.to_string()),
                kind: FindingKind::MissingField, // `yonk check` exits 2 on it.
                symbol: "K".to_string(),
                side: Some(side),
                message: format!("{by} made {change}, but {other} added {added}"),
            };
            assert_eq!(findings(name, &files, side), [want], "{name}, {side:?}");
        }
    }
}

/// Only one side changed anything, so the merge is that side.
#[test]
fn a_one_sided_merge_is_silent() {
    for (name, files, ..) in positives() {
        let breaking: Vec<File> = files
            .iter()
            .map(|&[path, base, breaking, _, _]| [path, base, breaking, base, breaking])
            .collect();
        let using: Vec<File> = files
            .iter()
            .map(|&[path, base, _, using, _]| [path, base, base, using, using])
            .collect();
        // The breaking side did both.
        let both: Vec<File> = files
            .iter()
            .map(|&[path, base, _, _, merged]| [path, base, merged, base, merged])
            .collect();
        assert_silent(&format!("{name}: breaking side only"), &breaking);
        assert_silent(&format!("{name}: using side only"), &using);
        assert_silent(&format!("{name}: one side did both"), &both);
    }
}

#[test]
fn a_merge_that_was_already_broken_is_silent() {
    assert_silent(
        "abstract in base",
        &[
            broke("k.ts", ABSTRACT, &ABSTRACT.replace('1', "2")),
            used("b.ts", "", USE),
        ],
    );
    assert_silent(
        "abstract on both sides",
        &[
            ["k.ts", OPEN, ABSTRACT, ABSTRACT, ABSTRACT],
            used("b.ts", "", USE),
        ],
    );
    let more = format!("{USE}export const more = 1;\n");
    assert_silent(
        "the `new` is in base",
        &[MADE_ABSTRACT, used("b.ts", USE, &more)],
    );
    assert_silent(
        "the `new` only moved",
        &[
            MADE_ABSTRACT,
            used("b.ts", USE, "export const b = 1;\n"),
            used("c.ts", "", USE),
        ],
    );
    let ignored = USE.replace("export", "// @ts-ignore\nexport");
    assert_silent(
        "the `new` moved out of a file that can't be judged",
        &[
            MADE_ABSTRACT,
            used("b.ts", &ignored, "export const b = 1;\n"),
            used("c.ts", "", USE),
        ],
    );
}

#[test]
fn a_private_constructor_in_its_own_class_is_silent() {
    let class = |modifier: &str, make: &str| {
        format!("export class K {{\n  {modifier}constructor() {{}}\n  a = 1;\n{make}}}\n")
    };
    let make = "  static make() {\n    return new K();\n  }\n";
    assert_silent(
        "static method",
        &[[
            "k.ts",
            &class("", ""),
            &class("private ", ""),
            &class("", make),
            &class("private ", make),
        ]],
    );
}

#[test]
fn a_subclass_is_silent() {
    let subclass =
        "import { K } from \"./k\";\n\nclass S extends K {}\n\nexport const s = new S();\n";
    assert_silent("subclass", &[MADE_ABSTRACT, used("b.ts", "", subclass)]);
}

/// Each text uses another `K`, or one that may be another.
#[test]
fn another_class_of_the_same_name_is_silent() {
    for (name, user) in [
        ("other module", USE.replace("./k", "./other")),
        ("package", USE.replace("./k", "k")),
        ("local class", "class K {}\n\nexport const k = new K();\n".to_string()),
        (
            "local class in a function",
            format!("{USE}\nexport function f() {{\n  class K {{}}\n  return new K();\n}}\n"),
        ),
        (
            "parameter",
            format!("{USE}\nexport function f(K: any) {{\n  return new K();\n}}\n"),
        ),
        ("arrow parameter", format!("{USE}\nexport const f = (K) => new K();\n")),
        (
            "destructured",
            format!("{USE}\nexport function f(o: any) {{\n  const {{ K }} = o;\n  return new K();\n}}\n"),
        ),
        (
            "variable",
            format!("{USE}\nexport function f(o: any) {{\n  const K = o;\n  return new K();\n}}\n"),
        ),
        ("member", "import * as m from \"./other\";\n\nexport const k = new m.K();\n".to_string()),
    ] {
        for home in [MADE_ABSTRACT, MADE_PRIVATE] {
            assert_silent(name, &[home, used("b.ts", "", &user)]);
        }
    }
}

#[test]
fn a_class_that_is_not_surely_closed_is_silent() {
    for (name, before, after) in [
        (
            "parameter property",
            "export class K {\n  constructor(x?: number) {}\n}\n",
            "export class K {\n  constructor(private x?: number) {}\n}\n",
        ),
        (
            "comment",
            OPEN,
            "// An abstract class K.\nexport class K {\n  a() {\n    return 1; // abstract class K\n  }\n}\n",
        ),
        (
            "private member",
            OPEN,
            "export class K {\n  private b = 1;\n  a() {\n    return 1;\n  }\n}\n",
        ),
        (
            "protected",
            PUBLIC,
            "export class K {\n  protected constructor() {}\n}\n",
        ),
        (
            "another class of the file",
            OPEN,
            "export class K {\n  a() {\n    return 1;\n  }\n}\n\nabstract class L {}\n",
        ),
        (
            "not exported",
            "class K {}\n\nexport const z = 1;\n",
            "abstract class K {}\n\nexport const z = 1;\n",
        ),
        (
            "exported under another name",
            "class K {}\n\nexport { K as M };\n",
            "abstract class K {}\n\nexport { K as M };\n",
        ),
    ] {
        assert_silent(name, &[broke("k.ts", before, after), used("b.ts", "", USE)]);
    }
}

#[test]
fn a_new_that_is_not_surely_an_error_is_silent() {
    for (name, path, user) in [
        ("import type", "b.ts", USE.replace("import {", "import type {")),
        ("type specifier", "b.ts", USE.replace("{ K }", "{ type K }")),
        (
            "ts-expect-error",
            "b.ts",
            USE.replace("export", "// @ts-expect-error abstract\nexport"),
        ),
        ("ts-ignore", "b.ts", USE.replace("export", "// @ts-ignore\nexport")),
        ("ts-nocheck", "b.ts", format!("// @ts-nocheck\n{USE}")),
        ("JavaScript", "b.js", USE.to_string()),
        ("cast", "b.ts", USE.replace("new K()", "new (K as any)()")),
        ("comment", "b.ts", USE.replace("new K()", "K; // new K()")),
    ] {
        for home in [MADE_ABSTRACT, MADE_PRIVATE] {
            assert_silent(name, &[home, used(path, "", &user)]);
        }
    }
    assert_silent(
        "two files the import may name",
        &[
            MADE_ABSTRACT,
            used("k/index.ts", "", "export class K {}\n"),
            used("b.ts", "", USE),
        ],
    );
}

/// The arity check already reports a call that no longer fits.
#[test]
fn a_private_constructor_with_new_parameters_is_reported_once() {
    let private = "export class K {\n  private constructor(a: number) {}\n}\n";
    for (side, _, _) in SIDES {
        let files = [broke("k.ts", PUBLIC, private), used("b.ts", "", USE)];
        let found = findings("new parameters", &files, side);
        assert_eq!(found.len(), 1, "{found:#?}");
    }
}
