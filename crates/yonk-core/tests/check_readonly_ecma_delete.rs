//! Bead yonk-1lp83.135: one side makes a TypeScript property `readonly` and the
//! other adds a `delete` of it. Git merges both cleanly. Every case checks git's
//! own merged text, with the changing side on either side.

use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::parse::parse_entities;
use yonk_core::Language;

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// `git merge-file -p`, which must merge cleanly.
fn git_merge(base: &str, ours: &str, theirs: &str) -> String {
    // Git has nothing to decide; most files here change on one side only.
    if ours == base || ours == theirs {
        return theirs.to_string();
    }
    if theirs == base {
        return ours.to_string();
    }
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "yonk-readonly-ecma-delete-{}-{}",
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

/// One file: base, the side that makes it readonly, the side that writes it.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    making: String,
    using: String,
}

fn file(path: &'static str, base: &str, making: &str, using: &str) -> File {
    File {
        path,
        base: base.to_string(),
        making: making.to_string(),
        using: using.to_string(),
    }
}

/// `a.ts`, which one side changes.
fn home(before: &str, after: &str) -> File {
    file("a.ts", before, after, before)
}

/// `u.ts`, which only the writing side changes.
fn user(text: &str) -> File {
    file("u.ts", U, U, text)
}

fn check_files(files: &[File], side: MergeSide) -> Vec<Finding> {
    let sides: Vec<_> = files
        .iter()
        .map(|f| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.making, &f.using),
                MergeSide::Theirs => (&f.using, &f.making),
            };
            (ours, theirs, git_merge(&f.base, ours, theirs))
        })
        .collect();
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

/// Exactly one finding, for `K.n` in the file at `path`, in both orders.
fn assert_broken_in(files: &[File], path: &str, write: &str) {
    for side in SIDES {
        let what = &files.last().unwrap().using;
        let found = check_files(files, side);
        assert_eq!(found.len(), 1, "({side:?}) {found:?}\n{what}");
        let f = &found[0];
        // Any kind but `BothEdited` makes `yonk check` exit 2.
        assert_eq!(f.kind, FindingKind::MissingField, "{what}");
        assert_eq!(f.symbol, "K.n", "{what}");
        assert_eq!(f.side, Some(side), "{what}");
        assert_eq!(f.path.as_deref(), Some(path), "{what}");
        let (x, y) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = format!("{x} made `K.n` readonly, but {y} added `{write}`");
        assert_eq!(f.message, want, "{what}");
    }
}

/// No finding in either order, whatever the files hold.
fn assert_none(files: &[File]) {
    for side in SIDES {
        let found = check_files(files, side);
        let what: Vec<_> = files.iter().map(|f| &f.using).collect();
        assert!(found.is_empty(), "({side:?}) {found:?}\n{what:#?}");
    }
}

/// [`assert_none`], and not because a file can't be read.
fn assert_silent(files: &[File]) {
    for f in files {
        let lang = Language::from_path(Path::new(f.path)).unwrap();
        for text in [&f.base, &f.making, &f.using] {
            assert!(parse_entities(lang, text).is_ok(), "{text}");
        }
    }
    assert_none(files);
}

const U: &str = "export const u = 0;\n";
const BEFORE: &str = "export interface K {\n  n?: number;\n}\n";
const AFTER: &str = "export interface K {\n  readonly n?: number;\n}\n";
const USER: &str = "import { K } from './a';\nexport function g(k: K) {\n  delete k.n;\n}\n";

/// The interface, and a user with this text after its import.
fn adds(text: &str) -> Vec<File> {
    let text = format!("import {{ K }} from './a';\n{text}\n");
    vec![home(BEFORE, AFTER), user(&text)]
}

/// [`adds`] of a function of `k` with this body.
fn body(statements: &str) -> Vec<File> {
    adds(&format!(
        "export function g(k: K, l: any) {{\n  {statements}\n}}"
    ))
}

/// A class with the property `field`, and `members` well after it.
fn class(field: &str, members: &str) -> String {
    format!("export class K {{\n  {field};\n\n  pad1() {{\n    one();\n  }}\n\n  pad2() {{\n    two();\n  }}\n{members}}}\n")
}

/// One side makes the property of the class `readonly`, the other adds `members`.
fn own(members: &str) -> Vec<File> {
    vec![file(
        "a.ts",
        &class("n?: number", ""),
        &class("readonly n?: number", ""),
        &class("n?: number", members),
    )]
}

#[test]
fn the_smallest_case_is_reported() {
    // Kind, symbol, path and the message that names both changes; the kind makes
    // `yonk check` exit 2.
    assert_broken_in(&[home(BEFORE, AFTER), user(USER)], "u.ts", "delete k.n");
}

#[test]
fn every_way_to_write_the_delete_is_reported() {
    for (statement, write) in [
        ("delete (k.n);", "delete (k.n)"),
        ("if (k.n) {\n    delete k.n;\n  }", "delete k.n"),
        ("return delete k.n;", "delete k.n"),
    ] {
        assert_broken_in(&body(statement), "u.ts", write);
    }
    for text in [
        "export const g = (k: K) => delete k.n;",
        "export function g(l: any) {\n  const k: K = l;\n  delete k.n;\n}",
    ] {
        assert_broken_in(&adds(text), "u.ts", "delete k.n");
    }
}

#[test]
fn every_way_to_declare_the_property_is_reported() {
    let parameter = |p: &str| format!("export class K {{\n  constructor({p}) {{}}\n}}\n");
    for (before, after) in [
        (class("n?: number", ""), class("readonly n?: number", "")),
        (parameter("public n?: number"), parameter("public readonly n?: number")),
        // The `readonly` side also drops the `?`.
        (BEFORE.to_string(), AFTER.replace('?', "")),
    ] {
        assert_broken_in(&[home(&before, &after), user(USER)], "u.ts", "delete k.n");
    }
    let method = "\n  b() {\n    delete this.n;\n  }\n";
    assert_broken_in(&own(method), "a.ts", "delete this.n");
}

#[test]
fn a_receiver_with_no_written_type_is_silent() {
    for text in [
        "export const g = (k) => {\n  delete k.n;\n};\nexport type V = K;",
        "export const g = (k: any) => {\n  delete k.n;\n};\nexport type V = K;",
        "const k = make<K>();\ndelete k.n;",
    ] {
        assert_silent(&adds(text));
    }
}

#[test]
fn a_suppressed_error_is_silent() {
    for comment in ["@ts-ignore", "@ts-expect-error"] {
        assert_silent(&body(&format!("// {comment}\n  delete k.n;")));
    }
    let nocheck = format!("// @ts-nocheck\n{USER}");
    assert_silent(&[home(BEFORE, AFTER), user(&nocheck)]);
}

#[test]
fn a_javascript_file_is_silent() {
    let text =
        "/** @param {import('./a').K} k */\nexport function g(k) {\n  delete k.n;\n}\n";
    assert_silent(&[home(BEFORE, AFTER), file("u.js", U, U, text)]);
}

#[test]
fn what_is_unclear_or_no_delete_of_the_property_is_silent() {
    for statement in [
        // Errors of their own, or a form the check doesn't read.
        "delete k.n!;",
        "delete (k.n!);",
        "delete (k.n)!;",
        "delete k?.n;",
        "delete k[\"n\"];",
        "delete k[l];",
        "delete k.m;",
        "delete k.n.x;",
        "delete l[k.n];",
        "void k.n;",
        "typeof k.n;",
        "k = l;\n  delete k.n;",
        "if (k instanceof L) {\n    delete k.n;\n  }",
        "if (isL(k)) delete k.n;",
    ] {
        assert_silent(&body(statement));
    }
    assert_silent(&own("\n  constructor() {\n    delete this.n;\n  }\n"));
}

/// Strict TypeScript rejects the delete before the merge.
#[test]
fn a_delete_of_a_property_that_is_not_optional_is_silent() {
    for of in ["n: number", "n: number | undefined"] {
        let text = |readonly: &str| format!("export interface K {{\n  {readonly}{of};\n}}\n");
        let home = home(&text(""), &text("readonly "));
        assert_silent(&[home.clone(), user(USER)]);
        let write = USER.replace("delete k.n", "k.n = 2");
        assert_broken_in(&[home.clone(), user(&write)], "u.ts", "k.n = 2");
        // Beside such a delete, the write is still the one to report.
        let both = USER.replace("delete k.n;", "delete k.n;\n  k.n = 2;");
        assert_broken_in(&[home, user(&both)], "u.ts", "k.n = 2");
    }
    // Only the `readonly` side made it optional.
    let required = BEFORE.replace('?', "");
    assert_silent(&[home(&required, AFTER), user(USER)]);
}

#[test]
fn what_the_merge_did_not_break_is_silent() {
    // Only one side changes anything.
    assert_silent(&[home(BEFORE, AFTER), file("u.ts", U, USER, U)]);
    assert_silent(&[file("a.ts", BEFORE, BEFORE, AFTER), user(USER)]);
    // The delete is in base, or on both sides.
    assert_silent(&[home(BEFORE, AFTER), file("u.ts", USER, USER, USER)]);
    assert_silent(&[home(BEFORE, AFTER), file("u.ts", U, USER, USER)]);
    // The property was `readonly` already.
    assert_silent(&[home(AFTER, AFTER), user(USER)]);
    // The other side only adds a type to an old delete.
    let untyped = USER.replace("(k: K)", "(k)");
    assert_silent(&[home(BEFORE, AFTER), file("u.ts", &untyped, &untyped, USER)]);
}

#[test]
fn a_readonly_side_with_a_delete_of_its_own_is_silent() {
    let other = file("c.ts", USER, USER, USER);
    for write in ["delete k.n", "k.n = 2"] {
        let using = user(&USER.replace("delete k.n", write));
        assert_broken_in(&[home(BEFORE, AFTER), using.clone()], "u.ts", write);
        assert_silent(&[home(BEFORE, AFTER), using, other.clone()]);
    }
}
