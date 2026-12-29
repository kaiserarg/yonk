//! A `new a.S()` through `import * as a`, and a `new S()` of a TypeScript class
//! whose constructor the other side made protected: git merges both clean and
//! the result does not compile (bead yonk-1lp83.132).
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};

/// A file as `[path, base, breaking, using, merged]`.
type File<'a> = [&'a str; 5];

const OPEN: &str = "export class S {\n  constructor() {}\n}\n";
const ABSTRACT: &str = "export abstract class S {\n  constructor() {}\n}\n";
const PRIVATE: &str =
    "export class S {\n  private constructor() {}\n  static make() {\n    return new S();\n  }\n}\n";
const PROTECTED: &str = "export class S {\n  protected constructor() {}\n}\n";
const NONE: &str = "export const u = 0;\n";
const NAMED: &str = "import { S } from './a';\nexport const u = new S();\n";
const SPACE: &str = "import * as a from './a';\nexport const u = new a.S();\n";

/// A file only the breaking side changed.
const fn broke<'a>(path: &'a str, before: &'a str, after: &'a str) -> File<'a> {
    [path, before, after, before, after]
}

/// A file only the using side changed.
const fn used<'a>(path: &'a str, before: &'a str, after: &'a str) -> File<'a> {
    [path, before, before, after, after]
}

const MADE_ABSTRACT: File = broke("a.ts", OPEN, ABSTRACT);
const MADE_PRIVATE: File = broke("a.ts", OPEN, PRIVATE);
const MADE_PROTECTED: File = broke("a.ts", OPEN, PROTECTED);
const CLOSED: [File; 3] = [MADE_ABSTRACT, MADE_PRIVATE, MADE_PROTECTED];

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

/// One finding in the file at `path`: the breaking side made `change`.
fn assert_found(name: &str, files: &[File], path: &str, change: &str) {
    for (side, by, other) in SIDES {
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::MissingField, // `yonk check` exits 2 on it.
            symbol: "S".to_string(),
            side: Some(side),
            message: format!("{by} made {change}, but {other} added `new S()`"),
        };
        assert_eq!(findings(name, files, side), [want], "{name}, {side:?}");
    }
}

const ABSTRACT_CHANGE: &str = "`S` abstract";
const PRIVATE_CHANGE: &str = "the constructor of `S` private";
const PROTECTED_CHANGE: &str = "the constructor of `S` protected";

/// The merges with one finding: a name, the files, the file with the `new`,
/// and what the breaking side made. The first two are the bead's, verbatim.
fn positives() -> Vec<(&'static str, Vec<File<'static>>, &'static str, &'static str)> {
    let mut out = vec![
        (
            "ts-new-namespace",
            vec![MADE_PRIVATE, used("u.ts", NONE, SPACE)],
            "u.ts",
            PRIVATE_CHANGE,
        ),
        (
            "ts-new-protected",
            vec![MADE_PROTECTED, used("u.ts", NONE, NAMED)],
            "u.ts",
            PROTECTED_CHANGE,
        ),
        (
            "abstract, through a namespace",
            vec![MADE_ABSTRACT, used("u.ts", NONE, SPACE)],
            "u.ts",
            ABSTRACT_CHANGE,
        ),
        (
            "protected, through a namespace",
            vec![MADE_PROTECTED, used("u.ts", NONE, SPACE)],
            "u.ts",
            PROTECTED_CHANGE,
        ),
        (
            "protected, in the declaring file outside the class",
            vec![[
                "a.ts",
                "export class S {\n  constructor() {}\n}\n\nexport const z = 1;\n",
                "export class S {\n  protected constructor() {}\n}\n\nexport const z = 1;\n",
                "export class S {\n  constructor() {}\n}\n\nexport const z = 1;\n\nexport const s = new S();\n",
                "export class S {\n  protected constructor() {}\n}\n\nexport const z = 1;\n\nexport const s = new S();\n",
            ]],
            "a.ts",
            PROTECTED_CHANGE,
        ),
    ];
    for user in [
        "import * as a from './a';\nexport const u = new a.default();\n",
        "import d, * as a from './a';\nexport const v = d;\nexport const u = new a.default();\n",
        "import { default as d } from './a';\nexport const u = new d();\n",
    ] {
        out.push((
            "default export",
            vec![
                broke(
                    "a.ts",
                    "export default class S {\n  constructor() {}\n}\n",
                    "export default class S {\n  protected constructor() {}\n}\n",
                ),
                used("u.ts", NONE, user),
            ],
            "u.ts",
            PROTECTED_CHANGE,
        ));
    }
    for (name, user) in [
        (
            "beside other members and types",
            "import * as a from './a';\nexport const t = a.T;\nexport const u: a.S = new a.S();\n",
        ),
        (
            "by name, beside a namespace used as a whole",
            "import * as a from './a';\nimport { S } from './a';\nexport const all = f(a);\nexport const u = new S();\n",
        ),
        (
            "in a class that extends nothing",
            "import * as a from './a';\nexport class T {\n  s = new a.S();\n}\n",
        ),
        (
            "in a class that only implements it",
            "import { S } from './a';\nexport class T implements S {\n  s = new S();\n}\n",
        ),
        (
            "beside a subclass",
            "import { S } from './a';\nexport class T extends S {}\nexport const u = new S();\n",
        ),
    ] {
        out.push((
            name,
            vec![MADE_PROTECTED, used("u.ts", NONE, user)],
            "u.ts",
            PROTECTED_CHANGE,
        ));
    }
    out
}

#[test]
fn reports_the_new_of_a_closed_class() {
    for (name, files, path, change) in positives() {
        assert_found(name, &files, path, change);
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
fn a_merge_that_was_already_broken_is_silent() {
    let edited = PROTECTED.replace("{}", "{ go(); }");
    for user in [NAMED, SPACE] {
        assert_silent(
            "protected in base",
            &[broke("a.ts", PROTECTED, &edited), used("u.ts", NONE, user)],
        );
        assert_silent(
            "protected on both sides",
            &[
                ["a.ts", OPEN, PROTECTED, PROTECTED, PROTECTED],
                used("u.ts", NONE, user),
            ],
        );
        let more = format!("{user}export const more = 1;\n");
        for home in CLOSED {
            assert_silent(
                "the `new` is in base",
                &[home, used("u.ts", user, &more)],
            );
            assert_silent(
                "the `new` only moved",
                &[home, used("u.ts", user, NONE), used("v.ts", "", user)],
            );
        }
    }
    for home in CLOSED {
        assert_silent("to a namespace", &[home, used("u.ts", NAMED, SPACE)]);
        assert_silent("from a namespace", &[home, used("u.ts", SPACE, NAMED)]);
        assert_silent(
            "moved, to a namespace",
            &[home, used("u.ts", NAMED, NONE), used("v.ts", "", SPACE)],
        );
        // The namespace is also used as a whole.
        let both = "import * as a from './a';\nimport { S } from './a';\nexport const all = f(a);\nexport const u = new S();\n";
        for through in ["new a.S()", "new a[\"S\"]()"] {
            let before = both.replace("new S()", through);
            assert_silent(through, &[home, used("u.ts", &before, both)]);
        }
    }
}

#[test]
fn a_protected_constructor_in_the_class_itself_is_silent() {
    let class = |modifier: &str, make: &str| {
        format!("export class S {{\n  {modifier}constructor() {{}}\n  a = 1;\n{make}}}\n")
    };
    let make = "  static make() {\n    return new S();\n  }\n";
    assert_silent(
        "static method",
        &[[
            "a.ts",
            &class("", ""),
            &class("protected ", ""),
            &class("", make),
            &class("protected ", make),
        ]],
    );
}

#[test]
fn a_protected_constructor_in_a_subclass_is_silent() {
    for (name, user) in [
        (
            "subclass",
            "import { S } from './a';\nexport class T extends S {\n  static make() {\n    return new S();\n  }\n}\n",
        ),
        (
            "subclass through the namespace",
            "import * as a from './a';\nexport class T extends a.S {\n  static make() {\n    return new a.S();\n  }\n}\n",
        ),
        (
            "class in a subclass",
            "import { S } from './a';\nexport class T extends S {\n  static make() {\n    return class {\n      s = new S();\n    };\n  }\n}\n",
        ),
        (
            "class expression",
            "import { S } from './a';\nexport const T = class extends S {\n  static make() {\n    return new S();\n  }\n};\n",
        ),
        (
            "maybe an indirect subclass",
            "import { S } from './a';\nimport { M } from './m';\nexport class T extends M {\n  static make() {\n    return new S();\n  }\n}\n",
        ),
        (
            "maybe an indirect subclass, through the namespace",
            "import * as a from './a';\nexport class T extends a.M {\n  static make() {\n    return new a.S();\n  }\n}\n",
        ),
        (
            "the result of a call",
            "import { S } from './a';\nexport class T extends mixin(S) {\n  static make() {\n    return new S();\n  }\n}\n",
        ),
        (
            "an interface gives the class its base",
            "import { S } from './a';\nexport interface T extends S {}\nexport class T {\n  static make() {\n    return new S();\n  }\n}\n",
        ),
    ] {
        assert_silent(name, &[MADE_PROTECTED, used("u.ts", NONE, user)]);
    }
    // In the declaring file.
    let file = |modifier: &str, make: &str| {
        format!(
            "export class S {{\n  {modifier}constructor() {{}}\n}}\n\nexport class T extends S {{\n  a = 1;\n{make}}}\n"
        )
    };
    let make = "  static make() {\n    return new S();\n  }\n";
    assert_silent(
        "beside the class",
        &[[
            "a.ts",
            &file("", ""),
            &file("protected ", ""),
            &file("", make),
            &file("protected ", make),
        ]],
    );
}

/// Each text gives `a` a second meaning, or uses it in a way that isn't clear.
#[test]
fn a_namespace_name_that_may_mean_something_else_is_silent() {
    for (name, rest) in [
        ("parameter", "export function f(a: any) {\n  return new a.S();\n}\n"),
        ("optional parameter", "export function f(a?: any) {\n  return new a.S();\n}\n"),
        ("arrow parameter", "export const f = (a) => new a.S();\n"),
        ("bare arrow parameter", "export const f = a => new a.S();\n"),
        (
            "variable",
            "export function f(o: any) {\n  const a = o;\n  return new a.S();\n}\n",
        ),
        (
            "destructured",
            "export function f(o: any) {\n  const { a } = o;\n  return new a.S();\n}\n",
        ),
        (
            "destructured under another name",
            "export function f(o: any) {\n  const { b: a } = o;\n  return new a.S();\n}\n",
        ),
        (
            "catch",
            "export function f() {\n  try {\n  } catch (a) {\n    return new a.S();\n  }\n}\n",
        ),
        (
            "loop",
            "export function f(o: any) {\n  for (const a of o) {\n    new a.S();\n  }\n}\n",
        ),
        (
            "local class",
            "export function f() {\n  class a {\n    static S = Date;\n  }\n  return new a.S();\n}\n",
        ),
        ("another import", "import { a } from './b';\nexport const u = new a.S();\n"),
        ("another namespace", "import * as a from './b';\nexport const u = new a.S();\n"),
        ("argument", "export const v = f(a);\nexport const u = new a.S();\n"),
        ("shorthand", "export const v = { a };\nexport const u = new a.S();\n"),
        ("subscript", "export const u = new a[\"S\"]();\n"),
        ("not null", "export const v = f(a);\nexport const u = new a!.S();\n"),
        ("parentheses", "export const v = f(a);\nexport const u = new (a.S)();\n"),
    ] {
        let user = format!("import * as a from './a';\n{rest}");
        for home in CLOSED {
            assert_silent(name, &[home, used("u.ts", NONE, &user)]);
        }
    }
}

#[test]
fn a_barrel_file_is_silent() {
    for barrel in ["export * from './a';\n", "export { S } from './a';\n"] {
        for home in CLOSED {
            for user in [NAMED, SPACE] {
                let user = user.replace("'./a'", "'./index'");
                assert_silent(
                    barrel,
                    &[
                        home,
                        used("index.ts", "", barrel),
                        used("u.ts", NONE, &user),
                    ],
                );
            }
        }
    }
}

/// A limit of the check, not a merge that compiles.
#[test]
fn a_class_exported_under_another_name_is_silent() {
    let renamed = |class: &str| {
        let class = class.replace("export ", "");
        format!("{class}\nexport {{ S as T }};\n")
    };
    let user = SPACE.replace("a.S()", "a.T()");
    for [path, base, breaking, ..] in CLOSED {
        assert_silent(
            "export { S as T }",
            &[
                broke(path, &renamed(base), &renamed(breaking)),
                used("u.ts", NONE, &user),
            ],
        );
    }
}

#[test]
fn a_new_that_is_not_surely_an_error_is_silent() {
    for (name, path, user) in [
        ("JavaScript", "u.js", SPACE.to_string()),
        ("JavaScript, by name", "u.js", NAMED.to_string()),
        ("import type", "u.ts", SPACE.replace("import *", "import type *")),
        ("ts-ignore", "u.ts", SPACE.replace("export", "// @ts-ignore\nexport")),
        (
            "ts-ignore, by name",
            "u.ts",
            NAMED.replace("export", "// @ts-ignore\nexport"),
        ),
        ("another module", "u.ts", SPACE.replace("./a", "./b")),
        ("a package", "u.ts", SPACE.replace("./a", "a")),
        ("another member", "u.ts", SPACE.replace("a.S()", "a.T()")),
        ("a member of the class", "u.ts", SPACE.replace("a.S()", "a.S.T()")),
        ("a call", "u.ts", SPACE.replace("new a.S()", "a.S()")),
        ("a comment", "u.ts", SPACE.replace("new a.S()", "a.S; // new a.S()")),
    ] {
        for home in CLOSED {
            assert_silent(name, &[home, used(path, NONE, &user)]);
        }
    }
    let ignored = "import * as a from './a';\n// @ts-ignore\nexport const u = new a.default();\n";
    assert_silent(
        "ts-ignore, default",
        &[
            broke(
                "a.ts",
                "export default class S {}\n",
                "export default abstract class S {}\n",
            ),
            used("u.ts", NONE, ignored),
        ],
    );
}

#[test]
fn a_class_that_is_not_surely_closed_is_silent() {
    for (name, before, after) in [
        (
            "parameter property",
            "export class S {\n  constructor(x?: number) {}\n}\n",
            "export class S {\n  constructor(protected x?: number) {}\n}\n",
        ),
        (
            "protected member",
            OPEN,
            "export class S {\n  protected b = 1;\n  constructor() {}\n}\n",
        ),
        (
            "overloads that disagree",
            OPEN,
            "export class S {\n  protected constructor();\n  constructor(a?: number) {}\n}\n",
        ),
        (
            "protected made private",
            PROTECTED,
            "export class S {\n  private constructor() {}\n}\n",
        ),
        (
            "not exported",
            "class S {\n  constructor() {}\n}\n\nexport const z = 1;\n",
            "class S {\n  protected constructor() {}\n}\n\nexport const z = 1;\n",
        ),
    ] {
        for user in [NAMED, SPACE] {
            assert_silent(
                name,
                &[broke("a.ts", before, after), used("u.ts", NONE, user)],
            );
        }
    }
}

/// The arity check already reports a call that no longer fits.
#[test]
fn a_protected_constructor_with_new_parameters_is_reported_once() {
    let protected = "export class S {\n  protected constructor(a: number) {}\n}\n";
    for user in [NAMED, SPACE] {
        for (side, _, _) in SIDES {
            let files = [broke("a.ts", OPEN, protected), used("u.ts", NONE, user)];
            let found = findings("new parameters", &files, side);
            assert_eq!(found.len(), 1, "{found:#?}");
        }
    }
}
