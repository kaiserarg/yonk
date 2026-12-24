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
