//! A TypeScript class that extends an abstract class through a namespace
//! import (`extends m.K`) and lacks the abstract member the other side adds to
//! it (bead yonk-1lp83.268). Git merges these clean.
use std::cell::Cell;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::{parse::parse_entities, Language};

/// Git's line merge of the three texts, which must be clean.
fn git_merge(name: &str, base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "yonk-impls-ecma-namespace-base-{}-{id}",
        std::process::id()
    ));
    std::fs::create_dir(&dir).unwrap();
    for (file, text) in [("base", base), ("ours", ours), ("theirs", theirs)] {
        std::fs::write(dir.join(file), text).unwrap();
    }
    let output = Command::new("git")
        .current_dir(&dir)
        .args(["merge-file", "-p", "ours", "base", "theirs"])
        .output()
        .unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    assert!(output.status.success(), "{name}: git conflicts: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

/// A file of a merge: its path, its base text, and what the side that adds
/// the abstract method (`a`) and the other side (`b`) make of it.
struct File {
    path: &'static str,
    base: String,
    a: String,
    b: String,
}

/// A file that only the side adding the abstract method changes.
fn by_a(path: &'static str, base: &str, a: &str) -> File {
    let [base, a] = [base, a].map(str::to_string);
    let b = base.clone();
    File { path, base, a, b }
}

/// A file that only the other side changes.
fn by_b(path: &'static str, base: &str, b: &str) -> File {
    let [base, b] = [base, b].map(str::to_string);
    let a = base.clone();
    File { path, base, a, b }
}

/// The findings of [`check_merge`] on git's merge of the files, with the side
/// that made the `a` changes, in both side orders. Every text has to parse.
fn merge_all(name: &str, files: &[File]) -> [(MergeSide, Vec<Finding>); 2] {
    [MergeSide::Ours, MergeSide::Theirs].map(|side| {
        let texts: Vec<_> = files
            .iter()
            .map(|f| {
                let (ours, theirs) = match side {
                    MergeSide::Ours => (&f.a, &f.b),
                    MergeSide::Theirs => (&f.b, &f.a),
                };
                let merged = git_merge(name, &f.base, ours, theirs);
                for src in [&f.base, ours, theirs, &merged] {
                    let lang = match f.path.ends_with(".tsx") {
                        true => Language::Tsx,
                        false => Language::TypeScript,
                    };
                    let parsed = parse_entities(lang, src);
                    assert!(parsed.is_ok(), "{name}: {parsed:?}\n{src}");
                }
                (ours, theirs, merged)
            })
            .collect();
        let versions: Vec<_> = files
            .iter()
            .zip(&texts)
            .map(|(f, (ours, theirs, merged))| FileVersions {
                path: f.path,
                base: &f.base,
                ours,
                theirs,
                merged,
            })
            .collect();
        (side, check_merge(&versions))
    })
}

/// One finding, about `class` in the file `path` and the abstract class
/// `base`, whose message names `what` ("member `run`") and `home`.
fn assert_finds(
    name: &str,
    [class, path]: [&str; 2],
    what: &str,
    base: &str,
    home: &str,
    files: &[File],
) {
    for (side, found) in merge_all(name, files) {
        let [f] = found.as_slice() else {
            panic!("{name}, {side:?}: {found:?}");
        };
        // `yonk check` exits 2 for every kind but `BothEdited`.
        assert_eq!(f.kind, FindingKind::MissingField, "{name}");
        assert_eq!(f.path.as_deref(), Some(path), "{name}");
        assert_eq!((f.symbol.as_str(), f.side), (base, Some(side)), "{name}");
        let by = match side {
            MergeSide::Ours => "ours",
            MergeSide::Theirs => "theirs",
        };
        let it = if what.starts_with("members") {
            "them"
        } else {
            "it"
        };
        let want = format!(
            "{by} added abstract {what} to `{base}`{home}, but class `{class}`, which extends \
             it, lacks {it} in the merge"
        );
        assert_eq!(f.message, want, "{name}");
    }
}

/// [`assert_finds`] for `S` in `b.ts` that lacks `b` of `K` in `a.ts`.
fn assert_finds_s(name: &str, files: &[File]) {
    assert_finds(name, ["S", "b.ts"], "member `b`", "K", " (a.ts)", files);
}

fn assert_silent(name: &str, files: &[File]) {
    for (side, found) in merge_all(name, files) {
        assert_eq!(found, [], "{name}, {side:?}");
    }
}

const K: &str = "export abstract class K {\n  abstract a(): number;\n}\n";
const A: &str = "  abstract a(): number;\n";
const B: &str = "  abstract b(): number;\n";
const USER: &str = "export function z(): number {\n  return 0;\n}\n";
const IMPORT: &str = "import * as m from \"./a\";\n";
const S: &str = "export class S extends m.K {\n  a() {\n    return 1;\n  }\n}\n";

/// `text` with the abstract member `b` after `a`.
fn with_b(text: &str) -> String {
    assert!(text.contains(A), "{text}");
    text.replacen(A, &format!("{A}{B}"), 1)
}

/// `a.ts` with `text`, to which one side adds the abstract member `b`.
fn adds_b(text: &str) -> File {
    by_a("a.ts", text, &with_b(text))
}

/// `b.ts`, to which the other side adds `import` at the top and `new` at the
/// end.
fn user(import: &str, new: &str) -> File {
    by_b("b.ts", USER, &format!("{import}{USER}{new}"))
}

#[test]
fn ts_abstract_member_ns() {
    let files = [
        by_a(
            "a.ts",
            "export abstract class K {\n  abstract a(): number;\n}\n",
            "export abstract class K {\n  abstract a(): number;\n  abstract b(): number;\n}\n",
        ),
        by_b(
            "b.ts",
            "export function z(): number {\n  return 0;\n}\n",
            "import * as m from \"./a\";\nexport function z(): number {\n  return 0;\n}\n\
             export class S extends m.K {\n  a() {\n    return 1;\n  }\n}\n",
        ),
    ];
    assert_finds_s("ts-abstract-member-ns", &files);
}

#[test]
fn reports_every_way_to_name_the_class() {
    let generic = K.replace("class K", "class K<T>");
    let new = S.replace("m.K", "m.K<string>");
    assert_finds_s("m.K<string>", &[adds_b(&generic), user(IMPORT, &new)]);

    let default = K.replace("export", "export default");
    let new = S.replace("m.K", "m.default");
    assert_finds_s("m.default", &[adds_b(&default), user(IMPORT, &new)]);

    let import = "import d, * as m from \"./a\";\n";
    let both = format!("{K}export default 1;\n");
    assert_finds_s("import d, * as m", &[adds_b(&both), user(import, S)]);

    let renamed = K.replace("export abstract class K", "abstract class L");
    let renamed = format!("{renamed}export {{ L as K }};\n");
    let files = [adds_b(&renamed), user(IMPORT, S)];
    let s = ["S", "b.ts"];
    assert_finds("L as K", s, "member `b`", "L", " (a.ts)", &files);

    let tsx = by_b("b.tsx", USER, &format!("{IMPORT}{USER}{S}"));
    let files = [adds_b(K), tsx];
    let s = ["S", "b.tsx"];
    assert_finds("tsx", s, "member `b`", "K", " (a.ts)", &files);
}

#[test]
fn reports_through_a_new_class_between() {
    let new = format!(
        "abstract class T extends m.K {{}}\n{}",
        S.replace("m.K", "T")
    );
    assert_finds_s("abstract between", &[adds_b(K), user(IMPORT, &new)]);
}

/// The members of a class that extends `m.K` are known for an interface, too.
#[test]
fn reports_a_member_of_an_interface() {
    let i = "export interface I {\n  c: number;\n}\n";
    let k = "export abstract class K {\n  c = 1;\n}\n";
    let import = format!("{IMPORT}import {{ I }} from \"./i\";\n");
    let new = "export class S extends m.K implements I {}\n";
    let after = i.replace("  c", "  b: number;\n  c");
    let after_k = k.replace("  c", "  b = 1;\n  c");
    for (name, k_file, want) in [
        ("lacks b", by_a("a.ts", k, &k.replace('1', "2")), 1),
        ("K has b", by_a("a.ts", k, &after_k), 0),
    ] {
        let files = [k_file, by_a("i.ts", i, &after), user(&import, new)];
        for (side, found) in merge_all(name, &files) {
            assert_eq!(found.len(), want, "{name}, {side:?}: {found:?}");
            assert!(found.iter().all(|f| f.symbol == "I"), "{name}: {found:?}");
        }
    }
}

#[test]
fn silent_when_the_class_is_fine() {
    let has_b = "  b() {\n    return 2;\n  }\n";
    for (name, new) in [
        ("S is abstract", S.replace("class", "abstract class")),
        ("S has b", S.replace("  a()", &format!("{has_b}  a()"))),
        (
            "a base between has b",
            format!(
                "abstract class T extends m.K {{\n{has_b}}}\n{}",
                S.replace("m.K", "T")
            ),
        ),
        (
            "S is merged with an interface",
            format!("{S}export interface S {{\n  b(): number;\n}}\n"),
        ),
    ] {
        assert_silent(name, &[adds_b(K), user(IMPORT, &new)]);
    }
}

#[test]
fn silent_when_the_namespace_is_unknown() {
    let twice = format!("{IMPORT}{IMPORT}");
    for (name, import, base) in [
        ("a package", "import * as m from \"a\";\n", "m.K"),
        (
            "a file outside the merge",
            "import * as m from \"./p\";\n",
            "m.K",
        ),
        ("a type import", "import type * as m from \"./a\";\n", "m.K"),
        ("require", "import m = require(\"./a\");\n", "m.K"),
        ("imported twice", &twice, "m.K"),
        ("a named import", "import { m } from \"./a\";\n", "m.K"),
        ("a default import", "import m from \"./a\";\n", "m.K"),
        ("no import", "", "m.K"),
        ("the namespace itself", IMPORT, "m"),
        ("another export", IMPORT, "m.L"),
        ("a longer path", IMPORT, "m.n.K"),
        ("a subscript", IMPORT, "m[\"K\"]"),
        ("a mixin", IMPORT, "mixin(m.K)"),
        ("parentheses", IMPORT, "(m).K"),
    ] {
        let new = S.replace("m.K", base);
        assert_silent(name, &[adds_b(K), user(import, &new)]);
    }
    let hidden = K.replace("export ", "");
    let hidden = format!("{hidden}export const x = 1;\n");
    assert_silent("K is not exported", &[adds_b(&hidden), user(IMPORT, S)]);
}

#[test]
fn silent_for_a_barrel() {
    let import = "import * as m from \"./barrel\";\n";
    for barrel in [
        "export * from \"./a\";\n",
        "export { K } from \"./a\";\n",
        "import { K } from \"./a\";\nexport { K };\n",
    ] {
        // A class, so that the file is read.
        let text = format!("{barrel}export class Other {{}}\n");
        let changed = format!("{text}export const c = 1;\n");
        let files = [
            adds_b(K),
            by_a("barrel.ts", &text, &changed),
            user(import, S),
        ];
        assert_silent(barrel, &files);
    }
}

#[test]
fn silent_when_the_namespace_is_shadowed() {
    let inner = S.replace("export ", "");
    for (name, new) in [
        ("a class m", format!("class m {{}}\n{S}")),
        (
            "a parameter m",
            format!("export function f(m: any) {{\n{inner}return S;\n}}\n"),
        ),
        (
            "m in a namespace",
            format!("namespace N {{\nconst m: any = 1;\n{S}}}\n"),
        ),
    ] {
        assert_silent(name, &[adds_b(K), user(IMPORT, &new)]);
    }
}

#[test]
fn silent_for_other_kinds_of_class() {
    for new in [
        "export declare class S extends m.K {}\n",
        "declare class S extends m.K {}\n",
        "export const S = class extends m.K {};\n",
        "export const S = class T extends m.K {};\n",
    ] {
        assert_silent(new, &[adds_b(K), user(IMPORT, new)]);
    }
}

#[test]
fn silent_when_the_merge_did_not_break_it() {
    let broken = format!("{IMPORT}{USER}{S}");
    let edited = format!("{broken}export const c = 2;\n");
    let files = [
        adds_b(K),
        by_a("b.ts", USER, &broken),
        by_b("c.ts", "export const c = 1;\n", "export const c = 2;\n"),
    ];
    assert_silent("one side did both", &files);

    // The `a` side also adds an abstract member elsewhere, so the check runs.
    let old = with_b(K);
    let more = format!("{old}export abstract class L {{\n  abstract c(): void;\n}}\n");
    let files = [by_a("a.ts", &old, &more), by_b("b.ts", &broken, &edited)];
    assert_silent("broken in base", &files);
    let files = [by_a("a.ts", &old, &more), user(IMPORT, S)];
    assert_silent("broken by the side that adds S", &files);

    let files = [adds_b(K), by_b("b.ts", &broken, &edited)];
    assert_silent("broken by the side that adds b", &files);
    let renamed = broken.replace("class S", "class T");
    let files = [adds_b(K), by_b("b.ts", &broken, &renamed)];
    assert_silent("broken by that side, and renamed", &files);

    let both = File {
        path: "a.ts",
        base: K.to_string(),
        a: format!("{}export const c = 2;\n", with_b(K)),
        b: with_b(K),
    };
    assert_silent("both sides added b", &[both, user(IMPORT, S)]);
}

/// The merge's tree beyond its own files, counting the reads.
struct Repo<'a> {
    files: &'a [(&'a str, &'a str)],
    reads: Cell<usize>,
}

impl RepoFiles for Repo<'_> {
    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        self.reads.set(self.reads.get() + 1);
        let text = |p: &String| self.files.iter().find(|(path, _)| path == p);
        paths
            .iter()
            .map(|p| text(p).map(|(_, text)| text.to_string()))
            .collect()
    }
}

/// `./a` is `a.ts` before `a/index.ts`, also for a namespace import.
#[test]
fn an_unchanged_file_wins_over_the_index() {
    let (after, new) = (with_b(K), format!("{IMPORT}{USER}{S}"));
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let versions = [
            ("a/index.ts", K, &after, true),
            ("b.ts", USER, &new, false),
        ]
        .map(|(path, base, after, adds)| {
            let ours = adds == (side == MergeSide::Ours);
            FileVersions {
                path,
                base,
                ours: if ours { after } else { base },
                theirs: if ours { base } else { after },
                merged: after,
            }
        });
        for (files, want) in [(&[][..], 1), (&[("a.ts", K)][..], 0)] {
            let repo = Repo {
                files,
                reads: Cell::new(0),
            };
            let found = check_merge_in(&versions, &repo);
            assert_eq!(found.len(), want, "{side:?}: {found:?}");
            assert_eq!(repo.reads.get(), 1, "{side:?}");
        }
    }
}
