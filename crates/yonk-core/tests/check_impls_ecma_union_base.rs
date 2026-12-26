//! A TypeScript interface that extends, or a class that implements, an
//! interface which the other side turned into a union type (bead
//! yonk-1lp83.326). Git merges these clean.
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
        "yonk-impls-ecma-union-base-{}-{id}",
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

/// A file of a merge: its path, its base text, and what the side that turns
/// `K` into a union (`a`) and the other side (`b`) make of it.
struct File {
    path: &'static str,
    base: String,
    a: String,
    b: String,
}

/// A file that only the side turning `K` into a union changes.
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

/// One finding, about the use `[noun, how, user, path]` of `K`, whose message
/// names `home`.
fn assert_finds(name: &str, [noun, how, user, path]: [&str; 4], home: &str, files: &[File]) {
    for (side, found) in merge_all(name, files) {
        let [f] = found.as_slice() else {
            panic!("{name}, {side:?}: {found:?}");
        };
        // `yonk check` exits 2 for every kind but `BothEdited`.
        assert_eq!(f.kind, FindingKind::MissingField, "{name}");
        assert_eq!(f.path.as_deref(), Some(path), "{name}");
        assert_eq!((f.symbol.as_str(), f.side), ("K", Some(side)), "{name}");
        let (by, other) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = format!(
            "{by} turned interface `K`{home} into a union type, but {other} made {noun} \
             `{user}` {how} it, which TypeScript refuses in the merge"
        );
        assert_eq!(f.message, want, "{name}");
    }
}

/// [`assert_finds`] for the interface `L` in `b.ts` and `K` in `a.ts`.
fn finds_interface(name: &str, files: &[File]) {
    assert_finds(name, ["interface", "extend", "L", "b.ts"], " (a.ts)", files);
}

/// [`assert_finds`] for the class `L` in `b.ts` and `K` in `a.ts`.
fn finds_class(name: &str, files: &[File]) {
    assert_finds(name, ["class", "implement", "L", "b.ts"], " (a.ts)", files);
}

fn assert_silent(name: &str, files: &[File]) {
    for (side, found) in merge_all(name, files) {
        assert_eq!(found, [], "{name}, {side:?}");
    }
}

const K: &str = "export interface K {\n  a: number;\n}\n";
const UNION: &str = "export type K = { a: number } | { b: number };\n";
const Z: &str = "export const z = 0;\n";
const IMPORT: &str = "import { K } from './a';\n\n";
const IFACE: &str = "export interface L extends K {\n  c: number;\n}\n\n";
const CLASS: &str = "export class L implements K {\n  a = 1;\n}\n\n";

/// `a.ts`, where one side turns `K` into a union.
fn union() -> File {
    by_a("a.ts", K, UNION)
}

/// `b.ts`, to which the other side adds `import` and `new`.
fn user(import: &str, new: &str) -> File {
    by_b("b.ts", Z, &format!("{import}{new}{Z}"))
}

/// Both uses of `K` are silent when `a.ts` goes from `base` to `after`.
fn silent_alias(name: &str, base: &str, after: &str) {
    for new in [IFACE, CLASS] {
        assert_silent(name, &[by_a("a.ts", base, after), user(IMPORT, new)]);
    }
}

#[test]
fn ts_iface_to_union_extends() {
    let files = [
        by_a(
            "a.ts",
            "export interface K {\n  a: number;\n}\n",
            "export type K = { a: number } | { b: number };\n",
        ),
        by_b(
            "b.ts",
            "export const z = 0;\n",
            "import { K } from './a';\n\nexport interface L extends K {\n  c: number;\n}\n\n\
             export const z = 0;\n",
        ),
    ];
    finds_interface("ts-iface-to-union-extends", &files);
}

#[test]
fn ts_iface_to_union_implements() {
    let files = [
        by_a(
            "a.ts",
            "export interface K {\n  a: number;\n}\n",
            "export type K = { a: number } | { b: number };\n",
        ),
        by_b(
            "b.ts",
            "export const z = 0;\n",
            "import { K } from './a';\n\nexport class L implements K {\n  a = 1;\n}\n\n\
             export const z = 0;\n",
        ),
    ];
    finds_class("ts-iface-to-union-implements", &files);
}

#[test]
fn reports_every_import_of_the_interface() {
    for (import, name) in [
        ("import { K as M } from './a';\n\n", "M"),
        ("import type { K } from './a';\n\n", "K"),
        ("import { type K } from './a';\n\n", "K"),
        ("import { K, K as M } from './a';\n\n", "K, M"),
    ] {
        let heritage = |keyword: &str| (format!("{keyword} K"), format!("{keyword} {name}"));
        let (from, to) = heritage("extends");
        finds_interface(import, &[union(), user(import, &IFACE.replace(&from, &to))]);
        let (from, to) = heritage("implements");
        finds_class(import, &[union(), user(import, &CLASS.replace(&from, &to))]);
    }

    let base = K.replace("export interface", "export default interface");
    let after = UNION.replace("export ", "") + "export default K;\n";
    let import = "import K from './a';\n\n";
    let files = [by_a("a.ts", &base, &after), user(import, CLASS)];
    finds_class("default export", &files);

    let local = |text: &str| text.replace("export ", "") + "export { K };\n";
    let files = [by_a("a.ts", &local(K), &local(UNION)), user(IMPORT, CLASS)];
    finds_class("export list", &files);
}

#[test]
fn reports_other_files_and_classes() {
    let tsx = by_b("b.tsx", Z, &format!("{IMPORT}{CLASS}{Z}"));
    let what = ["class", "implement", "L", "b.tsx"];
    assert_finds("tsx", what, " (a.ts)", &[union(), tsx]);

    let gap = "\nexport const x = 1;\nexport const y = 2;\n\n";
    let one = File {
        path: "a.ts",
        base: format!("{K}{gap}{Z}"),
        a: format!("{UNION}{gap}{Z}"),
        b: format!("{K}{gap}{IFACE}{Z}"),
    };
    let what = ["interface", "extend", "L", "a.ts"];
    assert_finds("one file", what, "", &[one]);

    let new = CLASS.replace("class", "abstract class");
    finds_class("abstract class", &[union(), user(IMPORT, &new)]);

    let before = CLASS.replace(" implements K", "");
    let gains = by_b(
        "b.ts",
        &format!("{before}{Z}"),
        &format!("{IMPORT}{CLASS}{Z}"),
    );
    finds_class("an existing class", &[union(), gains]);

    let i = "export interface I {\n  a: number;\n}\n\n";
    let new = format!("{i}{}", CLASS.replace("implements K", "implements I, K"));
    finds_class("one of two", &[union(), user(IMPORT, &new)]);
}

#[test]
fn reports_every_way_to_write_the_union() {
    for union in [
        "export type K = ({ a: number } | { b: number });\n",
        "export type K = { a: number } | ({ b: number });\n",
        "export type K =\n  | { a: number }\n  | { b: number };\n",
        "export type K = { a: number } | { b: number } | { c: number };\n",
        "export type K = { a: number } | /* or */ { b: number };\n",
    ] {
        finds_interface(union, &[by_a("a.ts", K, union), user(IMPORT, IFACE)]);
        finds_class(union, &[by_a("a.ts", K, union), user(IMPORT, CLASS)]);
    }
}

#[test]
fn silent_for_other_aliases() {
    for alias in [
        "export type K = { a: number };\n",
        "export type K = { a: number | string };\n",
        "export type K = | { a: number };\n",
        "export type K = { a: number } & { b: number | string };\n",
        "export type K = { a: number } | ({ b: number } & { c: number });\n",
        "import { X } from './x';\nexport type K = X;\n// |\n",
        "import { X } from './x';\nexport type K = X | { a: number };\n",
        "export type K<T = {}> = { a: T } | { b: T };\n",
        "export type K = 'a' | 'b';\n",
        "export type K = { a: number } | { a: number };\n",
        "export type K = { a: number } | {a: number;};\n",
        "export type K = { a: number } | {};\n",
        "type J = { a: number } | { b: number };\nexport type K = J;\n",
    ] {
        silent_alias(alias, K, alias);
    }
}

#[test]
fn silent_when_the_interface_is_more_than_one() {
    let class = "export class K {\n  a = 1;\n}\n";
    silent_alias(
        "also a class",
        &format!("{K}{class}"),
        &format!("{UNION}{class}"),
    );
    let second = "export interface K {\n  d: number;\n}\n";
    silent_alias("twice", &format!("{K}{second}"), UNION);
    silent_alias("one left", &format!("{K}{second}"), &format!("{UNION}{second}"));

    let gap = "export const x = 1;\nexport const y = 2;\n";
    for new in [IFACE, CLASS] {
        let added = File {
            path: "a.ts",
            base: format!("{K}{gap}"),
            a: format!("{UNION}{gap}"),
            b: format!("{K}{gap}{second}"),
        };
        assert_silent("a second one added", &[added, user(IMPORT, new)]);

        let module = "declare module \"./a\" {\n  interface K {\n    d: number;\n  }\n}\n\n";
        let new = format!("{module}{new}");
        assert_silent("declare module", &[union(), user(IMPORT, &new)]);
    }
}

#[test]
fn silent_when_the_merge_did_not_break_it() {
    let c = || by_b("c.ts", Z, "export const z = 1;\nexport class C extends Object {}\n");
    for new in [IFACE, CLASS] {
        let broken = format!("{IMPORT}{new}{Z}");
        let files = [union(), by_a("b.ts", Z, &broken), c()];
        assert_silent("one side did both", &files);

        let edited = format!("{broken}export const y = 1;\n");
        let files = [union(), by_b("b.ts", &broken, &edited)];
        assert_silent("the use is old", &files);

        let renamed = broken.replace(" L ", " T ");
        let files = [union(), by_b("b.ts", &renamed, &broken)];
        assert_silent("the use is old, and renamed", &files);

        // The `a` side turns another interface into a union, so the check runs.
        let other = "export interface J {\n  a: number;\n}\n";
        let old = format!("{UNION}{other}");
        let after = format!("{UNION}{}", UNION.replace("K", "J"));
        let files = [by_a("a.ts", &old, &after), user(IMPORT, new)];
        assert_silent("a union in base", &files);

        let both = File {
            path: "a.ts",
            base: K.to_string(),
            a: UNION.to_string(),
            b: UNION.to_string(),
        };
        assert_silent("both sides made the union", &[both, by_a("c.ts", Z, "export const z = 1;\n"), user(IMPORT, new)]);

        let own = new.replace(" L ", " L<K> ");
        assert_silent("a type parameter", &[union(), user("", &own)]);
        assert_silent("a type parameter K", &[union(), user(IMPORT, &own)]);
    }
}

#[test]
fn silent_when_in_doubt() {
    for new in [IFACE, CLASS] {
        for import in [
            "import { K } from 'a';\n\n",
            "import { K } from './p';\n\n",
            "import { J as K } from './a';\n\n",
            "import { K } from './a';\nimport { K } from './a';\n\n",
            "",
        ] {
            assert_silent(import, &[union(), user(import, new)]);
        }

        let space = new.replace("s K", "s ns.K");
        let import = "import * as ns from './a';\n\n";
        assert_silent("ns.K", &[union(), user(import, &space)]);

        for comment in ["@ts-ignore", "@ts-expect-error"] {
            let new = format!("// {comment}\n{new}");
            assert_silent(comment, &[union(), user(IMPORT, &new)]);
        }
        let import = format!("// @ts-nocheck\n{IMPORT}");
        assert_silent("@ts-nocheck", &[union(), user(&import, new)]);

        let declared = new.replace("export ", "export declare ").replace("a = 1", "a: number");
        assert_silent("declare", &[union(), user(IMPORT, &declared)]);

        for barrel in [
            "export * from './a';\n",
            "export { K } from './a';\n",
            "import { K } from './a';\nexport { K };\n",
        ] {
            // A class, so that the file is read.
            let text = format!("{barrel}export class Other {{}}\n");
            let changed = format!("{text}export const c = 1;\n");
            let files = [
                union(),
                by_a("barrel.ts", &text, &changed),
                user("import { K } from './barrel';\n\n", new),
            ];
            assert_silent(barrel, &files);
        }

        // An unknown base may already be the interface.
        let i = "import { I } from 'i';\n";
        let before = format!("{i}{}{Z}", new.replace("s K", "s I"));
        let after = format!("{i}{IMPORT}{}{Z}", new.replace("s K", "s I, K"));
        let files = [union(), by_b("b.ts", &before, &after)];
        assert_silent("an unknown base before", &files);
    }
    let text = format!("{IMPORT}{IFACE}export declare const z: number;\n");
    let files = [
        union(),
        by_b("b.d.ts", "export declare const z: number;\n", &text),
    ];
    assert_silent("a .d.ts file", &files);
}

/// A file that does not parse may still add to the interface.
#[test]
fn silent_when_an_unparseable_file_may_declare_the_interface() {
    let new = format!("{IMPORT}{CLASS}{Z}");
    let broken = "export const = ;\n";
    let module = format!("declare module './a' {{ interface K {{ d: number }} }}\n{broken}");
    for (text, want) in [(broken, 1), (module.as_str(), 0)] {
        let same = |path, text| FileVersions {
            path,
            base: text,
            ours: text,
            theirs: text,
            merged: text,
        };
        let versions = [
            FileVersions {
                ours: UNION,
                merged: UNION,
                ..same("a.ts", K)
            },
            FileVersions {
                theirs: &new,
                merged: &new,
                ..same("b.ts", Z)
            },
            same("c.ts", text),
        ];
        let found = check_merge(&versions);
        assert_eq!(found.len(), want, "{text}: {found:?}");
    }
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

/// `./a` is `a.ts` before `a/index.ts`.
#[test]
fn an_unchanged_file_wins_over_the_index() {
    let new = format!("{IMPORT}{CLASS}{Z}");
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let versions =
            [("a/index.ts", K, UNION, true), ("b.ts", Z, &new, false)].map(|(path, base, after, turns)| {
                let ours = turns == (side == MergeSide::Ours);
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
