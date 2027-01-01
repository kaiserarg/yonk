//! Bead yonk-99f0u: one side removes a key from a TypeScript or JavaScript
//! constant object, the other adds a use of `K.key`. Git merges both cleanly
//! and the result is broken. Every case checks git's own merged text, with
//! the removal on either side.

use std::cell::Cell;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{
    check, check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
    MAX_FILE_BYTES,
};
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

// Bead yonk-z9wn5.20: `K` spreads `L`, and one side removes `b` from `L`. The
// real case is vscode's `Codicon.extensionLarge`: `Codicon`, in a file the
// merge did not change, spreads `codiconsLibrary`, whose key was renamed. The
// `_in` helpers check with the unchanged files, the others without.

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

/// The findings with `repo` as the unchanged files, and how often it was read.
/// `marked` is a file whose merged text gets conflict markers.
fn check_in(
    files: &[File],
    repo: &[(&str, &str)],
    side: MergeSide,
    marked: Option<&str>,
) -> (Vec<Finding>, usize) {
    let mut sides: Vec<_> = files.iter().map(|f| f.sides(side)).collect();
    for (f, (.., merged)) in files.iter().zip(&mut sides) {
        if marked == Some(f.path) {
            merged.push_str("<<<<<<< ours\none();\n=======\ntwo();\n>>>>>>> theirs\n");
        }
    }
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
    let repo = Repo {
        files: repo,
        reads: Cell::new(0),
    };
    let found = check_merge_in(&versions, &repo);
    (found, repo.reads.get())
}

/// Exactly one finding, for `K.b` in `u.ts`, in both orders.
fn assert_broken_in(what: &str, files: &[File], repo: &[(&str, &str)]) {
    for side in SIDES {
        let (found, reads) = check_in(files, repo, side, None);
        assert_eq!(found.len(), 1, "{what} ({side:?}): {found:?}");
        let f = &found[0];
        assert_eq!(f.kind, FindingKind::BrokenReference, "{what}");
        assert_eq!((f.symbol.as_str(), f.side), ("b", Some(side)), "{what}");
        assert_eq!(f.path.as_deref(), Some("u.ts"), "{what}");
        assert!(f.message.contains("`K.b`"), "{what}: {}", f.message);
        assert!(f.message.contains("`L`, which"), "{what}: {}", f.message);
        assert!((1..=2).contains(&reads), "{what}: {reads} reads");
    }
}

fn assert_silent_in(what: &str, files: &[File], repo: &[(&str, &str)]) {
    for side in SIDES {
        let (found, reads) = check_in(files, repo, side, None);
        assert!(found.is_empty(), "{what} ({side:?}): {found:?}");
        assert!(reads <= 2, "{what}: {reads} reads");
    }
}

const LIB: &str = "import { register } from './util.js';

export const L = {
  a: register('a', 1),
  b: register('b', 2),
} as const;
";

/// Shaped like the declaring file of the real case.
const ICONS: &str = "import { register } from './util.js';
import { L } from './lib.js';

export function all() {
  return Object.values(K);
}

export const D = {
  c: register('c', 'a'),
} as const;

/** Every icon. */
export const K = {
  ...L,
  ...D

} as const;
";

/// `D` in [`ICONS`].
const OWN_D: &str = "export const D = {\n  c: register('c', 'a'),\n} as const;\n";

/// An unchanged `d.ts`, without the key and with it.
const D_WITHOUT_B: &str = "export const D = {\n  a: 1,\n};\n";
const D_WITH_B: &str = "export const D = {\n  a: 1,\n  b: 2,\n};\n";

/// `lib.ts`, where one side renames `b` to `bs`.
fn lib() -> File {
    let after = swap(LIB, "b: register('b', 2)", "bs: register('bs', 2)");
    object("lib.ts", LIB, &after, "")
}

/// `icons.ts` with `text`, to which the using side adds something unrelated.
fn icons(text: &str) -> File {
    object("icons.ts", text, text, "two();")
}

/// `u.ts`, to which the other side adds a use of `K.b`.
fn using() -> File {
    user("u.ts", "import { K } from './icons.js';\n", USE)
}

/// `text` with `from`, which it must have, replaced.
fn swap(text: &str, from: &str, to: &str) -> String {
    assert!(text.contains(from), "{from}");
    text.replace(from, to)
}

#[test]
fn a_key_lost_through_a_spread_in_a_file_of_the_merge_is_reported() {
    let files = [lib(), icons(ICONS), using()];
    assert_broken("icons.ts in the merge", &files, "u.ts");
    for side in SIDES {
        let found = check_files(&files, side);
        let message = &found[0].message;
        assert!(message.contains("in `L`, which `K` spreads"), "{message}");
    }

    let alias = swap(ICONS, "{ L }", "{ L as Lib }");
    let alias = swap(&alias, "...L,", "...Lib,");
    assert_broken("alias of L", &[lib(), icons(&alias), using()], "u.ts");

    let head = "import { K as Icons } from './icons';\n";
    let files = [lib(), icons(ICONS), user("u.ts", head, "one(Icons.b);")];
    assert_broken("alias of K", &files, "u.ts");

    let index = swap(ICONS, "'./lib.js'", "'../lib.js'");
    let files = [
        lib(),
        object("dir/index.ts", &index, &index, "two();"),
        user("u.ts", "import { K } from './dir';\n", USE),
    ];
    assert_broken("index", &files, "u.ts");

    let k = "export const K = {\n  c: 3,\n  ...L,\n};\n";
    let l = swap(AB, "export const K", "const L");
    let after = swap(&l, "  b: 2,\n", "");
    let f = object("x.ts", &format!("{l}{k}"), &format!("{after}{k}"), USE);
    assert_broken("one file", std::slice::from_ref(&f), "x.ts");
    for side in SIDES {
        let (ours, theirs, merged) = f.sides(side);
        let found = check(Language::TypeScript, &f.base, ours, theirs, &merged);
        assert_eq!(found.len(), 1, "{found:?}");
    }
}

#[test]
fn a_key_another_spread_or_key_may_supply_is_silent() {
    let d = "  c: register('c', 'a'),\n";
    for (from, to) in [
        // It is there.
        (d, "  c: 1,\n  b: 2,\n"),
        ("  ...L,\n", "  b: 1,\n  ...L,\n"),
        ("  ...L,\n", "  ...L,\n  b: 1,\n"),
        // It may be there.
        ("  ...D\n", "  ...two()\n"),
        ("  ...D\n", "  ...(x ? D : {})\n"),
        ("  ...D\n", "  ...D,\n  ...x.y\n"),
        ("  ...D\n", "  ...D,\n  ...unknown\n"),
        ("  ...L,\n", "  ...L,\n  [two()]: 1,\n"),
        (d, "  ...two(),\n"),
        (d, "  ...L,\n"),
        (d, "  [two()]: 1,\n"),
        ("const D =", "const D: Record<string, number> ="),
        ("const D =", "let D ="),
        ("const K =", "const K: Record<string, number> ="),
    ] {
        let text = swap(ICONS, from, to);
        let what = format!("{from} -> {to}");
        assert_silent(&what, &[lib(), icons(&text), using()]);
        assert_silent_in(&what, &[lib(), using()], &[("icons.ts", &text)]);
    }
    // `D` comes from a package, a default import or an unchanged file, which
    // has `b` when the repository is read.
    for import in [
        "import { D } from 'd';",
        "import { D } from './d.js';",
        "import D from './d.js';",
        "import * as D from './d.js';",
    ] {
        let text = format!("{import}\n{}", swap(ICONS, OWN_D, ""));
        assert_silent(import, &[lib(), icons(&text), using()]);
        let repo = [("icons.ts", text.as_str()), ("d.ts", D_WITH_B)];
        assert_silent_in(import, &[lib(), using()], &repo);
        assert_silent_in(import, &[lib(), icons(&text), using()], &repo);
    }
}

/// [`ICONS`] with `D` imported from `d.ts` instead of declared.
fn icons_importing_d() -> String {
    let rest = swap(ICONS, OWN_D, "");
    format!("import {{ D }} from './d.js';\n{rest}")
}

#[test]
fn a_side_that_supplies_the_key_again_is_silent() {
    for (from, to) in [
        ("  ...L,\n", "  ...L,\n  b: 1,\n"),
        ("  c: register", "  b: 1,\n  c: register"),
    ] {
        let with = swap(ICONS, from, to);
        let removing = object("icons.ts", ICONS, &with, "");
        assert_silent("removing side", &[lib(), removing, using()]);
        let adding = File {
            path: "icons.ts",
            base: ICONS.into(),
            removing: ICONS.into(),
            using: with,
        };
        assert_silent("using side", &[lib(), adding, using()]);
    }
    // `D` is in another file of the merge, and only silences it by gaining `b`.
    let text = icons_importing_d();
    let (before, after) = (swap(A, "K", "D"), swap(AB, "K", "D"));
    let gains = object("d.ts", &before, &after, "two();");
    assert_silent("D gains b", &[lib(), icons(&text), gains, using()]);
    let keeps = object("d.ts", &before, &before, "two();");
    let files = [lib(), icons(&text), keeps, using()];
    assert_broken("D without b", &files, "u.ts");
}

#[test]
fn a_key_one_side_removes_from_two_spread_objects_is_reported_once() {
    let d = object("d.ts", &swap(AB, "K", "D"), &swap(A, "K", "D"), "");
    let files = [lib(), icons(&icons_importing_d()), d, using()];
    assert_broken("L and D", &files, "u.ts");
}

/// Each side's own `K` still has `b`, from the object the other side changed.
#[test]
fn a_key_each_side_removes_from_another_spread_object_is_silent() {
    let (with, without) = (swap(AB, "K", "D"), swap(A, "K", "D"));
    let d = File {
        path: "d.ts",
        base: with.clone(),
        removing: with,
        using: without,
    };
    let files = [lib(), icons(&icons_importing_d()), d, using()];
    assert_silent("L by one side, D by the other", &files);
}

#[test]
fn a_key_lost_through_two_spreads_is_silent() {
    let text = format!("{ICONS}\nexport const M = {{ ...K }};\n");
    let head = "import { M } from './icons.js';\n";
    let files = [lib(), icons(&text), user("u.ts", head, "one(M.b);")];
    assert_silent("M spreads K, K spreads L", &files);
}

#[test]
fn a_spread_that_is_not_certain_is_silent() {
    for (from, to) in [
        ("/** Every icon. */", "Object.assign(D, two());"),
        ("/** Every icon. */", "Object.assign(L, two());"),
        ("/** Every icon. */", "one(K);"),
        ("/** Every icon. */", "one([...K]);"),
        ("Object.values(K)", "(K.b = 1)"),
        ("export const K", "const K"),
        ("/** Every icon. */", "const = ;"),
        ("'./lib.js'", "'./other.js'"),
        ("'./lib.js'", "'lib'"),
        // The removing side has a use itself.
        ("Object.values(K)", "K.b"),
    ] {
        let text = swap(ICONS, from, to);
        let what = format!("{from} -> {to}");
        assert_silent(&what, &[lib(), icons(&text), using()]);
        assert_silent_in(&what, &[lib(), using()], &[("icons.ts", &text)]);
    }

    // Which file an import names is not certain.
    let index = object("icons/index.ts", ICONS, ICONS, "two();");
    let bare = user("u.ts", "import { K } from './icons';\n", USE);
    assert_silent("two files for K", &[lib(), icons(ICONS), index, bare]);
    let twin = object("lib.js", LIB, LIB, "two();");
    assert_silent("two files for L", &[lib(), twin, icons(ICONS), using()]);

    // Written to in another file.
    let writes = user("w.ts", "import { D } from './icons.js';\n", "D.b = 1;");
    assert_silent("write to D", &[lib(), icons(ICONS), using(), writes]);

    // `L` is not exported.
    let hidden = swap(LIB, "export const", "const");
    let after = swap(&hidden, "b: register('b', 2)", "bs: 2");
    let hidden = object("lib.ts", &hidden, &after, "");
    assert_silent("L not exported", &[hidden, icons(ICONS), using()]);
}

#[test]
fn a_key_lost_through_a_spread_in_an_unchanged_file_is_reported() {
    let real = [lib(), using()];
    assert_broken_in("real case", &real, &[("icons.ts", ICONS)]);

    let alias = swap(ICONS, "{ L }", "{ L as Lib }");
    let alias = swap(&alias, "...L,", "...Lib,");
    assert_broken_in("alias of L", &real, &[("icons.ts", &alias)]);

    let head = "import { K as Icons } from './icons';\n";
    let files = [lib(), user("u.ts", head, "one(Icons.b);")];
    assert_broken_in("alias of K", &files, &[("icons.ts", ICONS)]);

    let index = swap(ICONS, "'./lib.js'", "'../lib.js'");
    let files = [lib(), user("u.ts", "import { K } from './dir';\n", USE)];
    assert_broken_in("index", &files, &[("dir/index.ts", &index)]);

    // An import with `.js` can't name a directory.
    let repo = [("icons.ts", ICONS), ("icons/index.ts", ICONS)];
    assert_broken_in("unrelated index", &real, &repo);
}

#[test]
fn an_unchanged_file_with_another_spread_object_is_followed() {
    let text = icons_importing_d();
    let without = [("icons.ts", text.as_str()), ("d.ts", D_WITHOUT_B)];
    assert_broken_in("both unchanged", &[lib(), using()], &without);
    let files = [lib(), icons(&text), using()];
    assert_broken_in("K in the merge", &files, &without[1..]);
    let d = object("d.ts", D_WITHOUT_B, D_WITHOUT_B, "two();");
    assert_broken_in("D in the merge", &[lib(), d, using()], &without[..1]);

    // Each differs from the reported case in `d.ts` only.
    let hidden = swap(D_WITHOUT_B, "export const", "const");
    let spreads = swap(D_WITHOUT_B, "  a: 1,\n", "  a: 1,\n  ...two,\n");
    let own = format!("const two = {{ z: 1 }};\n{spreads}");
    let broken = format!("{D_WITHOUT_B}const = ;\n");
    let huge = format!("{D_WITHOUT_B}// {}\n", "x".repeat(MAX_FILE_BYTES));
    for (what, d) in [
        ("D has b", D_WITH_B),
        ("D spreads", own.as_str()),
        ("D not exported", &hidden),
        ("D with a syntax error", &broken),
        ("D too large", &huge),
    ] {
        let repo = [("icons.ts", text.as_str()), ("d.ts", d)];
        assert_silent_in(what, &[lib(), using()], &repo);
        assert_silent_in(what, &files, &repo[1..]);
    }
    assert_silent_in("no D", &[lib(), using()], &without[..1]);
    assert_silent_in("no D, K in the merge", &files, &[]);
    let twins = [without[0], without[1], ("d.js", D_WITHOUT_B)];
    assert_silent_in("two files for D", &[lib(), using()], &twins);

    // `D` is in the merge and gains the key.
    let gains = object("d.ts", D_WITHOUT_B, D_WITH_B, "two();");
    assert_silent_in("D gains b", &[lib(), gains, using()], &without[..1]);
}

#[test]
fn an_unchanged_file_that_is_not_certain_is_silent() {
    let real = [lib(), using()];
    let bare = [lib(), user("u.ts", "import { K } from './icons';\n", USE)];
    let two = [("icons.ts", ICONS), ("icons/index.ts", ICONS)];
    assert_broken_in("one file for K", &bare, &two[..1]);
    assert_silent_in("two files for K", &bare, &two);
    let repo = [("icons.ts", ICONS), ("lib.js", LIB)];
    assert_silent_in("two files for L", &real, &repo);
    assert_silent_in("no file for K", &real, &[]);

    // The same when `icons.ts` is in the merge and only `D` is not.
    let text = icons_importing_d();
    let files = [lib(), icons(&text), user("u.ts", "import { K } from './icons';\n", USE)];
    let repo = [("d.ts", D_WITHOUT_B), ("icons/index.ts", ICONS)];
    assert_broken_in("one file for K, in the merge", &files, &repo[..1]);
    assert_silent_in("two files for K, one in the merge", &files, &repo);

    // Written to in a file of the merge.
    let writes = user("w.ts", "import { D } from './icons.js';\n", "D.b = 1;");
    let files = [lib(), using(), writes];
    assert_silent_in("write to D", &files, &[("icons.ts", ICONS)]);

    let hidden = swap(LIB, "export const", "const");
    let after = swap(&hidden, "b: register('b', 2)", "bs: 2");
    let files = [object("lib.ts", &hidden, &after, ""), using()];
    assert_silent_in("L not exported", &files, &[("icons.ts", ICONS)]);
}

#[test]
fn the_repository_is_only_read_for_a_lost_key() {
    let kept = object("lib.ts", LIB, &swap(LIB, "'b', 2", "'b', 3"), "");
    let other = user("u.ts", "import { K } from './icons.js';\n", "one(K.a);");
    let package = user("u.ts", "import { K } from 'icons';\n", USE);
    for files in [[kept, using()], [lib(), other], [lib(), package]] {
        for side in SIDES {
            let (found, reads) = check_in(&files, &[("icons.ts", ICONS)], side, None);
            assert!(found.is_empty(), "{found:?}");
            assert_eq!(reads, 0);
        }
    }
    // With every file in the merge, nothing is left to read.
    for side in SIDES {
        let (found, reads) = check_in(&[lib(), icons(ICONS), using()], &[], side, None);
        assert_eq!((found.len(), reads), (1, 0), "{found:?}");
    }
}

/// Without access to the repository (`check_merge`), nothing says what the `K`
/// of an unchanged file holds.
#[test]
fn a_spread_in_an_unchanged_file_is_silent_without_the_repository() {
    assert_silent("K unchanged", &[lib(), using()]);
}

#[test]
fn a_use_through_a_spread_that_did_not_break_is_silent() {
    let head = "import { K } from './icons.js';\n";
    for added in [
        "one(K?.b);",
        "one(K.b ?? 0);",
        "one(K.a, K.bs);",
        "function h(K) {\n  return K.b;\n}",
        "K.b = 1;\none(K.b);",
    ] {
        assert_silent(added, &[lib(), icons(ICONS), user("u.ts", head, added)]);
        let files = [lib(), user("u.ts", head, added)];
        assert_silent_in(added, &files, &[("icons.ts", ICONS)]);
    }
    let before = || user("u.ts", &format!("{head}one(K.b);\n"), USE);
    assert_silent("broken before", &[lib(), icons(ICONS), before()]);
    let files = [lib(), before()];
    assert_silent_in("broken before", &files, &[("icons.ts", ICONS)]);
    // `L` still has the key.
    let after = swap(LIB, "register('b', 2)", "register('b', 3)");
    let kept = || object("lib.ts", LIB, &after, "");
    assert_silent("kept", &[kept(), icons(ICONS), using()]);
    assert_silent_in("kept", &[kept(), using()], &[("icons.ts", ICONS)]);
}

/// Also when the repository still has the old text: a file of the merge is
/// never read from it.
#[test]
fn a_spreading_file_that_is_deleted_or_conflicted_is_silent() {
    let repo = [("icons.ts", ICONS)];
    for side in SIDES {
        let files = [lib(), icons(ICONS), using()];
        let (found, reads) = check_in(&files, &repo, side, Some("icons.ts"));
        assert!(found.is_empty(), "conflicted ({side:?}): {found:?}");
        assert_eq!(reads, 0);

        // Deleted by the merge: that `K` is gone is another finding.
        let gone = File {
            path: "icons.ts",
            base: ICONS.into(),
            removing: String::new(),
            using: ICONS.into(),
        };
        let (found, reads) = check_in(&[lib(), gone, using()], &repo, side, None);
        assert!(found.iter().all(|f| f.symbol == "K"), "{found:?}");
        assert_eq!(reads, 0);
    }
}

// Bead yonk-g9pbc: the use reaches `K` through a namespace import (`m.K.b`) or
// a barrel file that re-exports `K`.

/// `k.ts`, where one side removes `b` from `K`, and `u.ts`, to which the other
/// adds `added`.
fn k_and(head: &str, added: &str) -> Vec<File> {
    vec![
        object("k.ts", AB, A, ""),
        user("u.ts", &format!("{head}\n"), added),
    ]
}

/// [`k_and`] with more files that the merge has but that no side changed.
fn k_with(head: &str, added: &str, others: &[(&'static str, &str)]) -> Vec<File> {
    let mut files = k_and(head, added);
    files.extend(others.iter().map(|(path, text)| same(path, text)));
    files
}

const SPACE: &str = "import * as m from './k';";
const FROM_BARREL: &str = "import { K } from './barrel';";
const SPACE_BARREL: &str = "import * as m from './barrel';";

#[test]
fn a_use_through_a_namespace_import_is_reported() {
    for (head, added) in [
        (SPACE, "one(m.K.b);"),
        (SPACE, "one(m.K['b']);"),
        (SPACE, "one(m['K'].b);"),
        (SPACE, "one((m.K).b);"),
        (SPACE, "one((m)!.K!.b);"),
        (SPACE, "one(m.K.b, m.other(m.K.a));\ntype T = m.T;"),
        (SPACE, "type B = typeof m.K.b;"),
        ("import type * as m from './k';", "type B = typeof m.K.b;"),
        ("import d, * as m from './k';", "one(m.K.b);"),
    ] {
        assert_broken(&format!("{head} {added}"), &k_and(head, added), "u.ts");
    }
    let files = [
        object("k.js", AB, A, ""),
        user("u.js", "import * as m from './k.js';\n", "one(m.K.b);"),
    ];
    assert_broken("js", &files, "u.js");
    let files = [
        object("k.ts", AB, A, ""),
        user("u.tsx", &format!("{SPACE}\n"), "const e = <m.K.b>x</m.K.b>;"),
    ];
    assert_broken("jsx", &files, "u.tsx");
}

#[test]
fn a_use_through_a_namespace_import_that_is_not_certain_is_silent() {
    for added in [
        "one(m.K?.b);",
        "one(m?.K.b);",
        "one(m.K.b ?? 0);",
        "one(m.K.a);",
        "one(m.J.b);",
        "one(x.m.K.b);",
        "m.K.b = 1;",
        "Object.assign(m.K, x);",
        // `m` may be another one, or is out of sight.
        "function h(m) {}\none(m.K.b);",
        "function h(m) {\n  return m.K.b;\n}",
        "function h() {\n  class m {}\n  return m.K.b;\n}",
        "const n = m;\none(m.K.b);",
        "one(m);\none(m.K.b);",
        "one({ m }, m.K.b);",
        "one(m[x], m.K.b);",
        "export { m };\none(m.K.b);",
    ] {
        assert_silent(added, &k_and(SPACE, added));
    }
    for (head, added) in [
        ("import * as m from './other';", "one(m.K.b);"),
        ("import * as m from 'k';", "one(m.K.b);"),
        ("import * as K from './k';", "one(K.b);"),
    ] {
        assert_silent(head, &k_and(head, added));
    }
    let hidden = |text: &str| text.replace("export ", "");
    let files = [
        object("k.ts", &hidden(AB), &hidden(A), ""),
        user("u.ts", &format!("{SPACE}\n"), "one(m.K.b);"),
    ];
    assert_silent("not exported", &files);
    let before = format!("{SPACE}\none(m.K.b);");
    assert_silent("broken before", &k_and(&before, "one(m.K.b);"));
}

#[test]
fn a_namespace_that_is_passed_along_does_not_silence_other_uses() {
    for added in [
        "one(m);",
        "const n = m;",
        "function h(m) {}",
        // Not certain, so not reported itself.
        "one(m);\none(m.K.b);",
        "function h(m) {\n  return m.K.b;\n}",
    ] {
        let files = [
            object("k.ts", AB, A, USE),
            user("u.ts", &format!("{SPACE}\n"), added),
        ];
        assert_broken(added, &files, "k.ts");
    }
    // A write does.
    let files = [
        object("k.ts", AB, A, USE),
        user("u.ts", &format!("{SPACE}\n"), "one(m);\nm.K.b = 1;"),
    ];
    assert_silent("write", &files);
}

/// The removing side may have been broken before the merge.
#[test]
fn an_uncertain_namespace_use_on_the_removing_side_is_silent() {
    let files = [
        object("k.ts", AB, A, USE),
        same("u.ts", &format!("{SPACE}\none(m);\none(m.K.b);\n")),
    ];
    assert_silent("broken before", &files);
}

#[test]
fn a_use_through_a_barrel_of_the_merge_is_reported() {
    let barrels = [
        "export { K } from './k';\n",
        "export { J, K } from './k.js';\n",
        "export * from './k';\n",
        "import { K } from './k';\nexport { K };\n",
        "export * from './unknown';\nexport * from './k';\n",
        "export * from './k';\nexport * from 'package';\n",
        // The name wins over a star.
        "export * from './unknown';\nexport { K } from './k';\n",
        "export * from './k';\nexport const J = { b: 1 };\n",
    ];
    for text in barrels {
        for (head, added) in [(FROM_BARREL, USE), (SPACE_BARREL, "one(m.K.b);")] {
            let files = k_with(head, added, &[("barrel.ts", text)]);
            assert_broken(&format!("{head} {text}"), &files, "u.ts");
        }
    }
    for (first, second) in [
        ("export * from './two';\n", "export * from './k';\n"),
        ("export { K } from './two';\n", "export * from './k';\n"),
        ("export * from './two';\n", "export { K } from './k';\n"),
        // A cycle that still reaches `k.ts`.
        (
            "export * from './two';\n",
            "export * from './barrel';\nexport * from './k';\n",
        ),
    ] {
        let files = k_with(FROM_BARREL, USE, &[("barrel.ts", first), ("two.ts", second)]);
        assert_broken(&format!("{first}{second}"), &files, "u.ts");
    }
    let index = [("dir/index.ts", "export * from '../k';\n")];
    let files = k_with("import { K } from './dir';", USE, &index);
    assert_broken("index", &files, "u.ts");
}

#[test]
fn a_use_through_a_barrel_of_the_merge_that_may_lead_elsewhere_is_silent() {
    let own = "export const K = { b: 3 };\n";
    for text in [
        "export { K } from './other';\n",
        "export const K = { b: 3 };\nexport * from './k';\n",
        "export { J as K } from './k';\n",
        "import { J as K } from './k';\nexport { K };\n",
        "const K = { b: 3 };\nexport { K };\n",
        "export { K as Z } from './k';\n",
        "export * as K from './k';\n",
        "export * from './k';\nexport * from './own';\n",
        "export * from './own';\nexport * from './k';\n",
        "export { K } from './own';\nexport * from './k';\n",
        "export * from './unknown';\n",
        "export * from './barrel';\n",
        "export * from './cycle';\n",
        "export { K } from './cycle';\n",
        "export * from './k';\nconst = ;\n",
        "two();\n",
    ] {
        for (head, added) in [(FROM_BARREL, USE), (SPACE_BARREL, "one(m.K.b);")] {
            let others = [
                ("barrel.ts", text),
                ("own.ts", own),
                ("cycle.ts", "export * from './barrel';\n"),
            ];
            let what = format!("{head} {text}");
            assert_silent(&what, &k_with(head, added, &others));
        }
    }
    // A write through the barrel still silences the key.
    let others = [("barrel.ts", "export * from './k';\n")];
    let files = k_with(FROM_BARREL, "K.b = 1;\none(K.b);", &others);
    assert_silent("write", &files);
    let before = format!("{FROM_BARREL}\none(K.b);");
    assert_silent("broken before", &k_with(&before, USE, &others));
}

/// The merge's version of a barrel counts, not the one in base.
#[test]
fn a_barrel_that_one_side_gives_its_own_object_is_silent() {
    let own = "export const K = { b: 3 };\n";
    let mut files = k_and(FROM_BARREL, USE);
    files.push(object("barrel.ts", "export * from './k';\n", own, ""));
    assert_silent("changed barrel", &files);
}

/// A chain of barrels is followed, but not without end.
#[test]
fn a_long_chain_of_barrels_is_silent() {
    const PATHS: [&str; 12] = [
        "b0.ts", "b1.ts", "b2.ts", "b3.ts", "b4.ts", "b5.ts", "b6.ts", "b7.ts", "b8.ts", "b9.ts",
        "b10.ts", "b11.ts",
    ];
    for (length, reported) in [(5, true), (8, true), (9, false), (12, false)] {
        let mut files = k_and("import { K } from './b0';", USE);
        for (i, path) in PATHS.into_iter().take(length).enumerate() {
            let next = match i + 1 {
                n if n == length => "k".to_string(),
                n => format!("b{n}"),
            };
            files.push(same(path, &format!("export * from './{next}';\n")));
        }
        if reported {
            assert_broken("short chain", &files, "u.ts");
        } else {
            assert_silent("long chain", &files);
        }
    }
}

// Bead yonk-xgur0: the use is `const { b } = K`.

#[test]
fn a_destructured_key_is_reported() {
    for added in [
        "const { b } = K;",
        "const { a, b } = K;",
        "let { b } = K;",
        "var { b } = K;",
        "export const { b } = K;",
        "const { b } = (K)!;",
        "const { b, ...rest } = K;",
        "const { a = 1, /* n */ b } = K;",
        "function h() {\n  const { b } = K;\n  return b;\n}",
        // Destructuring another key does not hide a use.
        "const { a } = K;\none(K.b);",
        "const { b = 1 } = K;\none(K.b);",
    ] {
        assert_broken(added, &[object("x.ts", AB, A, added)], "x.ts");
    }
    let added = "const { b } = K;";
    assert_broken("js", &[object("x.js", AB, A, added)], "x.js");

    for (head, added) in [
        ("import { K } from './k';", added),
        ("import { K as L } from './k';", "const { b } = L;"),
        (SPACE, "const { b } = m.K;"),
        (SPACE, "const { b } = (m.K)!;"),
    ] {
        assert_broken(&format!("{head} {added}"), &k_and(head, added), "u.ts");
    }
}

#[test]
fn a_key_destructured_through_an_unchanged_barrel_is_reported() {
    let repo = [("barrel.ts", "export { K } from './k';\n")];
    for (head, added) in [
        (FROM_BARREL, "const { b } = K;"),
        (SPACE_BARREL, "const { b } = m.K;"),
        (SPACE_BARREL, "const { b } = (m.K)!;"),
    ] {
        assert_broken_behind(added, &k_and(head, added), &repo);
    }
}

#[test]
fn a_key_destructured_from_a_spreading_object_is_reported() {
    let using = || user("u.ts", "import { K } from './icons.js';\n", "const { b } = K;");
    assert_broken("in the merge", &[lib(), icons(ICONS), using()], "u.ts");
    assert_broken_in("unchanged", &[lib(), using()], &[("icons.ts", ICONS)]);
}

#[test]
fn a_destructuring_that_is_not_certain_or_copes_is_silent() {
    for added in [
        // Copes, or takes another key.
        "const { a } = K;",
        "const { b = 1 } = K;",
        "const { ...rest } = K;",
        "const { b } = other;",
        // Not certain.
        "const { b: x } = K;",
        "const { b: { c } } = K;",
        "const { ['b']: x } = K;",
        "const { b }: T = K;",
        "const { b } = K as T;",
        "const { b } = K || {};",
        "let b;\n({ b } = K);",
        "function h({ b } = K) {}",
        "for (const { b } of K) one(b);",
        // Shadowed.
        "function h(K) {\n  const { b } = K;\n}",
        "function h() {\n  const { K } = K;\n  const { b } = K;\n}",
    ] {
        assert_silent(added, &[object("x.ts", AB, A, added)]);
    }
    for added in ["const { b } = m?.K;", "const { b = 1 } = m.K;"] {
        assert_silent(added, &k_and(SPACE, added));
    }
}

#[test]
fn a_destructured_key_that_was_broken_before_is_silent() {
    let before = format!("{AB}const {{ b }} = K;\n");
    let after = format!("{A}const {{ b }} = K;\n");
    assert_silent("removing side", &[object("x.ts", &before, &after, USE)]);
}

/// Exactly one finding, for `K.b` in `u.ts`, with the barrel read from `repo`.
fn assert_broken_behind(what: &str, files: &[File], repo: &[(&str, &str)]) {
    for side in SIDES {
        let (found, reads) = check_in(files, repo, side, None);
        assert_eq!(found.len(), 1, "{what} ({side:?}): {found:?}");
        let f = &found[0];
        assert_eq!(f.kind, FindingKind::BrokenReference, "{what}");
        assert_eq!((f.symbol.as_str(), f.side), ("b", Some(side)), "{what}");
        assert_eq!(f.path.as_deref(), Some("u.ts"), "{what}");
        assert!(f.message.contains("`K.b`"), "{what}: {}", f.message);
        assert!((1..=2).contains(&reads), "{what}: {reads} reads");
    }
}

#[test]
fn a_use_through_an_unchanged_barrel_is_reported() {
    let named = "export { K } from './k';\n";
    let star = "export * from './unknown';\nexport * from './k';\n";
    for (head, added) in [
        (FROM_BARREL, USE),
        ("import { K as L } from './barrel.js';", "one(L.b);"),
        (SPACE_BARREL, "one(m.K.b);"),
        (SPACE_BARREL, "one(m['K']['b']);"),
    ] {
        for text in [named, star] {
            let files = k_and(head, added);
            assert_broken_behind(&format!("{head} {text}"), &files, &[("barrel.ts", text)]);
            assert_silent("without the repository", &files);
        }
    }
    let index = [("barrel/index.ts", "export * from '../k';\n")];
    assert_broken_behind("index", &k_and(FROM_BARREL, USE), &index);

    // In front of a barrel of the merge.
    let files = k_with(FROM_BARREL, USE, &[("two.ts", "export * from './k';\n")]);
    let front = [("barrel.ts", "export * from './two';\n")];
    assert_broken_behind("in front of another", &files, &front);

    // What `run` reported already is not reported again.
    let mut files = k_and(FROM_BARREL, USE);
    files.push(user("w.ts", "import { K } from './k';\n", USE));
    for side in SIDES {
        let (found, _) = check_in(&files, &[("barrel.ts", named)], side, None);
        let paths: Vec<_> = found.iter().filter_map(|f| f.path.as_deref()).collect();
        assert_eq!(paths, ["u.ts", "w.ts"], "{found:?}");
    }
}

#[test]
fn a_use_through_an_unchanged_barrel_that_is_not_certain_is_silent() {
    let star = "export * from './k';\n";
    for (head, added) in [(FROM_BARREL, USE), (SPACE_BARREL, "one(m.K.b);")] {
        let files = k_and(head, added);
        for (what, repo) in [
            ("no barrel", vec![]),
            (
                "two barrels",
                vec![("barrel.ts", star), ("barrel/index.ts", star)],
            ),
            (
                "from elsewhere",
                vec![("barrel.ts", "export { K } from './other';\n")],
            ),
            (
                "its own",
                vec![("barrel.ts", "export const K = { b: 3 };\n")],
            ),
            (
                "a syntax error",
                vec![("barrel.ts", "export * from './k';\nconst = ;\n")],
            ),
            (
                "behind another",
                vec![("barrel.ts", "export * from './two';\n"), ("two.ts", star)],
            ),
        ] {
            assert_silent_in(what, &files, &repo);
        }
        // A file of the merge is never read from the repository.
        let files = k_with(head, added, &[("barrel.ts", star)]);
        for side in SIDES {
            let repo = [("barrel.ts", star)];
            let (found, reads) = check_in(&files, &repo, side, Some("barrel.ts"));
            assert!(found.is_empty(), "conflicted ({side:?}): {found:?}");
            assert_eq!(reads, 0);
        }
    }
}

#[test]
fn an_unchanged_barrel_is_only_read_for_a_lost_key() {
    for (head, added) in [
        (SPACE_BARREL, "one(m.K.a);"),
        (SPACE_BARREL, "one(m.J.b);"),
        ("import * as m from 'barrel';", "one(m.K.b);"),
        (SPACE, "one(m.K.b);"),
    ] {
        for side in SIDES {
            let repo = [("barrel.ts", "export * from './k';\n")];
            let (found, reads) = check_in(&k_and(head, added), &repo, side, None);
            assert_eq!(found.len(), usize::from(head == SPACE), "{found:?}");
            assert_eq!(reads, 0, "{head} {added}");
        }
    }
}

// Bead yonk-z9wn5.15: an indexed access type of a member the other side
// removed from an interface or type alias.

const T_AB: &str = "export interface T {\n  a: string;\n  b: number;\n}\n";
const T_A: &str = "export interface T {\n  a: string;\n}\n";
const T_USE: &str = "export type U = T['b'];";

/// The types generated from an API, with one response called `name`.
fn api(name: &str) -> String {
    format!(
        "export interface paths {{\n  '/platform/analytics': {{\n    get: operations['run'];\n  }};\n}}\n\
         export interface components {{\n  schemas: {{\n    /** @description Rows */\n    {name}: {{\n      \
         error?: string;\n      result?: unknown[];\n    }};\n    'Other-Response': {{ id: number }};\n  }};\n  \
         responses: never;\n}}\n\
         export interface operations {{\n  run: {{\n    responses: {{\n      200: {{\n        content: {{\n          \
         'application/json': components['schemas']['{name}'];\n        }};\n      }};\n    }};\n  }};\n}}\n"
    )
}

const API: &str = "packages/api-types/types/platform.d.ts";
const API_USER: &str = "apps/studio/data/logs.test.tsx";
const API_IMPORT: &str = "import type { platformComponents } from 'api-types';\n";
const API_USE: &str =
    "type AnalyticsResponse = platformComponents['schemas']['AnalyticsResponse'];";

/// supabase, repaired in 510475401896: the member is renamed in the generated
/// types, and a new test names the old one through the package, whose
/// `index.ts` exports `components` of `platform.d.ts` as `platformComponents`.
fn real_case() -> Vec<File> {
    let (before, after) = (api("AnalyticsResponse"), api("AnalyticsResponse_Output"));
    vec![
        object(API, &before, &after, ""),
        user(API_USER, API_IMPORT, API_USE),
    ]
}

/// Exactly one finding, for a lookup shown as `shown` in the file at `path`.
fn assert_lookup(what: &str, files: &[File], path: &str, symbol: &str, shown: &str) {
    for side in SIDES {
        let found = check_files(files, side);
        assert_eq!(found.len(), 1, "{what} ({side:?}): {found:?}");
        let f = &found[0];
        assert_eq!(f.kind, FindingKind::BrokenReference, "{what}");
        assert_eq!(f.symbol, symbol, "{what}");
        assert_eq!(f.side, Some(side), "{what}");
        assert_eq!(f.path.as_deref(), Some(path), "{what}");
        let shown = format!("`{shown}` was renamed or deleted by ");
        assert!(f.message.contains(&shown), "{what}: {}", f.message);
    }
}

/// A file that all versions have as `text`.
fn same(path: &'static str, text: &str) -> File {
    File {
        path,
        base: text.into(),
        removing: text.into(),
        using: text.into(),
    }
}

#[test]
fn the_real_lookup_of_a_renamed_schema_is_reported() {
    let shown = "platformComponents['schemas']['AnalyticsResponse']";
    let mut files = real_case();
    assert_lookup("real", &files, API_USER, "AnalyticsResponse", shown);
    // A file that can't be read names only the new member.
    files.push(same(
        "platform.vue",
        "schemas: { AnalyticsResponse_Output: { a: 1 } }",
    ));
    assert_lookup("opaque", &files, API_USER, "AnalyticsResponse", shown);
}

#[test]
fn a_lookup_of_a_member_another_file_still_declares_is_silent() {
    for (path, text) in [
        (
            "types/platform.d.ts",
            "export interface platform {\n  schemas: { AnalyticsResponse: string };\n}\n",
        ),
        (
            "types/more.d.ts",
            "declare module 'x' {\n  interface More {\n    schemas: { 'AnalyticsResponse': string };\n  }\n}\n",
        ),
        // One that may have it: the alias the user imports.
        (
            "types/index.ts",
            "export type platformComponents = components & Extra;\n",
        ),
        ("platform.vue", "schemas: { AnalyticsResponse: 1 }"),
        ("broken.ts", "type = { schemas: { AnalyticsResponse: ("),
    ] {
        let mut files = real_case();
        files.push(same(path, text));
        assert_silent(text, &files);
    }
    // One key: only a declaration of the same name counts.
    let more = |text: &str| [object("x.ts", T_AB, T_A, T_USE), same("m.ts", text)];
    assert_silent(
        "augmented",
        &more("declare module './x' {\n  interface T {\n    b: number;\n  }\n}\n"),
    );
    assert_silent("extended", &more("interface T extends V {}\n"));
    assert_lookup(
        "other type",
        &more("interface V {\n  b: number;\n}\n"),
        "x.ts",
        "b",
        "T['b']",
    );
}

#[test]
fn a_lookup_in_the_declaring_file_is_reported() {
    let alias = |s: &str| {
        s.replace("interface T {", "type T = {")
            .replace("}\n", "};\n")
    };
    let renamed = T_AB.replace("b:", "c:");
    let (alias_ab, alias_a) = (alias(T_AB), alias(T_A));
    let (plain_ab, plain_a) = (T_AB.replace("export ", ""), T_A.replace("export ", ""));
    for (before, after, added) in [
        (T_AB, T_A, T_USE),
        (T_AB, &renamed, T_USE),
        (T_AB, T_A, "export type U = T[\"b\"];"),
        (T_AB, T_A, "export type U = T[/* c */ 'b'];"),
        (T_AB, T_A, "export type U = T[\n  'b'\n];"),
        (T_AB, T_A, "export type U = Array<Partial<T['b']>>;"),
        (T_AB, T_A, "export type U = T['b'][];"),
        (T_AB, T_A, "export function f(x: T['b']): void {}"),
        (T_AB, T_A, "const u = one() as T['b'];"),
        (T_AB, T_A, "// About T.\nexport type U = T['b'];"),
        (
            T_AB,
            T_A,
            "// @ts-ignore\none();\n/* About\n  T. */\nexport type U = T['b'];",
        ),
        (T_AB, T_A, "type U = 'a' extends keyof T ? T['b'] : never;"),
        (T_AB, T_A, "type U = 'b' extends keyof V ? never : T['b'];"),
        (&alias_ab, &alias_a, T_USE),
        (&plain_ab, &plain_a, T_USE),
    ] {
        let what = format!("{before}{after}{added}");
        let f = [object("x.ts", before, after, added)];
        assert_lookup(&what, &f, "x.ts", "b", "T['b']");
    }
    // Two uses are one finding.
    let f = [object("x.ts", T_AB, T_A, "type U = [T['b'], T['b']];")];
    for side in SIDES {
        let found = check_files(&f, side);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].message.contains("2 uses"), "{found:?}");
    }
}

#[test]
fn a_lookup_in_an_importing_file_is_reported() {
    for (home, importer, import, root) in [
        ("k.ts", "u.ts", "import { T } from './k';", "T"),
        ("k.ts", "u.ts", "import type { T } from './k';", "T"),
        ("k.ts", "u.ts", "import { type T as V } from './k';", "V"),
        ("k.ts", "a/u.tsx", "import { T } from '../k.js';", "T"),
        ("t/k.d.ts", "u.ts", "import { T } from './t/k';", "T"),
        ("t/index.d.ts", "u.ts", "import { T } from './t';", "T"),
    ] {
        let files = [
            object(home, T_AB, T_A, ""),
            user(
                importer,
                &format!("{import}\n"),
                &format!("type U = {root}['b'];"),
            ),
        ];
        assert_lookup(import, &files, importer, "b", &format!("{root}['b']"));
    }
    let clause = |s: &str| format!("export type {{ T }};\n{}", s.replace("export ", ""));
    let files = [
        object("k.ts", &clause(T_AB), &clause(T_A), ""),
        user("u.ts", "import { T } from './k';\n", T_USE),
    ];
    assert_lookup("export clause", &files, "u.ts", "b", "T['b']");
}

/// The API's types lose a member in the file at `home`, and the file at
/// `importer` adds a lookup of it in `root`, which `import` imports.
fn api_files(home: &'static str, importer: &'static str, import: &str, root: &str) -> Vec<File> {
    let (before, after) = (api("AnalyticsResponse"), api("AnalyticsResponse_Output"));
    let added = API_USE.replace("platformComponents", root);
    vec![
        object(home, &before, &after, ""),
        user(importer, &format!("{import}\n"), &added),
    ]
}

#[test]
fn a_lookup_through_a_package_or_alias_that_leads_home_is_reported() {
    let v1 = "packages/api-types/types/api-v1.d.ts";
    let db = "apps/a/types/db.ts";
    let user = "apps/a/lib/x.ts";
    for (home, importer, import, root) in [
        // The barrel of a package.
        (
            v1,
            API_USER,
            "import { apiV1Components as C } from 'api-types';",
            "C",
        ),
        // The file itself.
        (
            v1,
            API_USER,
            "import { components } from 'api-types/types/api-v1';",
            "components",
        ),
        // An alias inside one app.
        (
            db,
            user,
            "import { components } from '@/types/db';",
            "components",
        ),
        (
            db,
            user,
            "import { components } from '@/types/db.js';",
            "components",
        ),
        (
            db,
            user,
            "import { components } from '~/types/db';",
            "components",
        ),
        (
            db,
            user,
            "import { components } from '#types/db';",
            "components",
        ),
        (
            db,
            user,
            "import { dbComponents } from '@/types';",
            "dbComponents",
        ),
        (
            "src/types/db.ts",
            "src/lib/x.ts",
            "import { components } from '@/types/db';",
            "components",
        ),
    ] {
        let files = api_files(home, importer, import, root);
        let shown = format!("{root}['schemas']['AnalyticsResponse']");
        assert_lookup(import, &files, importer, "AnalyticsResponse", &shown);
    }
}

#[test]
fn a_lookup_through_a_package_or_alias_that_may_lead_elsewhere_is_silent() {
    // Another file of the package has the type: `platform.d.ts`, unchanged.
    let v1 = "packages/api-types/types/api-v1.d.ts";
    for import in [
        "import type { platformComponents } from 'api-types';",
        "import type { components as platformComponents } from 'api-types/types/platform';",
        // A file, not a barrel, that has no such name.
        "import type { apiV1Components as platformComponents } from 'api-types/types/api-v1';",
    ] {
        let files = api_files(v1, API_USER, import, "platformComponents");
        assert_silent(import, &files);
    }
    // The barrel is not in the merge: it may export `components` as
    // `platform.components & v1.components`, or as another file's.
    for source in ["api-types", "@x/api-types"] {
        let import = format!("import {{ components }} from '{source}';");
        let files = api_files(v1, API_USER, &import, "components");
        assert_silent(&import, &files);
    }
    // Another app's file.
    for home in ["apps/a/types/db.ts", "types/db.ts"] {
        for source in [
            "@/types/db",
            "@/types",
            "~/types/db",
            "#types/db",
            "types/db",
            "types",
            "db",
            "@acme/db",
        ] {
            let import = format!("import {{ components }} from '{source}';");
            let files = api_files(home, "apps/b/lib/x.ts", &import, "components");
            assert_silent(&format!("{home}: {import}"), &files);
        }
    }
    // A package of another workspace, and a file beside the packages.
    let import = "import { components } from 'db';";
    for home in ["old/packages/db/index.ts", "packages/db.ts"] {
        let files = api_files(home, "apps/b/lib/x.ts", import, "components");
        assert_silent(home, &files);
    }
}

const V1: &str = "packages/api-types/types/api-v1.d.ts";
const BARREL: &str = "packages/api-types/index.ts";

/// A lookup in `root`, imported from the package whose file `V1` lost the
/// member, in a merge that also has the file `path` with `text`.
fn with_barrel(root: &str, path: &'static str, text: &str) -> Vec<File> {
    let import = format!("import type {{ {root} }} from 'api-types';");
    let mut files = api_files(V1, API_USER, &import, root);
    files.push(same(path, text));
    files
}

#[test]
fn a_lookup_through_a_barrel_of_the_merge_that_leads_home_is_reported() {
    let (own, joined, other) = ("components", "apiV1Components", "platformComponents");
    for (root, text) in [
        (own, "export { components } from './types/api-v1';\n"),
        (own, "export type { components } from './types/api-v1';\n"),
        (other, "export { components as platformComponents } from './types/api-v1';\n"),
        (joined, "export { components as apiV1Components } from './types/api-v1';\n"),
        (
            own,
            "import { components } from './types/api-v1';\nexport { components };\n",
        ),
        (
            other,
            "import type { components as C } from './types/api-v1';\nexport type { C as platformComponents };\n",
        ),
        (own, "export * from './types/api-v1';\n"),
        // An explicit export hides those of a `*`.
        (
            own,
            "export * from './types/other';\nexport { components } from './types/api-v1';\n",
        ),
        (
            own,
            "export * as other from './types/other';\nexport * from './types/api-v1';\n",
        ),
    ] {
        for path in [
            BARREL,
            "packages/api-types/src/index.ts",
            "packages/api-types/index.d.ts",
        ] {
            let text = match path.contains("/src/") {
                true => text.replace("'./", "'../"),
                false => text.to_string(),
            };
            let shown = format!("{root}['schemas']['AnalyticsResponse']");
            assert_lookup(
                &format!("{path}: {text}"),
                &with_barrel(root, path, &text),
                API_USER,
                "AnalyticsResponse",
                &shown,
            );
        }
    }
}

#[test]
fn a_lookup_through_a_barrel_of_the_merge_that_may_lead_elsewhere_is_silent() {
    let (own, joined) = ("components", "apiV1Components");
    for (root, text) in [
        (own, "export { components } from './types/other';\n"),
        (joined, "export { components as apiV1Components } from './types/other';\n"),
        (joined, "export { paths as apiV1Components } from './types/api-v1';\n"),
        (
            own,
            "import { components } from './types/other';\nexport { components };\n",
        ),
        (own, "export interface components extends A, B {}\n"),
        (own, "export type components = A & B;\n"),
        (own, "type components = A & B;\nexport { components };\n"),
        (joined, "type C = A & B;\nexport type { C as apiV1Components };\n"),
        (own, "export declare class components {}\n"),
        (own, "export * as components from './types/api-v1';\n"),
        (
            own,
            "export const components = 1;\nexport * from './types/api-v1';\n",
        ),
        (
            own,
            "export * from './types/api-v1';\nexport * from './types/other';\n",
        ),
        (own, "export * from './types/other';\n"),
        (own, "export * from './types';\n"),
        // A `*` keeps the name.
        (joined, "export * from './types/api-v1';\n"),
        // A syntax error.
        (own, "export { components } from './types/api-v1';\nexport {{ = ;\n"),
        // Not exported at all.
        (own, "export { paths } from './types/api-v1';\n"),
        (own, "import { components } from './types/api-v1';\n"),
        (joined, "export const version = 1;\n"),
    ] {
        assert_silent(text, &with_barrel(root, BARREL, text));
    }
    // A second entry file, or another file that may be the entry.
    let home = "export { components } from './types/api-v1';\n";
    let other = "export { components } from './types/other';\n";
    for path in ["packages/api-types.ts", "packages/api-types/main.ts"] {
        let mut files = with_barrel("components", BARREL, home);
        files.push(same(path, other));
        assert_silent(path, &files);
    }
    let text = "export { components as apiV1Components } from './types/other';\n";
    let files = with_barrel("apiV1Components", "packages/api-types/main.ts", text);
    assert_silent("main.ts only", &files);
    // A barrel that can't be read.
    let text = "export { apiV1Components } from './types/other'";
    let files = with_barrel("apiV1Components", "packages/api-types/index.vue", text);
    assert_silent("opaque", &files);
}

#[test]
fn a_lookup_in_the_index_of_a_package_is_reported_unless_another_file_has_its_name() {
    let import = "import { components } from 'db';";
    let shown = "components['schemas']['AnalyticsResponse']";
    let mut files = api_files("packages/db/index.ts", "apps/b/lib/x.ts", import, "components");
    let path = "apps/b/lib/x.ts";
    assert_lookup("index", &files, path, "AnalyticsResponse", shown);
    files.push(same("packages/db.ts", "export const one = 1;\n"));
    assert_silent("packages/db.ts", &files);
}

#[test]
fn a_type_whose_members_are_not_certain_is_silent() {
    let b = "  b: number;\n";
    let both = |from: &str, to: &str| (T_AB.replace(from, to), T_A.replace(from, to));
    for (before, after) in [
        both("T {", "T extends V {"),
        both("  a:", "  [key: string]: unknown;\n  a:"),
        both("  a:", "  [one]: string;\n  a:"),
        both("  a:", "  (): void;\n  a:"),
        both("  a:", "  1: string;\n  a:"),
        // Moved to where it can't be seen.
        (T_AB.into(), T_A.replace("T {", "T extends V {")),
        (
            T_AB.into(),
            "export type T = V & {\n  a: string;\n};\n".into(),
        ),
        (
            T_AB.into(),
            format!("{T_A}export interface T {{\n  b: number;\n}}\n"),
        ),
        (
            T_AB.into(),
            format!("{T_A}export class T {{\n  b = 1;\n}}\n"),
        ),
        // Still there.
        (
            T_AB.into(),
            "export interface T {\n  b: number;\n  a: string;\n}\n".into(),
        ),
        (T_AB.into(), T_AB.replace(b, "  'b': number;\n")),
        (T_AB.into(), T_AB.replace(b, "  b?(): void;\n")),
        // Not a top-level type.
        (
            format!("declare module 'm' {{\n{T_AB}}}\n"),
            format!("declare module 'm' {{\n{T_A}}}\n"),
        ),
    ] {
        let what = format!("{before}{after}");
        assert_silent(&what, &[object("x.ts", &before, &after, T_USE)]);
    }
    let with = T_AB.replace("b:", "toString:");
    let f = object("x.ts", &with, T_A, "type U = T['toString'];");
    assert_silent("toString", &[f]);
    // The object around the member is not certain.
    let api = |s: &str| {
        api(s).replace(
            "  };\n  responses: never;",
            "  } & Extra;\n  responses: never;",
        )
    };
    let files = [
        object(
            API,
            &api("AnalyticsResponse"),
            &api("AnalyticsResponse_Output"),
            "",
        ),
        user(API_USER, API_IMPORT, API_USE),
    ];
    assert_silent("schemas & Extra", &files);
}

#[test]
fn a_lookup_that_is_not_of_the_lost_member_is_silent() {
    for added in [
        "type U = T['a'];",
        "type U = T['a' | 'b'];",
        "type U = V['b'];",
        "type U = ns.T['b'];",
        "type U = T[V];",
        "one(x['b']);",
        "one(T['b']);",
        "one(\"T['b']\");",
        "one(`T['b']`);",
        "// type U = T['b'];",
        "/** {@link T['b']} */\nfunction h() {}",
        // Shadowed.
        "function h<T>(x: T['b']) {}",
        "type U<T extends V> = T['b'];",
        "type U<V> = V extends (infer T)[] ? T['b'] : never;",
        "function h() {\n  type T = { 'b': 1 };\n  let x: T['b'];\n}",
        "namespace N {\n  export class T {}\n  type U = T['b'];\n}",
        // Its error is turned off.
        "// @ts-expect-error gone\ntype U = T['b'];",
        "// @ts-ignore\n// Why.\n\ntype U = T['b'];",
        "// @ts-nocheck\ntype U = T['b'];",
        "/* @ts-ignore */\ntype U = T['b'];",
        "/*\n  Why.\n  @ts-expect-error gone\n*/\ntype U = T['b'];",
        "/* @ts-expect-error\n  gone\n  for now */\ntype U = T['b'];",
        // Asked for first.
        "type U = 'b' extends keyof T ? T['b'] : never;",
        "type U = 'b' extends keyof T ? Array<T['b']> : never;",
    ] {
        assert_silent(added, &[object("x.ts", T_AB, T_A, added)]);
    }
}

#[test]
fn a_lookup_through_an_unclear_import_is_silent() {
    for import in [
        "import { T } from './other';",
        "import { V as T } from './k';",
        "import T from './k';",
        "import * as T from './k';",
        "import { default as T } from './k';",
        // A package, with one key.
        "import { T } from 'k';",
        "import { T } from '@/k';",
        "one();",
    ] {
        let files = [
            object("src/k.ts", T_AB, T_A, ""),
            user("src/u.ts", &format!("{import}\n"), T_USE),
        ];
        assert_silent(import, &files);
    }
    let import = "import { T } from './k';\n";
    for (what, from, to) in [
        ("not exported", "export ", ""),
        ("default export", "export ", "export default "),
    ] {
        let files = [
            object("k.ts", &T_AB.replace(from, to), &T_A.replace(from, to), ""),
            user("u.ts", import, T_USE),
        ];
        assert_silent(what, &files);
    }
    let files = [
        object("k.ts", T_AB, T_A, ""),
        same("barrel.ts", "export * from './k';\n"),
        user("u.ts", "import { T } from './barrel';\n", T_USE),
    ];
    assert_silent("relative barrel", &files);
    for import in [
        "import type { platformComponents } from '@octokit/openapi-types';\n",
        "import type { platformComponents } from 'types/api-types';\n",
        "import type { platformComponents } from 'api';\n",
        "import platformComponents from 'api-types';\n",
        "import * as platformComponents from 'api-types';\n",
        "import { default as platformComponents } from 'api-types';\n",
    ] {
        let mut files = real_case();
        files[1] = user(API_USER, import, API_USE);
        assert_silent(import, &files);
    }
    let private = |s: &str| api(s).replace("export interface components", "interface components");
    let mut files = real_case();
    files[0] = object(
        API,
        &private("AnalyticsResponse"),
        &private("AnalyticsResponse_Output"),
        "",
    );
    assert_silent("package, not exported", &files);
}

#[test]
fn a_broken_lookup_the_merge_did_not_cause_is_silent() {
    // The removing side has the lookup itself.
    let (before, after) = (format!("{T_AB}{T_USE}\n"), format!("{T_A}{T_USE}\n"));
    let added = "type W = T['b'];";
    assert_silent("same file", &[object("x.ts", &before, &after, added)]);
    let wrapped = T_USE.replace("'b'", "\n  'b'\n");
    let (before, after) = (format!("{T_AB}{wrapped}\n"), format!("{T_A}{wrapped}\n"));
    assert_silent("wrapped", &[object("x.ts", &before, &after, added)]);
    let import = "import { T } from './k';\n";
    let files = [
        object("k.ts", T_AB, T_A, added),
        user("u.ts", &format!("{import}{T_USE}\n"), ""),
    ];
    assert_silent("another file", &files);
    // Base already lacked the member.
    let after = T_A.replace("string", "number");
    assert_silent("base", &[object("x.ts", T_A, &after, T_USE)]);
}

#[test]
fn odd_lookups_do_not_panic() {
    let deep = format!("type U = T{};", "['b']".repeat(50));
    for added in [
        "type U = T[''];",
        "type U = T['\\x62'];",
        "type U = T['é'];",
    ] {
        assert_silent(added, &[object("x.ts", T_AB, T_A, added)]);
    }
    // Its innermost part is the lost member.
    let f = [object("x.ts", T_AB, T_A, &deep)];
    assert_lookup("deep", &f, "x.ts", "b", "T['b']");
    // Conflict markers in the declaring file.
    let f = object("x.ts", T_AB, T_A, T_USE);
    for side in SIDES {
        let (ours, theirs, merged) = f.sides(side);
        let marked = format!("{merged}<<<<<<< ours\none();\n=======\ntwo();\n>>>>>>> theirs\n");
        let found = check(Language::TypeScript, &f.base, ours, theirs, &marked);
        assert!(found.is_empty(), "{found:?}");
    }
}

// Task check-through-index-file: `T` is imported through index files that the
// merge did not change.

/// The merged tree: `files` are those the merge did not change.
struct MergedTree<'a> {
    files: &'a [(&'a str, &'a str)],
    changed: Vec<&'a str>,
    /// Listed, but can't be read.
    unreadable: &'a [&'a str],
}

impl RepoFiles for MergedTree<'_> {
    fn in_merged_tree(&self, paths: &[String]) -> Option<Vec<String>> {
        let there = |p: &&String| {
            self.files.iter().any(|(path, _)| path == p)
                || self.changed.contains(&p.as_str())
                || self.unreadable.contains(&p.as_str())
        };
        Some(paths.iter().filter(there).cloned().collect())
    }

    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        let text = |p: &String| self.files.iter().find(|(path, _)| path == p);
        paths
            .iter()
            .map(|p| text(p).map(|(_, text)| text.to_string()))
            .collect()
    }
}

/// The findings in both orders.
fn check_tree(
    files: &[File],
    unchanged: &[(&str, &str)],
    unreadable: &[&str],
) -> [Vec<Finding>; 2] {
    SIDES.map(|side| {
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
        let tree = MergedTree {
            files: unchanged,
            changed: files.iter().map(|f| f.path).collect(),
            unreadable,
        };
        check_merge_in(&versions, &tree)
    })
}

/// `types/k.d.ts` loses `T['b']`; `app/u.ts` adds a use of it.
fn through(import: &str) -> Vec<File> {
    vec![
        object("types/k.d.ts", T_AB, T_A, ""),
        user("app/u.ts", &format!("{import}\n"), T_USE),
    ]
}

fn assert_followed(what: &str, files: &[File], unchanged: &[(&str, &str)]) {
    for found in check_tree(files, unchanged, &[]) {
        assert_eq!(found.len(), 1, "{what}: {found:?}");
        assert_eq!(found[0].kind, FindingKind::BrokenReference, "{what}");
        assert_eq!(found[0].symbol, "b", "{what}");
        assert_eq!(found[0].path.as_deref(), Some("app/u.ts"), "{what}");
    }
}

fn assert_not_followed(what: &str, files: &[File], unchanged: &[(&str, &str)]) {
    for found in check_tree(files, unchanged, &[]) {
        assert!(found.is_empty(), "{what}: {found:?}");
    }
}

const FROM_T: &str = "import type { T } from '../types';";
const FROM_X: &str = "import type { X as T } from '../types';";
const INDEX: &str = "types/index.ts";
const STAR_K: &str = "export * from './k';\n";

#[test]
fn a_lookup_through_unchanged_index_files_is_reported() {
    for (import, unchanged) in [
        (FROM_T, vec![(INDEX, "export { T } from './k';\n")]),
        (FROM_X, vec![(INDEX, "export { T as X } from './k';\n")]),
        (FROM_X, vec![(INDEX, "export type { T as X } from './k';\n")]),
        (FROM_T, vec![(INDEX, STAR_K)]),
        (FROM_T, vec![("types/index.d.ts", STAR_K)]),
        // Import, then export.
        (
            FROM_T,
            vec![(INDEX, "import { T } from './k';\nexport { T };\n")],
        ),
        (
            FROM_X,
            vec![(INDEX, "import type { T as X } from './k';\nexport type { X };\n")],
        ),
        (
            FROM_X,
            vec![(INDEX, "import { T as Y } from './k';\nexport { Y as X };\n")],
        ),
        // Two steps.
        (
            FROM_X,
            vec![
                (INDEX, "export { Y as X } from './two';\n"),
                ("types/two.ts", "export { T as Y } from './k';\n"),
            ],
        ),
        (
            FROM_T,
            vec![(INDEX, "export * from './two';\n"), ("types/two.ts", STAR_K)],
        ),
        // The other `*` has no such name.
        (
            FROM_T,
            vec![
                (INDEX, "export * from './k';\nexport * from './other';\n"),
                ("types/other.ts", "export interface Other {}\n"),
            ],
        ),
        // A named export goes before a `*`.
        (
            FROM_T,
            vec![
                (INDEX, "export * from './other';\nexport { T } from './k';\n"),
                ("types/other.ts", "export interface T { b: 1 }\n"),
            ],
        ),
        // The index file declares other things too.
        (
            FROM_X,
            vec![(
                INDEX,
                "import type { T as X } from './k';\nexport interface A extends X {}\nexport type { X };\n",
            )],
        ),
    ] {
        assert_followed(&format!("{unchanged:?}"), &through(import), &unchanged);
    }
}

#[test]
fn a_lookup_through_index_files_that_are_not_certain_is_silent() {
    let long: Vec<(String, String)> = (0..6)
        .map(|i| {
            let path = match i {
                0 => INDEX.to_string(),
                i => format!("types/s{i}.ts"),
            };
            let next = if i == 5 { "k".into() } else { format!("s{}", i + 1) };
            (path, format!("export * from './{next}';\n"))
        })
        .collect();
    let long: Vec<(&str, &str)> = long.iter().map(|(p, t)| (&p[..], &t[..])).collect();
    // One file less is followed.
    let mut short = long.clone();
    short.remove(5);
    short[4].1 = STAR_K;
    assert_followed("five steps", &through(FROM_T), &short);

    let own_t = "export interface T { b: 1 }\n";
    let two = "export * from './k';\nexport * from './two';\n";
    for (what, unchanged) in [
        ("no such file", vec![]),
        ("six steps", long),
        (
            "a loop",
            vec![
                (INDEX, "export * from './two';\n"),
                ("types/two.ts", "export * from './index';\n"),
            ],
        ),
        (
            "a loop beside it",
            vec![(INDEX, two), ("types/two.ts", "export * from '.';\n")],
        ),
        ("a loop by itself", vec![(INDEX, "export { T } from '.';\n")]),
        ("two give it", vec![(INDEX, two), ("types/two.ts", own_t)]),
        (
            "two lead to it",
            vec![(INDEX, two), ("types/two.ts", STAR_K)],
        ),
        ("one of two is missing", vec![(INDEX, two)]),
        (
            "one of two is a package",
            vec![(INDEX, "export * from './k';\nexport * from 'k';\n")],
        ),
        ("its own", vec![(INDEX, own_t)]),
        (
            "its own, exported below",
            vec![(INDEX, "interface T { b: 1 }\nexport { T };\n")],
        ),
        ("another name", vec![(INDEX, "export { A as T } from './k';\n")]),
        ("not exported", vec![(INDEX, "import { T } from './k';\n")]),
        ("a namespace", vec![(INDEX, "export * as T from './k';\n")]),
        (
            "a syntax error",
            vec![(INDEX, "export * from './k';\nexport {{ = ;\n")],
        ),
        (
            "more members",
            vec![(
                INDEX,
                "export { T } from './k';\ndeclare module './k' { interface T { b: 1 } }\n",
            )],
        ),
        (
            "another file with the name of the folder",
            vec![(INDEX, STAR_K), ("types.ts", own_t)],
        ),
        (
            "a package.json",
            vec![(INDEX, STAR_K), ("types/package.json", "{}")],
        ),
    ] {
        assert_not_followed(what, &through(FROM_T), &unchanged);
    }
    for import in [
        "import T from '../types';",
        "import * as T from '../types';",
        "import { default as T } from '../types';",
        "import { T } from 'types';",
    ] {
        assert_not_followed(import, &through(import), &[(INDEX, STAR_K)]);
    }
    for found in check_tree(&through(FROM_T), &[], &[INDEX]) {
        assert!(found.is_empty(), "unreadable: {found:?}");
    }
    let half = [(INDEX, two)];
    for found in check_tree(&through(FROM_T), &half, &["types/two.ts"]) {
        assert!(found.is_empty(), "unreadable, second: {found:?}");
    }
    // Without the merged tree's list of files, as in the merge driver.
    for side in SIDES {
        let (found, _) = check_in(&through(FROM_T), &[(INDEX, STAR_K)], side, None);
        assert!(found.is_empty(), "no list: {found:?}");
    }
}

#[test]
fn an_index_file_that_leads_to_a_file_of_the_merge() {
    // Beside `T`, a changed file without a `T`, and one with its own.
    let index = [(INDEX, "export * from './k';\nexport * from './two';\n")];
    let mut files = through(FROM_T);
    files.push(object("types/two.ts", "one();\n", "two();\n", ""));
    assert_followed("no T", &files, &index);
    files.pop();
    let own = "export class T { b = 1 }\n";
    files.push(object("types/two.ts", own, &own.replace('1', "2"), ""));
    assert_not_followed("own T", &files, &index);
    // A changed file on the way is not followed.
    let mut files = through(FROM_T);
    files.push(object("types/two.ts", STAR_K, &format!("one();\n{STAR_K}"), ""));
    let index = [(INDEX, "export * from './two';\n")];
    assert_not_followed("changed", &files, &index);
    // The type still has the member, or never had it.
    let mut files = through(FROM_T);
    files[0] = object("types/k.d.ts", T_AB, &format!("{T_AB}one();\n"), "");
    assert_not_followed("kept", &files, &[(INDEX, STAR_K)]);
}

#[test]
fn a_tsconfig_path_to_an_index_file_is_followed() {
    const CONFIG: &str = r##"{"compilerOptions": {"paths": {"#t": ["./types"], "#x/*": ["./types/*"]}}}"##;
    let star = (INDEX, STAR_K);
    let files = |source: &str| through(&format!("import {{ T }} from '{source}';"));
    let config = ("tsconfig.json", CONFIG);
    assert_followed("exact", &files("#t"), &[star, config]);
    assert_followed("wildcard", &files("#x/index"), &[star, config]);
    let extends = ("app/tsconfig.json", r#"{"extends": "../tsconfig.json"}"#);
    assert_followed("extends", &files("#t"), &[star, config, extends]);

    let package = ("app/tsconfig.json", r#"{"extends": "@a/config/x.json"}"#);
    let near = ("app/tsconfig.json", "{}");
    for (what, unchanged) in [
        ("no config", vec![star]),
        ("a config nearer by", vec![star, config, near]),
        ("an unknown config", vec![star, config, package]),
        ("not JSON", vec![star, ("tsconfig.json", "{")]),
        ("no index", vec![config]),
    ] {
        assert_not_followed(what, &files("#t"), &unchanged);
    }
    assert_not_followed("no such path", &files("#other"), &[star, config]);
    let mut changed = files("#t");
    changed.push(object("tsconfig.json", CONFIG, &format!("{CONFIG} "), ""));
    assert_not_followed("a changed config", &changed, &[star]);
}

/// supabase's `platform.d.ts` is over the 1 MiB that the other checks read.
#[test]
fn a_member_lost_by_a_large_types_file_is_reported() {
    let pad = format!("export type Pad = {{\n{}}};\n", "  a: string;\n".repeat(90_000));
    let shown = "platformComponents['schemas']['AnalyticsResponse']";
    let (before, after) = (api("AnalyticsResponse"), api("AnalyticsResponse_Output"));
    let large = |after: &str| {
        // As in the real case, the merge is below the limit.
        vec![
            object(API, &format!("{before}{pad}"), after, ""),
            user(API_USER, API_IMPORT, API_USE),
        ]
    };
    assert_lookup("large", &large(&after), API_USER, "AnalyticsResponse", shown);
    // It still names the member somewhere, or can't be read.
    for text in ["type Old = AnalyticsResponse;\n", "type = {{ ;\n"] {
        assert_silent(text, &large(&format!("{after}{text}")));
    }
}

/// The real test file has `importOriginal<typeof import('common')>()`, which
/// the parser reads on a second try.
#[test]
fn a_lookup_in_a_file_with_an_import_type_as_an_argument_is_reported() {
    let shown = "platformComponents['schemas']['AnalyticsResponse']";
    let with = |line: &str| {
        let mut files = real_case();
        let added = format!("{API_USE}\n{line}");
        files[1] = user(API_USER, API_IMPORT, &added);
        files
    };
    for line in [
        "const a = await f<typeof import('common')>();",
        "const a = f<typeof import(\n  \"common\"\n)>();",
        "const é = [f<typeof import('a')>(), f<typeof import('é')>()];",
        "const a = f<typeof import('common').b>();",
        "const a = f<import('common').T>();",
    ] {
        assert_lookup(line, &with(line), API_USER, "AnalyticsResponse", shown);
    }
    for line in [
        // Not valid TypeScript.
        "const a = f<typeof import(common)>();",
        "const a = f<typeof import('common')>(;",
        "const a = f<typeof import(",
        // Read, and it has the member.
        "f<typeof import('a')>();\ntype P = { schemas: { AnalyticsResponse: 1 } };",
    ] {
        assert_silent(line, &with(line));
    }
    // Other files like it don't hide the finding, but one that has a lookup on
    // the removing side does.
    let mut files = real_case();
    let other = "const a = f<typeof import('common')>();\n";
    files.push(object("a.ts", other, &format!("{other}one();\n"), ""));
    assert_lookup("other", &files, API_USER, "AnalyticsResponse", shown);
    files.pop();
    let kept = format!("{other}type R = X['schemas']['AnalyticsResponse'];\n");
    files.push(object("a.ts", other, &kept, ""));
    assert_silent("kept", &files);
}
