//! `super(1)` in a new TypeScript subclass after the other side changed how
//! many arguments the base constructor takes: git merges both clean and the
//! result does not compile (bead yonk-1lp83.211).
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};

/// A file as `[path, base, breaking, using, merged]`.
type File<'a> = [&'a str; 5];

const ONE: &str = "export class K { constructor(public n: number) {} }\n";
const TWO: &str = "export class K { constructor(public n: number, public m: number) {} }\n";
const OLD: &str = "import { K } from \"./a\"\nexport type Z = K\n";
const NEW: &str = "import { K } from \"./a\"\nexport type Z = K\nexport class S extends K { constructor() { super(1) } }\n";
const NONE: &str = "export const u = 0;\n";

/// A file only the breaking side changed.
const fn broke<'a>(path: &'a str, before: &'a str, after: &'a str) -> File<'a> {
    [path, before, after, before, after]
}

/// A file only the using side changed.
const fn used<'a>(path: &'a str, before: &'a str, after: &'a str) -> File<'a> {
    [path, before, before, after, after]
}

const GREW: File = broke("a.ts", ONE, TWO);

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
fn findings_in(
    name: &str,
    files: &[File],
    breaking: MergeSide,
    repo: Option<&dyn RepoFiles>,
) -> Vec<Finding> {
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
    match repo {
        Some(repo) => check_merge_in(&versions, repo),
        None => check_merge(&versions),
    }
}

fn findings(name: &str, files: &[File], breaking: MergeSide) -> Vec<Finding> {
    findings_in(name, files, breaking, None)
}

fn assert_silent(name: &str, files: &[File]) {
    for (side, _, _) in SIDES {
        assert_eq!(findings(name, files, side), [], "{name}, {side:?}");
    }
}

/// The one finding: the breaking side made `K` take `takes`, and the other one
/// added a call that passes `passes`.
fn finding(path: &str, side: usize, takes: &str, passes: &str) -> Finding {
    let (side, by, other) = SIDES[side];
    Finding {
        path: Some(path.to_string()),
        kind: FindingKind::ArityMismatch, // `yonk check` exits 2 on it.
        symbol: "K".to_string(),
        side: Some(side),
        message: format!(
            "{by} changed the constructor of `K` to take {takes}, but {other} added `super(..)` with {passes}"
        ),
    }
}

struct Positive {
    name: &'static str,
    files: Vec<File<'static>>,
    path: &'static str,
    takes: &'static str,
    passes: &'static str,
}

/// The merges with one finding. The first is the bead's, verbatim.
fn positives() -> Vec<Positive> {
    let mut out = vec![
        Positive {
            name: "ts-class-super-arity",
            files: vec![GREW, used("b.ts", OLD, NEW)],
            path: "b.ts",
            takes: "2 arguments",
            passes: "1 argument in `S`",
        },
        Positive {
            name: "same file",
            files: vec![[
                "a.ts",
                "export class K { constructor(n: number) {} }\n\nexport const z = 1;\n",
                "export class K { constructor(n: number, m: number) {} }\n\nexport const z = 1;\n",
                "export class K { constructor(n: number) {} }\n\nexport const z = 1;\n\nclass S extends K { constructor() { super(1) } }\n",
                "export class K { constructor(n: number, m: number) {} }\n\nexport const z = 1;\n\nclass S extends K { constructor() { super(1) } }\n",
            ]],
            path: "a.ts",
            takes: "2 arguments",
            passes: "1 argument in `S`",
        },
    ];
    let mut user = |name, text, passes| {
        out.push(Positive {
            name,
            files: vec![GREW, used("b.ts", NONE, text)],
            path: "b.ts",
            takes: "2 arguments",
            passes,
        })
    };
    let one = "1 argument in `S`";
    user(
        "aliased import",
        "import { K as B } from './a';\nexport class S extends B { constructor() { super(1); } }\n",
        one,
    );
    user(
        "namespace",
        "import * as a from './a';\nexport class S extends a.K { constructor() { super(1); } }\n",
        one,
    );
    user(
        "inside an if, with a comment",
        "import { K } from './a';\nexport class S extends K { constructor(c: boolean) { if (c) { super(1 /* n */); } else { super(1, 2); } } }\n",
        one,
    );
    user(
        "class expression",
        "import { K } from './a';\nexport const S = class extends K { constructor() { super(1); } };\n",
        "1 argument in an unnamed class",
    );
    user(
        "one finding for two calls",
        "import { K } from './a';\nexport class S extends K { constructor() { super(1); } }\nexport class T extends K { constructor() { super(2); } }\n",
        one,
    );
    user(
        "beside harmless mentions",
        "import { K } from './a';\nexport const all = [K, new K(1, 2)];\nexport class S extends K { constructor() { super(1); } }\n",
        one,
    );
    for text in [
        "import B from './a';\nexport class S extends B { constructor() { super(1); } }\n",
        "import { default as B } from './a';\nexport class S extends B { constructor() { super(1); } }\n",
        "import * as a from './a';\nexport class S extends a.default { constructor() { super(1); } }\n",
    ] {
        out.push(Positive {
            name: "default export",
            files: vec![
                broke(
                    "a.ts",
                    "export default class K { constructor(n: number) {} }\n",
                    "export default class K { constructor(n: number, m: number) {} }\n",
                ),
                used("b.ts", NONE, text),
            ],
            path: "b.ts",
            takes: "2 arguments",
            passes: one,
        });
    }
    let mut home = |name, before, after, takes, text, passes| {
        out.push(Positive {
            name,
            files: vec![broke("a.ts", before, after), used("b.ts", NONE, text)],
            path: "b.ts",
            takes,
            passes,
        })
    };
    let user = "import { K } from './a';\nexport class S extends K { constructor() { super(1); } }\n";
    home(
        "abstract base",
        "export abstract class K { constructor(n: number) {} }\n",
        "export abstract class K { constructor(n: number, m: number) {} }\n",
        "2 arguments",
        user,
        one,
    );
    home(
        "protected constructor",
        "export class K { protected constructor(n: number) {} }\n",
        "export class K { protected constructor(n: number, m: number) {} }\n",
        "2 arguments",
        user,
        one,
    );
    home(
        "exported by a list",
        "class K { constructor(n: number) {} }\nexport { K };\n",
        "class K { constructor(n: number, m: number) {} }\nexport { K };\n",
        "2 arguments",
        user,
        one,
    );
    home(
        "generic base",
        "export class K<T> { constructor(n: T) {} }\n",
        "export class K<T> { constructor(n: T, m: T) {} }\n",
        "2 arguments",
        "import { K } from './a';\nexport class S extends K<number> { constructor() { super(1); } }\n",
        one,
    );
    home(
        "removed parameter",
        TWO,
        ONE,
        "1 argument",
        "import { K } from './a';\nexport class S extends K { constructor() { super(1, 2); } }\n",
        "2 arguments in `S`",
    );
    home(
        "optional made required",
        "export class K { constructor(n: number, m?: number) {} }\n",
        "export class K { constructor(n: number, m: number) {} }\n",
        "2 arguments",
        user,
        one,
    );
    home(
        "a range",
        "export class K { constructor() {} }\n",
        "export class K { constructor(n: number, m = 1) {} }\n",
        "1 to 2 arguments",
        "import { K } from './a';\nexport class S extends K { constructor() { super(); } }\n",
        "no arguments in `S`",
    );
    home(
        "a rest parameter",
        "export class K { constructor(n: number) {} }\n",
        "export class K { constructor(n: number, m: number, ...r: number[]) {} }\n",
        "at least 2 arguments",
        user,
        one,
    );
    home(
        "a callback that returns void",
        "export class K { constructor(n: number) {} }\n",
        "export class K { constructor(n: number, f: () => void) {} }\n",
        "2 arguments",
        user,
        one,
    );
    out
}

#[test]
fn a_super_call_that_no_longer_fits_is_reported() {
    for p in positives() {
        for (i, (side, _, _)) in SIDES.into_iter().enumerate() {
            assert_eq!(
                findings(p.name, &p.files, side),
                [finding(p.path, i, p.takes, p.passes)],
                "{}, {side:?}",
                p.name
            );
        }
    }
}

#[test]
fn one_side_alone_is_silent() {
    for p in positives() {
        let only = |version: usize| -> Vec<File> {
            let one = |f: &File<'static>| -> File<'static> {
                let text = |v: usize| if v == version { f[v] } else { f[1] };
                [f[0], f[1], text(2), text(3), f[version]]
            };
            p.files.iter().map(one).collect()
        };
        assert_silent(p.name, &only(2));
        assert_silent(p.name, &only(3));
    }
}

/// A user file with `body` after an import of `K`.
fn importing(body: &str) -> String {
    format!("import {{ K }} from './a';\n{body}\n")
}

const SUB: &str = "export class S extends K { constructor() { super(1); } }";

#[test]
fn a_changed_constructor_that_may_still_fit_is_silent() {
    let user = importing(SUB);
    for (name, before, after) in [
        ("optional", "n: number", "n: number, m?: number"),
        ("default", "n: number", "n: number, m = 1"),
        ("rest", "n: number", "n: number, ...m: number[]"),
        ("void", "n: number", "n: number, m: void"),
        ("a union with void", "n: number", "n: number, m: string | void"),
        ("a tuple", "...n: [number]", "n: number, m: number"),
        ("a tuple after", "n: number", "...n: [number, number]"),
        ("a type only", "n: number", "n: string"),
        ("never fitted", "n: number, m: number", "n: number, m: number, o: number"),
    ] {
        let class = |list: &str| format!("export class K {{ constructor({list}) {{}} }}\n");
        assert_silent(
            name,
            &[broke("a.ts", &class(before), &class(after)), used("b.ts", NONE, &user)],
        );
    }
    let two = "constructor(n: number, m: number) {}";
    for (name, before, after) in [
        (
            "new overloads",
            "constructor(n: number) {}",
            "constructor(n: number); constructor(n: number, m: number); constructor(n: number, m?: number) {}",
        ),
        (
            "overloads before",
            "constructor(n: number); constructor(n: number, m?: number) {}",
            two,
        ),
        ("a new constructor", "a = 1;", two),
        ("private", "constructor(n: number) {}", "private constructor(n: number, m: number) {}"),
        (
            "arguments",
            "constructor(n: number) {}",
            "constructor(n: number, m: number) { go(arguments.length); }",
        ),
    ] {
        let class = |body: &str| format!("export class K {{ {body} }}\n");
        let (before, after) = (class(before), class(after));
        let files = [
            broke("a.ts", &before, &after),
            used("b.ts", NONE, &user),
        ];
        for (side, _, _) in SIDES {
            let found = findings(name, &files, side);
            let arity = |f: &&Finding| f.message.contains("super(..)");
            assert_eq!(found.iter().find(arity), None, "{name}, {side:?}");
        }
    }
    for (name, params) in [("a void default", "<T = void>"), ("void passed", "<T>")] {
        let class = |list: &str| format!("export class K{params} {{ constructor({list}) {{}} }}\n");
        let user = match name {
            "void passed" => user.replace("extends K", "extends K<void>"),
            _ => user.clone(),
        };
        assert_silent(
            name,
            &[broke("a.ts", &class("n: number"), &class("n: number, m: T")), used("b.ts", NONE, &user)],
        );
    }
}

#[test]
fn a_call_that_is_not_surely_to_the_class_is_silent() {
    for (name, body) in [
        ("a spread", "export class S extends K { constructor(a: [number, number]) { super(...a); } }"),
        ("a spread after", "export class S extends K { constructor(a: [number]) { super(1, ...a); } }"),
        ("already right", "export class S extends K { constructor() { super(1, 2); } }"),
        ("extends a call", "export class S extends mix(K) { constructor() { super(1); } }"),
        ("extends an expression", "export class S extends (c ? K : J) { constructor() { super(1); } }"),
        ("extends another class", "class J { constructor(n: number) {} }\nexport const k = K;\nexport class S extends J { constructor() { super(1); } }"),
        ("an inner class", "export class S extends K { constructor() { super(1, 2); class T extends J { constructor() { super(1); } } } }"),
        ("a method of the superclass", "export class S extends K { a() { super.a(1); } }"),
        ("a parameter K", "export function f(K: any) { return class S extends K { constructor() { super(1); } }; }"),
        ("a local class K", "export function f() { class K { constructor(n: number) {} } return class S extends K { constructor() { super(1); } }; }"),
        ("a local const K", "export function f() { const K = J; return class S extends K { constructor() { super(1); } }; }"),
        ("K reassigned", "K = J;\nexport class S extends K { constructor() { super(1); } }"),
        ("an error turned off", "export class S extends K { constructor() {\n// @ts-ignore\nsuper(1); } }"),
        ("an expected error", "export class S extends K { constructor() {\n// @ts-expect-error\nsuper(1); } }"),
    ] {
        assert_silent(name, &[GREW, used("b.ts", NONE, &importing(body))]);
    }
    for (name, import) in [
        ("a package", "import { K } from 'a';"),
        ("a path alias", "import { K } from '@/a';"),
        ("another file", "import { K } from './c';"),
        ("another name", "import { J as K } from './a';"),
        ("a type import", "import type { K } from './a';"),
        ("not the default", "import K from './a';"),
    ] {
        assert_silent(name, &[GREW, used("b.ts", NONE, &format!("{import}\n{SUB}\n"))]);
    }
    let space = "import * as a from './a';\nexport class S extends a.K { constructor() { super(1); } }\n";
    for (name, more) in [
        ("passed whole", "go(a);"),
        ("shadowed", "export const f = (a: any) => a;"),
    ] {
        assert_silent(name, &[GREW, used("b.ts", NONE, &format!("{space}{more}\n"))]);
    }
    let other = space.replace("a.K", "a.J");
    assert_silent("another member", &[GREW, used("b.ts", NONE, &other)]);
}

#[test]
fn the_merge_as_a_whole_can_leave_doubt() {
    let user = importing(SUB);
    // `./a` may be either file.
    assert_silent(
        "two homes",
        &[
            GREW,
            broke("a/index.ts", NONE, "export const u = 1;\n"),
            used("b.ts", NONE, &user),
        ],
    );
    let javascript = "import { K } from './a';\nexport class S extends K { constructor() { super(1); } }\n";
    assert_silent("a JavaScript caller", &[GREW, used("b.js", NONE, javascript)]);
    assert_silent(
        "both sides change the constructor",
        &[["a.ts", ONE, TWO, TWO, TWO], used("b.ts", NONE, &user)],
    );
    assert_silent(
        "the merge keeps the old constructor",
        &[["a.ts", ONE, TWO, ONE, ONE], used("b.ts", NONE, &user)],
    );
    assert_silent(
        "exported under another name",
        &[
            broke(
                "a.ts",
                "class K { constructor(n: number) {} }\nexport { K as L };\n",
                "class K { constructor(n: number, m: number) {} }\nexport { K as L };\n",
            ),
            used("b.ts", NONE, &user),
        ],
    );
}

#[test]
fn what_was_broken_before_the_merge_is_silent() {
    let stale = importing(SUB);
    let more = format!("{stale}{}\n", SUB.replace("class S", "class T"));
    // The breaking side left a `super(1)` that no longer fits.
    assert_silent("a stale call", &[GREW, used("b.ts", &stale, &more)]);
    assert_silent(
        "a stale call in another file",
        &[GREW, used("c.ts", &stale, &format!("{stale}export const z = 1;\n")), used("b.ts", NONE, &stale)],
    );
    assert_silent(
        "never accepted",
        &[GREW, used("b.ts", NONE, &stale.replace("super(1)", "super(1, 2, 3)"))],
    );
}

/// A repository in which only `path` exists beside the merge.
struct Repo(&'static str);

impl RepoFiles for Repo {
    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        let text = |p: &String| (p == self.0).then(|| NONE.to_string());
        paths.iter().map(text).collect()
    }
}

/// `./a` is `a.ts` before `a/index.ts`.
#[test]
fn a_file_that_wins_over_the_index_is_looked_for() {
    let files = [broke("a/index.ts", ONE, TWO), used("b.ts", OLD, NEW)];
    for (i, (side, _, _)) in SIDES.into_iter().enumerate() {
        let run = |repo| findings_in("index", &files, side, Some(&Repo(repo)));
        assert_eq!(run("a.ts"), [], "{side:?}");
        assert_eq!(
            run("other.ts"),
            [finding("b.ts", i, "2 arguments", "1 argument in `S`")],
            "{side:?}"
        );
    }
}
