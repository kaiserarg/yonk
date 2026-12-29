//! A `new L()` of a TypeScript class exported as `export { K as L }`, and a
//! `new K()` of a default class without a name, after the other side closed the
//! class: git merges both clean and the result does not compile (bead
//! yonk-1lp83.266).
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};

/// A file as `[path, base, breaking, using, merged]`.
type File<'a> = [&'a str; 5];

const RENAMED: &str = "class K {\n  n = 1;\n}\nexport { K as L };\n";
const RENAMED_ABSTRACT: &str = "abstract class K {\n  n = 1;\n}\nexport { K as L };\n";
const RENAMED_PRIVATE: &str =
    "class K {\n  private constructor() {}\n  n = 1;\n}\nexport { K as L };\n";
const RENAMED_PROTECTED: &str =
    "class K {\n  protected constructor() {}\n  n = 1;\n}\nexport { K as L };\n";
const UNNAMED: &str = "export default class {\n  n = 1;\n}\n";
const UNNAMED_PRIVATE: &str = "export default class {\n  private constructor() {}\n  n = 1;\n}\n";
const UNNAMED_PROTECTED: &str =
    "export default class {\n  protected constructor() {}\n  n = 1;\n}\n";

const NONE: &str = "export function z(): number {\n  return 0;\n}\n";
const USE: &str = "import { L } from \"./a\";\nexport function z(): number {\n  return 0;\n}\nexport const y = new L();\n";
const DEFAULT_USE: &str = "import K from \"./a\";\nexport function z(): number {\n  return 0;\n}\nexport const y = new K();\n";

/// A file only the breaking side changed.
const fn broke<'a>(path: &'a str, before: &'a str, after: &'a str) -> File<'a> {
    [path, before, after, before, after]
}

/// A file only the using side changed.
const fn used<'a>(path: &'a str, before: &'a str, after: &'a str) -> File<'a> {
    [path, before, before, after, after]
}

const CLOSED: [File; 3] = [
    broke("a.ts", RENAMED, RENAMED_ABSTRACT),
    broke("a.ts", RENAMED, RENAMED_PRIVATE),
    broke("a.ts", RENAMED, RENAMED_PROTECTED),
];
const DEFAULT_CLOSED: [File; 2] = [
    broke("a.ts", UNNAMED, UNNAMED_PRIVATE),
    broke("a.ts", UNNAMED, UNNAMED_PROTECTED),
];

const ABSTRACT_CHANGE: &str = "`K` abstract";
const PRIVATE_CHANGE: &str = "the constructor of `K` private";
const PROTECTED_CHANGE: &str = "the constructor of `K` protected";
const DEFAULT_PRIVATE_CHANGE: &str = "the constructor of the default class private";
const DEFAULT_PROTECTED_CHANGE: &str = "the constructor of the default class protected";

const SIDES: [(MergeSide, &str, &str); 2] = [
    (MergeSide::Ours, "ours", "theirs"),
    (MergeSide::Theirs, "theirs", "ours"),
];

fn parses(src: &str) -> bool {
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into())
        .expect("the grammar loads");
    let tree = parser.parse(src, None).expect("a tree");
    !tree.root_node().has_error()
}

/// Every finding of the merge, `breaking` being the side given.
fn unparsed_findings(files: &[File], breaking: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|&[path, base, breaking_text, using, merged]| {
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

/// [`unparsed_findings`] of files that all parse, so that no test is silent
/// because of a typo.
fn findings(name: &str, files: &[File], breaking: MergeSide) -> Vec<Finding> {
    for [path, texts @ ..] in files {
        for text in texts {
            assert!(parses(text), "{name}: {path}\n{text}");
        }
    }
    unparsed_findings(files, breaking)
}

fn assert_silent(name: &str, files: &[File]) {
    for (side, _, _) in SIDES {
        assert_eq!(findings(name, files, side), [], "{name}, {side:?}");
    }
}

/// A merge with one finding, in the last of its files.
struct Found {
    name: &'static str,
    files: Vec<File<'static>>,
    symbol: &'static str,
    /// What the breaking side made, and what the other side added.
    change: &'static str,
    added: &'static str,
}

fn positives() -> Vec<Found> {
    let mut out = vec![Found {
        name: "ts-abstract-renamed", // The bead's, verbatim.
        files: vec![CLOSED[0], used("b.ts", NONE, USE)],
        symbol: "K",
        change: ABSTRACT_CHANGE,
        added: "`new L()`",
    }];
    let changes = [ABSTRACT_CHANGE, PRIVATE_CHANGE, PROTECTED_CHANGE];
    for (home, change) in CLOSED.into_iter().zip(changes) {
        for (name, user, added) in [
            ("renamed", USE, "`new L()`"),
            (
                "renamed again by the import",
                "import { L as M } from \"./a\";\nexport const y = new M();\n",
                "`new L()`",
            ),
            (
                "imported under the class's own name",
                "import { L as K } from \"./a\";\nexport const y = new K();\n",
                "`new L()`",
            ),
            (
                "two uses",
                "import { L } from \"./a\";\nexport const y = [new L(), new L()];\n",
                "2 uses of `new L()`",
            ),
        ] {
            out.push(Found {
                name,
                files: vec![home, used("b.ts", NONE, user)],
                symbol: "K",
                change,
                added,
            });
        }
    }
    out.push(Found {
        name: "in the declaring file, by its own name",
        files: vec![[
            "a.ts",
            "class K {\n  n = 1;\n}\n\nexport const z = 1;\n\nexport { K as L };\n",
            "abstract class K {\n  n = 1;\n}\n\nexport const z = 1;\n\nexport { K as L };\n",
            "class K {\n  n = 1;\n}\n\nexport const z = 1;\n\nexport { K as L };\n\nexport const y = new K();\n",
            "abstract class K {\n  n = 1;\n}\n\nexport const z = 1;\n\nexport { K as L };\n\nexport const y = new K();\n",
        ]],
        symbol: "K",
        change: ABSTRACT_CHANGE,
        added: "`new K()`",
    });
    let changes = [DEFAULT_PRIVATE_CHANGE, DEFAULT_PROTECTED_CHANGE];
    for (home, change) in DEFAULT_CLOSED.into_iter().zip(changes) {
        for (name, user, added) in [
            ("unnamed default", DEFAULT_USE, "a `new` of it"),
            (
                "unnamed default, as a specifier",
                "import { default as K } from \"./a\";\nexport const y = new K();\n",
                "a `new` of it",
            ),
            (
                "unnamed default, through a namespace",
                "import * as a from \"./a\";\nexport const y = new a.default();\n",
                "a `new` of it",
            ),
            (
                "unnamed default, two uses",
                "import K from \"./a\";\nexport const y = [new K(), new K()];\n",
                "2 `new` expressions of it",
            ),
        ] {
            out.push(Found {
                name,
                files: vec![home, used("b.ts", NONE, user)],
                symbol: "default",
                change,
                added,
            });
        }
    }
    out
}

#[test]
fn reports_the_new_of_a_closed_class() {
    for found in positives() {
        let path = found.files.last().map(|f| f[0].to_string());
        for (side, by, other) in SIDES {
            let want = Finding {
                path: path.clone(),
                kind: FindingKind::MissingField, // `yonk check` exits 2 on it.
                symbol: found.symbol.to_string(),
                side: Some(side),
                message: format!(
                    "{by} made {}, but {other} added {}",
                    found.change, found.added
                ),
            };
            let name = found.name;
            assert_eq!(
                findings(name, &found.files, side),
                [want],
                "{name}, {side:?}"
            );
        }
    }
}

/// Only one side changed anything, so the merge is that side.
#[test]
fn a_one_sided_merge_is_silent() {
    for Found { name, files, .. } in positives() {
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
    let homes = CLOSED.map(|home| (home, USE));
    let defaults = DEFAULT_CLOSED.map(|home| (home, DEFAULT_USE));
    for (home, user) in homes.into_iter().chain(defaults) {
        let [path, _, closed, ..] = home;
        let edited = closed.replace("n = 1", "n = 2");
        assert_silent(
            "closed in base",
            &[broke(path, closed, &edited), used("b.ts", NONE, user)],
        );
        let more = format!("{user}export const more = 1;\n");
        assert_silent(
            "the `new` is in base",
            &[home, used("b.ts", user, &more)],
        );
        assert_silent(
            "the `new` only moved",
            &[home, used("b.ts", user, NONE), used("c.ts", "", user)],
        );
    }
    let space = "import * as a from \"./a\";\nexport const y = new a.L();\n";
    for home in CLOSED {
        assert_silent("from a namespace", &[home, used("b.ts", space, USE)]);
    }
}

/// The using side renames the export together with its import.
#[test]
fn a_renamed_export_with_a_new_from_base_is_silent() {
    let user = |name: &str| USE.replace('L', name);
    for [path, base, breaking, ..] in CLOSED {
        for (from, to) in [
            ("export { K as L };", "export { K as M };"),
            ("export { K };", "export { K as M };"),
            ("export { K as L };", "export { K };"),
        ] {
            let name = |export: &str| match export {
                "export { K as L };" => "L",
                "export { K };" => "K",
                _ => "M",
            };
            let text = |class: &str, export: &str| class.replace("export { K as L };", export);
            assert_silent(
                &format!("{from} to {to}"),
                &[
                    [
                        path,
                        &text(base, from),
                        &text(breaking, from),
                        &text(base, to),
                        &text(breaking, to),
                    ],
                    used("b.ts", &user(name(from)), &user(name(to))),
                ],
            );
        }
    }
}

#[test]
fn a_class_exported_twice_is_silent() {
    for exports in [
        "export { K, K as L };",
        "export { K as L, K as M };",
        "export { K as L };\nexport { K as M };",
        "export { K as L };\nexport default K;",
        "export { K as L, K as default };",
        // Errors of their own: which one is `L` is not clear.
        "export { K as L };\nexport const L = Date;",
        "export { K as L };\nexport const { L } = Date;",
        "export { K as L };\nexport { L } from \"./c\";",
        "export { K as L };\nexport * as L from \"./c\";",
    ] {
        for [path, base, breaking, ..] in CLOSED {
            let text = |class: &str| class.replace("export { K as L };", exports);
            assert_silent(
                exports,
                &[
                    broke(path, &text(base), &text(breaking)),
                    used("b.ts", NONE, USE),
                ],
            );
        }
    }
}

/// What else the module exports says nothing about `L`.
#[test]
fn other_exports_do_not_hide_the_class() {
    for exports in [
        "export const M = 1, N = () => \"L\";",
        "export type { K as T };",
        "export * from \"./c\";",
        "export default function f() {}",
        "export interface I {}",
    ] {
        for [path, base, breaking, ..] in CLOSED {
            let text = |class: &str| format!("{class}{exports}\n");
            let (base, breaking) = (text(base), text(breaking));
            let files = [broke(path, &base, &breaking), used("b.ts", NONE, USE)];
            for (side, _, _) in SIDES {
                let found = findings(exports, &files, side);
                assert_eq!(found.len(), 1, "{exports}: {found:#?}");
            }
        }
    }
}

#[test]
fn an_export_that_is_not_the_class_as_a_value_is_silent() {
    for exports in [
        "export type { K as L };",
        "export { type K as L };",
        "class J {}\nexport { J as L };",
        "export { K as \"L\" };",
        "export { K as L } from \"./c\";",
    ] {
        for [path, base, breaking, ..] in CLOSED {
            let text = |class: &str| class.replace("export { K as L };", exports);
            assert_silent(
                exports,
                &[
                    broke(path, &text(base), &text(breaking)),
                    used("b.ts", NONE, USE),
                ],
            );
        }
    }
}

#[test]
fn a_barrel_file_is_silent() {
    let from_barrel = |user: &str| user.replace("./a", "./index");
    for home in CLOSED {
        for barrel in ["export * from \"./a\";\n", "export { L } from \"./a\";\n"] {
            assert_silent(
                barrel,
                &[
                    home,
                    used("index.ts", "", barrel),
                    used("b.ts", NONE, &from_barrel(USE)),
                ],
            );
        }
    }
    for home in DEFAULT_CLOSED {
        assert_silent(
            "default",
            &[
                home,
                used("index.ts", "", "export { default } from \"./a\";\n"),
                used("b.ts", NONE, &from_barrel(DEFAULT_USE)),
            ],
        );
    }
}

/// Each text binds the imported name `X` again.
#[test]
fn a_name_that_is_bound_again_is_silent() {
    for (name, rest) in [
        ("parameter", "export function f(X: any) {\n  return new X();\n}\n"),
        ("arrow parameter", "export const f = X => new X();\n"),
        (
            "local",
            "export function f() {\n  const X = Date;\n  return new X();\n}\n",
        ),
        (
            "local class",
            "export function f() {\n  class X {}\n  return new X();\n}\n",
        ),
        (
            "second import",
            "import { X } from \"./c\";\nexport const y = new X();\n",
        ),
    ] {
        for home in CLOSED {
            let user = format!("import {{ X }} from \"./a\";\n{rest}").replace('X', "L");
            assert_silent(name, &[home, used("b.ts", NONE, &user)]);
        }
        for home in DEFAULT_CLOSED {
            let user = format!("import X from \"./a\";\n{rest}");
            assert_silent(name, &[home, used("b.ts", NONE, &user)]);
        }
    }
}

#[test]
fn a_new_that_is_not_surely_an_error_is_silent() {
    for (homes, user) in [(&CLOSED[..], USE), (&DEFAULT_CLOSED[..], DEFAULT_USE)] {
        for (name, path, user) in [
            ("JavaScript", "b.js", user.to_string()),
            ("import type", "b.ts", user.replace("import", "import type")),
            (
                "ts-ignore",
                "b.ts",
                user.replace("export const", "// @ts-ignore\nexport const"),
            ),
            ("another module", "b.ts", user.replace("./a", "./c")),
            ("a package", "b.ts", user.replace("./a", "a")),
        ] {
            for home in homes {
                assert_silent(name, &[*home, used(path, NONE, &user)]);
            }
        }
    }
    for home in CLOSED {
        for (name, user) in [
            ("the name is not exported", USE.replace('L', "K")),
            ("the default is not exported", USE.replace("{ L }", "L")),
            (
                "a class of the using file",
                "class L {}\nexport const y = new L();\n".to_string(),
            ),
        ] {
            assert_silent(name, &[home, used("b.ts", NONE, &user)]);
        }
    }
    for home in DEFAULT_CLOSED {
        let named = DEFAULT_USE.replace("import K", "import { K }");
        assert_silent("a named import", &[home, used("b.ts", NONE, &named)]);
    }
}

/// A file that turns off type errors, but doesn't use the class.
#[test]
fn an_unrelated_file_without_type_errors_hides_nothing() {
    let before = "// @ts-ignore\nexport default 1;\n";
    let after = "// @ts-ignore\nexport default 2;\n";
    let homes = CLOSED.map(|home| (home, USE));
    let defaults = DEFAULT_CLOSED.map(|home| (home, DEFAULT_USE));
    for (home, user) in homes.into_iter().chain(defaults) {
        let files = [
            home,
            used("b.ts", NONE, user),
            used("c.ts", before, after),
        ];
        for (side, _, _) in SIDES {
            let found = findings("unrelated", &files, side);
            assert_eq!(found.len(), 1, "{found:#?}");
        }
    }
}

/// The arity check already reports a call that no longer fits.
#[test]
fn a_closed_constructor_with_new_parameters_is_reported_once() {
    for (homes, user) in [
        (&CLOSED[1..], USE),
        (&DEFAULT_CLOSED[..], DEFAULT_USE),
    ] {
        for [path, base, breaking, ..] in homes {
            let base = base.replace("  n = 1", "  constructor() {}\n  n = 1");
            let breaking = breaking.replace("constructor()", "constructor(a: number)");
            let files = [broke(path, &base, &breaking), used("b.ts", NONE, user)];
            for (side, _, _) in SIDES {
                let found = findings("new parameters", &files, side);
                assert_eq!(found.len(), 1, "{found:#?}");
            }
        }
    }
}

/// A limit of the check, not a merge that compiles: the bead's
/// `ts-abstract-default`. The grammar can't parse an abstract class without a
/// name, so the checks never see the file. If this fails after an update of
/// the grammar, the case can be reported.
#[test]
fn an_unnamed_abstract_default_is_a_known_limit() {
    let closed = "export default abstract class {\n  n = 1;\n}\n";
    assert!(!parses(closed));
    let files = [
        broke("a.ts", UNNAMED, closed),
        used("b.ts", NONE, DEFAULT_USE),
    ];
    for (side, _, _) in SIDES {
        assert_eq!(unparsed_findings(&files, side), []);
    }
}
