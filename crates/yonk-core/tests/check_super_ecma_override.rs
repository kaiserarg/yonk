//! `override run()` in a TypeScript subclass after the other side renamed or
//! removed `run` in the base class: git merges both clean and the result does
//! not compile (bead yonk-1lp83.404).
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};

/// A file as `[path, base, breaking, using, merged]`.
type File<'a> = [&'a str; 5];

const RUN: &str = "export class K {\n  run(): void {}\n  go(): void {}\n}\n";
const START: &str = "export class K {\n  start(): void {}\n  go(): void {}\n}\n";
const OLD: &str = "import { K } from './a';\n\nexport const z = 1;\n";
const NEW: &str = "import { K } from './a';\n\nexport const z = 1;\nexport class S extends K {\n  override run(): void {}\n}\n";
const NONE: &str = "export const u = 0;\n";

/// A file only the breaking side changed.
const fn broke<'a>(path: &'a str, before: &'a str, after: &'a str) -> File<'a> {
    [path, before, after, before, after]
}

/// A file only the using side changed.
const fn used<'a>(path: &'a str, before: &'a str, after: &'a str) -> File<'a> {
    [path, before, before, after, after]
}

const RENAMED: File = broke("a.ts", RUN, START);
const ADDED: File = used("b.ts", OLD, NEW);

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

/// The one finding: the breaking side removed `K.run`, and the other one
/// overrides it in `subclass`.
fn finding(path: &str, side: usize, subclass: &str) -> Finding {
    let (side, by, other) = SIDES[side];
    Finding {
        path: Some(path.to_string()),
        kind: FindingKind::BrokenReference,
        symbol: "run".to_string(),
        side: Some(side),
        message: format!(
            "{by} removed `run` from the class `K`, but {other} added `override run` in {subclass}"
        ),
    }
}

struct Positive {
    name: &'static str,
    files: Vec<File<'static>>,
    path: &'static str,
    subclass: &'static str,
}

/// The merges with one finding. The first is the bead's, verbatim.
fn positives() -> Vec<Positive> {
    let mut out = vec![
        Positive {
            name: "override",
            files: vec![RENAMED, ADDED],
            path: "b.ts",
            subclass: "`S`",
        },
        Positive {
            name: "same file",
            files: vec![[
                "a.ts",
                "export class K {\n  run(): void {}\n}\n\nexport const z = 1;\n",
                "export class K {\n  start(): void {}\n}\n\nexport const z = 1;\n",
                "export class K {\n  run(): void {}\n}\n\nexport const z = 1;\n\nclass S extends K {\n  override run(): void {}\n}\n",
                "export class K {\n  start(): void {}\n}\n\nexport const z = 1;\n\nclass S extends K {\n  override run(): void {}\n}\n",
            ]],
            path: "a.ts",
            subclass: "`S`",
        },
    ];
    for (name, before, after, subclass) in [
        (
            "aliased import",
            NONE,
            "import { K as B } from './a';\nexport class S extends B { override run(): void {} }\n",
            "`S`",
        ),
        (
            "namespace",
            NONE,
            "import * as a from './a';\nexport class S extends a.K { override run(): void {} }\n",
            "`S`",
        ),
        (
            "a field for a method",
            NONE,
            "import { K } from './a';\nexport class S extends K { override run = (): void => {}; }\n",
            "`S`",
        ),
        (
            "an existing subclass",
            "import { K } from './a';\nexport class S extends K {}\n",
            "import { K } from './a';\nexport class S extends K { override run(): void {} }\n",
            "`S`",
        ),
        (
            "one finding for two subclasses",
            NONE,
            "import { K } from './a';\nexport class S extends K { override run(): void {} }\nexport class T extends K { override run(): void {} }\n",
            "`S`",
        ),
        (
            "it calls the old method",
            NONE,
            "import { K } from './a';\nexport class S extends K { override run(): void { super.run(); } }\n",
            "`S`",
        ),
    ] {
        out.push(Positive {
            name,
            files: vec![RENAMED, used("b.ts", before, after)],
            path: "b.ts",
            subclass,
        });
    }
    let sub = "import { K } from './a';\nexport class S extends K { override run(): void {} }\n";
    for (name, before, after, user) in [
        (
            "deleted",
            RUN,
            "export class K {\n  go(): void {}\n}\n",
            sub,
        ),
        (
            "default export",
            "export default class K { run(): void {} }\n",
            "export default class K { start(): void {} }\n",
            "import B from './a';\nexport class S extends B { override run(): void {} }\n",
        ),
        (
            "a field",
            "export class K { run = 1; }\n",
            "export class K { start = 1; }\n",
            "import { K } from './a';\nexport class S extends K { override run = 2; }\n",
        ),
        (
            "a getter",
            "export class K { get run(): number { return 1; } }\n",
            "export class K { get start(): number { return 1; } }\n",
            "import { K } from './a';\nexport class S extends K { override get run(): number { return 2; } }\n",
        ),
        (
            "async",
            "export class K { async run(): Promise<void> {} }\n",
            "export class K { async start(): Promise<void> {} }\n",
            "import { K } from './a';\nexport class S extends K { override async run(): Promise<void> {} }\n",
        ),
        (
            "protected",
            "export abstract class K { protected abstract run(): void; }\n",
            "export abstract class K { protected abstract start(): void; }\n",
            "import { K } from './a';\nexport abstract class S extends K { protected override run(): void {} }\n",
        ),
        (
            "generic base",
            "export class K<T> { run(t: T): void {} }\n",
            "export class K<T> { start(t: T): void {} }\n",
            "import { K } from './a';\nexport class S extends K<number> { override run(t: number): void {} }\n",
        ),
        (
            "a base class in the same file without the member",
            "class J { go(): void {} }\nexport class K extends J { run(): void {} }\n",
            "class J { go(): void {} }\nexport class K extends J { start(): void {} }\n",
            sub,
        ),
        (
            "beside a constructor",
            "export class K { constructor(public n: number) {} run(): void {} }\n",
            "export class K { constructor(public n: number) {} start(): void {} }\n",
            sub,
        ),
    ] {
        out.push(Positive {
            name,
            files: vec![broke("a.ts", before, after), used("b.ts", NONE, user)],
            path: "b.ts",
            subclass: "`S`",
        });
    }
    out
}

#[test]
fn an_override_of_a_removed_member_is_reported() {
    for p in positives() {
        for (i, (side, _, _)) in SIDES.into_iter().enumerate() {
            assert_eq!(
                findings(p.name, &p.files, side),
                [finding(p.path, i, p.subclass)],
                "{}, {side:?}",
                p.name
            );
        }
    }
}

/// The name-only check counts `run` in a class that is no entity of its own as a
/// use: the member is not reported again.
#[test]
fn a_member_that_the_name_only_check_reports_is_reported_once() {
    let user = importing("export const S = class extends K { override run(): void {} };");
    for (side, by, other) in SIDES {
        let found = findings("class expression", &[RENAMED, used("b.ts", NONE, &user)], side);
        let message = format!(
            "`run` was renamed or deleted by {by}, but {other} added 1 use of it that the merge kept"
        );
        let [found] = found.as_slice() else {
            panic!("{side:?}: {found:?}");
        };
        assert_eq!(found.message, message);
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

const SUB: &str = "export class S extends K { override run(): void {} }";

/// The merge in which `a.ts` goes from `before` to `after`, and the other side
/// adds [`SUB`].
fn assert_home_silent(name: &str, before: &str, after: &str) {
    assert_silent(
        name,
        &[
            broke("a.ts", before, after),
            used("b.ts", NONE, &importing(SUB)),
        ],
    );
}

#[test]
fn a_base_class_with_an_unreadable_base_is_silent() {
    for (name, head, base) in [
        ("an import", "import { J } from './j';", "J"),
        ("a namespace", "import * as j from './j';", "j.J"),
        ("a mixin", "import { mix, J } from './j';", "mix(J)"),
        ("a global", "", "Event"),
        ("itself", "", "K"),
    ] {
        let class = |member: &str| {
            format!("{head}\nexport class K extends {base} {{ {member}(): void {{}} }}\n")
        };
        assert_home_silent(name, &class("run"), &class("start"));
    }
    let chain = |member: &str| {
        format!("import {{ I }} from './i';\nclass J extends I {{}}\nexport class K extends J {{ {member}(): void {{}} }}\n")
    };
    assert_home_silent("further up", &chain("run"), &chain("start"));
}

#[test]
fn a_subclass_of_a_mixin_is_silent() {
    let user = importing("export class S extends mix(K) { override run(): void {} }");
    assert_silent("mixin", &[RENAMED, used("b.ts", NONE, &user)]);
}

#[test]
fn an_interface_merged_into_the_class_is_silent() {
    let more = "export interface K { run(): void }\n";
    assert_home_silent(
        "in every version",
        &format!("{RUN}{more}"),
        &format!("{START}{more}"),
    );
    assert_home_silent("in the merge", RUN, &format!("{START}{more}"));
    let user = importing(SUB);
    let augment =
        "import './a';\ndeclare module './a' {\n  interface K {\n    run(): void;\n  }\n}\n";
    assert_silent(
        "in another file",
        &[
            RENAMED,
            used("b.ts", NONE, &user),
            broke("c.ts", NONE, augment),
        ],
    );
}

#[test]
fn a_member_that_still_exists_up_the_chain_is_silent() {
    for (name, member) in [
        ("a method", "run(): void {}"),
        ("a property", "run = (): void => {};"),
        ("a getter", "get run(): () => void { return () => {}; }"),
    ] {
        let home = |up: &str, own: &str| {
            format!("class I {{ {up} }}\nclass J extends I {{}}\nexport class K extends J {{ {own} }}\n")
        };
        assert_home_silent(name, &home("", "run(): void {}"), &home(member, ""));
    }
}

#[test]
fn a_member_that_is_now_of_another_kind_is_not_gone() {
    for (name, after) in [
        ("a property", "run = (): void => {};"),
        ("a getter", "get run(): () => void { return () => {}; }"),
        ("a parameter", "constructor(public run: () => void) {}"),
        (
            "a readonly parameter",
            "constructor(readonly run: () => void) {}",
        ),
    ] {
        let after = format!("export class K {{ {after} }}\n");
        let user = importing(SUB);
        let files = [broke("a.ts", RUN, &after), used("b.ts", NONE, &user)];
        for (side, _, _) in SIDES {
            let found = findings(name, &files, side);
            let ours = |f: &&Finding| f.message.contains("`override run`");
            assert_eq!(found.iter().find(ours), None, "{name}, {side:?}");
        }
    }
}

#[test]
fn a_computed_or_quoted_name_is_silent() {
    for name in ["['run']", "'run'", "[x]"] {
        let user = importing(&format!(
            "const x = 'run';\nexport class S extends K {{ override {name}(): void {{}} }}"
        ));
        assert_silent(name, &[RENAMED, used("b.ts", NONE, &user)]);
        let after = format!("const x = 'run';\nexport class K {{ {name}(): void {{}} }}\n");
        assert_home_silent(name, RUN, &after);
    }
    assert_home_silent(
        "an index signature",
        RUN,
        "export class K { [name: string]: () => void; }\n",
    );
}

#[test]
fn a_member_without_override_is_silent() {
    let user = importing("export class S extends K { run(): void {} }");
    assert_silent("no override", &[RENAMED, used("b.ts", NONE, &user)]);
    let user = importing("export class S extends K { run(): void {} override go(): void {} }");
    assert_silent("override of another", &[RENAMED, used("b.ts", NONE, &user)]);
}

#[test]
fn what_was_broken_before_the_merge_is_silent() {
    let stale = importing(SUB);
    let more = format!("{stale}{}\n", SUB.replace("class S", "class T"));
    // The breaking side left an `override` without a target.
    assert_silent("a stale override", &[RENAMED, used("b.ts", &stale, &more)]);
    assert_silent(
        "a stale override in another file",
        &[
            RENAMED,
            used("c.ts", &stale, &format!("{stale}export const z = 1;\n")),
            used("b.ts", NONE, &stale),
        ],
    );
    // The using side's override never fitted.
    for (name, member) in [
        ("private", "private run(): void {}"),
        ("static", "static run(): void {}"),
        ("a getter", "get run(): () => void { return () => {}; }"),
        ("a field", "run = (): void => {};"),
    ] {
        let class = |member: &str| format!("export class K {{ {member} go(): void {{}} }}\n");
        let after = class(&member.replace("run", "start"));
        assert_home_silent(name, &class(member), &after);
    }
}

/// The name-only check counts `run` in a class inside a function as a use, with
/// or without a base class; this check has nothing to add there.
#[test]
fn a_nested_class_of_another_base_is_not_said_to_extend_the_class() {
    for (name, body) in [
        (
            "a parameter K",
            "export function f(K: any) { return class S extends K { override run(): void {} }; }",
        ),
        (
            "a local class K",
            "export function f() { class K { run(): void {} } return class S extends K { override run(): void {} }; }",
        ),
        (
            "an inner class",
            "class J { run(): void {} }\nexport class S extends K { f() { return class extends J { override run(): void {} }; } }",
        ),
    ] {
        let user = importing(body);
        for (side, _, _) in SIDES {
            let found = findings(name, &[RENAMED, used("b.ts", NONE, &user)], side);
            let ours = |f: &&Finding| f.message.contains("`override run`");
            assert_eq!(found.iter().find(ours), None, "{name}, {side:?}");
        }
    }
}

#[test]
fn an_override_that_is_not_surely_of_the_class_is_silent() {
    for (name, body) in [
        (
            "an error turned off",
            "export class S extends K {\n// @ts-ignore\noverride run(): void {} }",
        ),
        (
            "another base class",
            "class J { run(): void {} }\nexport const k = K;\nexport class S extends J { override run(): void {} }",
        ),
        (
            "a static member",
            "export class S extends K { static override run(): void {} }",
        ),
        (
            "ambient",
            "export declare class S extends K { override run(): void; }",
        ),
    ] {
        assert_silent(name, &[RENAMED, used("b.ts", NONE, &importing(body))]);
    }
    for (name, import) in [
        ("a type import", "import type { K } from './a';"),
        ("a package", "import { K } from 'a';"),
        ("another file", "import { K } from './c';"),
        ("another name", "import { J as K } from './a';"),
    ] {
        let user = format!("{import}\n{SUB}\n");
        assert_silent(name, &[RENAMED, used("b.ts", NONE, &user)]);
    }
    let object = |member: &str| format!("export class K {{ {member}(): string {{ return ''; }} }}\n");
    let user = importing("export class S extends K { override toString(): string { return 'S'; } }");
    assert_silent(
        "a member of every object",
        &[
            broke("a.ts", &object("toString"), &object("text")),
            used("b.ts", NONE, &user),
        ],
    );
}

#[test]
fn the_merge_as_a_whole_can_leave_doubt() {
    let user = importing(SUB);
    assert_silent(
        "two homes",
        &[
            RENAMED,
            broke("a/index.ts", NONE, "export const u = 1;\n"),
            used("b.ts", NONE, &user),
        ],
    );
    assert_silent("JavaScript", &[RENAMED, used("b.js", NONE, &user)]);
    assert_silent(
        "the merge keeps the member",
        &[["a.ts", RUN, START, RUN, RUN], used("b.ts", NONE, &user)],
    );
    // A script's class is known to every other script, which may add to it.
    let script =
        |member: &str| format!("class K {{ {member}(): void {{}} }}\nclass S extends K {{}}\n");
    let (before, after) = (script("run"), script("start"));
    let own = |text: &str| text.replace("extends K {}", "extends K { override run(): void {} }");
    assert_silent(
        "a script",
        &[["a.ts", &before, &after, &own(&before), &own(&after)]],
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
    let files = [broke("a/index.ts", RUN, START), ADDED];
    for (i, (side, _, _)) in SIDES.into_iter().enumerate() {
        let run = |repo| findings_in("index", &files, side, Some(&Repo(repo)));
        assert_eq!(run("a.ts"), [], "{side:?}");
        assert_eq!(
            run("other.ts"),
            [finding("b.ts", i, "`S`")],
            "{side:?}"
        );
    }
}
