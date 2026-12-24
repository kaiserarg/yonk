//! Bead yonk-99f0u: one side removes a key from a TypeScript or JavaScript
//! constant object, the other adds a use of `K.key`. Git merges both cleanly
//! and the result is broken. Every case checks git's own merged text, with
//! the removal on either side.

use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::merge::{merge_files_report, MergeOptions, MergeOutcome};
use yonk_core::Language;

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// Keeps the two sides' hunks apart.
const PADS: &str = "
function pad1() {
  one();
  two();
}

function pad2() {
  three();
}
";

const AB: &str = "export const K = {\n  a: 1,\n  b: 2,\n};\n";
const A: &str = "export const K = {\n  a: 1,\n};\n";
const USE: &str = "export function h() {\n  return K.b;\n}";

/// `git merge-file -p`, which must merge cleanly.
fn git_merge(base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "yonk-keys-ecma-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&dir).unwrap();
    for (name, text) in [("base", base), ("ours", ours), ("theirs", theirs)] {
        fs::write(dir.join(name), text).unwrap();
    }
    let output = Command::new("git")
        .current_dir(&dir)
        .args(["merge-file", "-p", "ours", "base", "theirs"])
        .output()
        .unwrap();
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!(output.status.code(), Some(0), "git conflicts:\n{base}");
    String::from_utf8(output.stdout).unwrap()
}

/// One file: base, the removing side and the using side.
struct File {
    path: &'static str,
    base: String,
    removing: String,
    using: String,
}

/// The file with the object: `before` becomes `after` on one side, the other
/// appends `added`.
fn object(path: &'static str, before: &str, after: &str, added: &str) -> File {
    let tail = if added.is_empty() {
        String::new()
    } else {
        format!("\n{added}\n")
    };
    File {
        path,
        base: format!("{before}{PADS}"),
        removing: format!("{after}{PADS}"),
        using: format!("{before}{PADS}{tail}"),
    }
}

/// A file that starts with `head`, to which only the using side adds `added`.
fn user(path: &'static str, head: &str, added: &str) -> File {
    object(path, head, head, added)
}

impl File {
    /// ours, theirs and git's merge, with `side` the removing one.
    fn sides(&self, side: MergeSide) -> (&str, &str, String) {
        let (ours, theirs) = match side {
            MergeSide::Ours => (&self.removing, &self.using),
            MergeSide::Theirs => (&self.using, &self.removing),
        };
        (ours, theirs, git_merge(&self.base, ours, theirs))
    }
}

fn check_files(files: &[File], side: MergeSide) -> Vec<Finding> {
    let sides: Vec<_> = files.iter().map(|f| f.sides(side)).collect();
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(&sides)
        .map(|(f, (ours, theirs, merged))| FileVersions {
            path: f.path,
            base: &f.base,
            ours,
            theirs,
            merged,
        })
        .collect();
    check_merge(&versions)
}

/// Exactly one finding, for key `b` in the file at `path`, in both orders.
fn assert_broken(what: &str, files: &[File], path: &str) {
    for side in SIDES {
        let found = check_files(files, side);
        assert_eq!(found.len(), 1, "{what} ({side:?}): {found:?}");
        let f = &found[0];
        assert_eq!(f.kind, FindingKind::BrokenReference, "{what}");
        assert_eq!(f.symbol, "b", "{what}");
        assert_eq!(f.side, Some(side), "{what}");
        assert_eq!(f.path.as_deref(), Some(path), "{what}");
        assert!(f.message.contains("`K.b`"), "{what}: {}", f.message);
    }
}

fn assert_silent(what: &str, files: &[File]) {
    for side in SIDES {
        let found = check_files(files, side);
        assert!(found.is_empty(), "{what} ({side:?}): {found:?}");
    }
}

#[test]
fn the_beads_case_is_reported_once_and_stays_clean() {
    let f = object("x.ts", AB, A, USE);
    for side in SIDES {
        let (ours, theirs, merged) = f.sides(side);
        let found = check(Language::TypeScript, &f.base, ours, theirs, &merged);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].kind, FindingKind::BrokenReference);
        assert_eq!((found[0].symbol.as_str(), found[0].side), ("b", Some(side)));

        // The finding never makes the merge worse than git's.
        let report = merge_files_report(
            Path::new("x.ts"),
            &f.base,
            ours,
            theirs,
            &MergeOptions::default(),
        )
        .unwrap();
        match report.outcome {
            MergeOutcome::Clean(text) => assert_eq!(text, merged),
            other => panic!("{side:?}: {other:?}"),
        }
    }
}

#[test]
fn a_removed_key_the_other_side_uses_is_reported() {
    let wrap = |open: &str, close: &str| {
        (
            format!("const K = {open}{{\n  a: 1,\n  b: 2,\n}}{close};\n"),
            format!("const K = {open}{{\n  a: 1,\n}}{close};\n"),
        )
    };
    let cases = [
        ("x.ts", wrap("", ""), USE),
        ("x.ts", wrap("", ""), "one(K['b']);"),
        ("x.ts", wrap("", ""), "one((K)!.b);"),
        ("x.ts", wrap("", ""), "one(K.b.c, x ?? K.a);"),
        ("x.ts", wrap("", ""), "one(Object.keys(K), K.b);"),
        ("x.ts", wrap("", ""), "export { K };\none(K.b);"),
        ("x.ts", wrap("", " as const"), USE),
        ("x.ts", wrap("", " satisfies T"), USE),
        ("x.ts", wrap("", " as const satisfies T"), USE),
        ("x.ts", wrap("Object.freeze(", ")"), USE),
        ("x.ts", wrap("Object.freeze(", " as const)"), USE),
        ("x.ts", wrap("", ""), "export type B = typeof K.b;"),
        ("x.tsx", wrap("", ""), "const e = <p>{K.b}</p>;"),
        ("x.tsx", wrap("", ""), "const e = <K.b>x</K.b>;"),
        ("x.js", wrap("", ""), USE),
        ("x.js", wrap("Object.freeze(", ")"), USE),
    ];
    for (path, (before, after), added) in cases {
        let what = format!("{path}: {before}{added}");
        assert_broken(&what, &[object(path, &before, &after, added)], path);
    }
}

#[test]
fn every_way_to_write_a_key_is_read() {
    for (with, rest) in [
        ("  'b': 2,\n", "  a: 1,\n"),
        ("  b() {},\n", "  /* note */\n  a: 1,\n"),
        ("  b,\n", "  a,\n"),
        ("  b: () => 1,\n", "  'a-b': 1,\n"),
    ] {
        let before = format!("const K = {{\n{rest}{with}}};\n");
        let after = format!("const K = {{\n{rest}}};\n");
        assert_broken(&before, &[object("x.ts", &before, &after, USE)], "x.ts");
    }
}

#[test]
fn a_use_in_an_importing_file_is_reported_there() {
    for (home, importer, import, added) in [
        ("src/k.ts", "src/u.ts", "import { K } from './k';", USE),
        (
            "src/k.ts",
            "src/u.ts",
            "import { K as L } from './k';",
            "one(L.b);",
        ),
        ("src/k.ts", "src/u.ts", "import { K } from './k.js';", USE),
        ("dir/index.ts", "u.ts", "import { K } from './dir';", USE),
        ("k.ts", "a/b/u.tsx", "import { K } from '../../k';", USE),
        ("k.js", "u.js", "import { K } from './k.js';", USE),
        (
            "k.ts",
            "u.ts",
            "import type { K } from './k';",
            "type B = typeof K.b;",
        ),
    ] {
        let files = [
            object(home, AB, A, ""),
            user(importer, &format!("{import}\n"), added),
        ];
        assert_broken(import, &files, importer);
    }
    // Exported by a clause instead of on the declaration.
    let (before, after) = (AB.replace("export ", ""), A.replace("export ", ""));
    let files = [
        object(
            "k.ts",
            &format!("export {{ K }};\n{before}"),
            &format!("export {{ K }};\n{after}"),
            "",
        ),
        user("u.ts", "import { K } from './k';\n", USE),
    ];
    assert_broken("export clause", &files, "u.ts");
}

#[test]
fn a_use_that_is_not_of_the_lost_key_is_silent() {
    for added in [
        "one(other.b);",
        "one(K.a);",
        "one(K?.b);",
        "one(K?.['b']);",
        "one(K.b ?? 0);",
        "one((K.b as number) || 0);",
        "one(K.b?.c);",
        "K.b?.();",
        "one(typeof K.b === 'undefined');",
        // Shadowed.
        "function h(K) {\n  return K.b;\n}",
        "const h = K => K.b;",
        "function h() {\n  const K = two();\n  return K.b;\n}",
        "function h() {\n  const { K } = two();\n  return K.b;\n}",
        "function h() {\n  const { z: K } = two();\n  return K.b;\n}",
        "function h() {\n  class K {\n    static b = 1;\n  }\n  return K.b;\n}",
        "try {\n  two();\n} catch (K) {\n  one(K.b);\n}",
        // Written to, or out of sight.
        "K.b = 1;\none(K.b);",
        "(K.b as any) = 1;\none(K.b);",
        "[K.b] = two();\none(K.b);",
        "({ x: K.b } = two());\none(K.b);",
        "for (K.b of two()) one(K.b);",
        "K.b++;\none(K.b);",
        "delete K.b;\none(K.b);",
        "K[two()] = 1;\none(K.b);",
        "Object.assign(K, two());\none(K.b);",
        "const L = K;\none(K.b);",
        "one({ K }, K.b);",
        "if ('b' in K) one(K.b);",
        "export { K as Z };\none(K.b);",
    ] {
        assert_silent(added, &[object("x.ts", AB, A, added)]);
    }
}

#[test]
fn an_object_whose_keys_are_not_certain_is_silent() {
    let b = "  b: 2,\n";
    for (before, after) in [
        // The key moved into a spread.
        (AB.to_string(), AB.replace(b, "  ...rest,\n")),
        (AB.to_string(), AB.replace(b, "  [two()]: 2,\n")),
        (AB.replace("const", "let"), A.replace("const", "let")),
        (
            AB.replace("K =", "K: Record<string, number> ="),
            A.replace("K =", "K: Record<string, number> ="),
        ),
        (
            AB.replace("};", "} as Record<string, number>;"),
            A.replace("};", "} as Record<string, number>;"),
        ),
        (AB.replace("a: 1", "...rest"), A.replace("a: 1", "...rest")),
        (AB.replace("a: 1", "1: 1"), A.replace("a: 1", "1: 1")),
        (
            AB.replace("a: 1", "a() { this.b = 3; }"),
            A.replace("a: 1", "a() { this.b = 3; }"),
        ),
        // Still there.
        (
            AB.to_string(),
            "export const K = {\n  b: 2,\n  a: 1,\n};\n".into(),
        ),
        (AB.to_string(), AB.replace(b, "  b: 3,\n")),
        (AB.to_string(), AB.replace(b, "  'b': 2,\n")),
    ] {
        let what = format!("{before}{after}");
        assert_silent(&what, &[object("x.ts", &before, &after, USE)]);
    }
    let with = AB.replace("b: 2", "toString: two");
    assert_silent("toString", &[object("x.ts", &with, A, "one(K.toString);")]);
}

#[test]
fn a_problem_the_merge_did_not_cause_is_silent() {
    // Base already lacks the key and uses it.
    let broken = format!("{A}one(K.b);\n");
    let after = broken.replace("a: 1", "a: 3");
    assert_silent("base", &[object("x.ts", &broken, &after, USE)]);
    // The removing side still uses the key itself.
    let before = format!("{AB}one(K.b);\n");
    let after = format!("{A}one(K.b);\n");
    assert_silent("removing side", &[object("x.ts", &before, &after, USE)]);
    // The same, in another file.
    let import = "import { K } from './k';\n";
    let files = [
        object("k.ts", AB, A, USE),
        user("u.ts", &format!("{import}one(K.b);\n"), "two();"),
    ];
    assert_silent("removing side, importer", &files);
}

#[test]
fn another_module_or_an_importer_that_writes_is_silent() {
    for (head, added) in [
        ("import { K } from './other';", USE),
        ("import { K } from 'k';", USE),
        ("import { K } from '../../k';", USE),
        ("import { J as K } from './k';", USE),
        (
            "import { K } from './k';",
            "Object.assign(K, two());\none(K.b);",
        ),
        ("import { K as L } from './k';", "L.b = 1;\none(L.b);"),
        ("import { K } from './k';", "function h(K) {}\none(K.b);"),
    ] {
        let files = [
            object("k.ts", AB, A, ""),
            user("u.ts", &format!("{head}\n"), added),
        ];
        assert_silent(&format!("{head} {added}"), &files);
    }
    // The object is not exported, so the import is of something else.
    let files = [
        object(
            "k.ts",
            &AB.replace("export ", ""),
            &A.replace("export ", ""),
            "",
        ),
        user("u.ts", "import { K } from './k';\n", USE),
    ];
    assert_silent("not exported", &files);
}

#[test]
fn a_write_in_any_file_silences_the_declaring_file() {
    for (head, added) in [
        ("import { K } from './k';", "Object.assign(K, two());"),
        // Through a barrel file.
        ("import { K } from './barrel';", "K.b = 1;"),
        ("import * as m from './k';", "m.K.b = 1;"),
        ("import * as m from './k';", "Object.assign(m.K, two());"),
        ("const { K } = require('./k');", "K.b = 1;"),
        ("const { K: L } = require('./k');", "L.b = 1;"),
        ("export { K as Z } from './k';", "two();"),
    ] {
        let files = [
            object("k.ts", AB, A, USE),
            user("u.ts", &format!("{head}\n"), added),
        ];
        assert_silent(&format!("{head} {added}"), &files);
    }
    // One that only reads does not.
    let files = [
        object("k.ts", AB, A, USE),
        user("u.ts", "import * as m from './k';\n", "one(m.K.a);"),
    ];
    assert_broken("reading importer", &files, "k.ts");
}

#[test]
fn a_file_that_cannot_be_read_silences_the_key() {
    let f = object("x.ts", AB, A, USE);
    for side in SIDES {
        let (ours, theirs, merged) = f.sides(side);
        // Conflict markers in the file itself.
        let marked = format!("{merged}<<<<<<< ours\none();\n=======\ntwo();\n>>>>>>> theirs\n");
        let found = check(Language::TypeScript, &f.base, ours, theirs, &marked);
        assert!(found.is_empty(), "{found:?}");
        // An unreadable file that may give the object its key.
        for (text, count) in [("K.b = 1", 0), ("K.c = 1", 1)] {
            let found = check_merge(&[
                FileVersions {
                    path: "x.ts",
                    base: &f.base,
                    ours,
                    theirs,
                    merged: &merged,
                },
                FileVersions {
                    path: "app.vue",
                    base: "",
                    ours: text,
                    theirs: text,
                    merged: text,
                },
            ]);
            assert_eq!(found.len(), count, "{text}: {found:?}");
        }
    }
}
