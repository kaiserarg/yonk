//! Bead yonk-1lp83.392: one side makes a property `readonly` in a TypeScript
//! interface written on one line and the other adds a write to it. Git merges
//! both cleanly. Every case checks git's own merged text, with the changing
//! side on either side.

use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::parse::parse_entities;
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
        "yonk-readonly-ecma-one-line-{}-{}",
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
#[derive(Debug)]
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

/// Exactly these findings, each a symbol, what was made of it and the write to
/// it in the file at `path`, in both orders.
fn assert_all_broken_in(files: &[File], path: &str, want: &[(&str, &str, &str)]) {
    for side in SIDES {
        let found = check_files(files, side);
        assert_eq!(found.len(), want.len(), "({side:?}) {found:?}\n{files:#?}");
        let (x, y) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        for (f, (symbol, made, write)) in found.iter().zip(want) {
            // Any kind but `BothEdited` makes `yonk check` exit 2.
            assert_eq!(f.kind, FindingKind::MissingField, "{files:#?}");
            assert_eq!(f.symbol, *symbol, "{files:#?}");
            assert_eq!(f.side, Some(side), "{files:#?}");
            assert_eq!(f.path.as_deref(), Some(path), "{files:#?}");
            let want = format!("{x} made `{symbol}` {made}, but {y} added `{write}`");
            assert_eq!(f.message, want, "{files:#?}");
        }
    }
}

/// Exactly one finding, for `K.n` in the file at `path`.
fn assert_broken_in(files: &[File], path: &str, write: &str) {
    assert_all_broken_in(files, path, &[("K.n", "readonly", write)]);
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

const BEFORE: &str = "export interface K { n: number }\n";
const AFTER: &str = "export interface K { readonly n: number }\n";
const USER_BASE: &str = "import { K } from \"./a\";\n\nexport const z = 1;\n";

/// `a.ts`, which one side changes.
fn home(before: &str, after: &str) -> File {
    file("a.ts", before, after, before)
}

/// `b.ts` with a function that does `write`.
fn using(write: &str) -> String {
    format!("{USER_BASE}\nexport function f(k: K) {{\n  {write};\n}}\n")
}

/// `b.ts`, to which the other side adds `write`.
fn user(write: &str) -> File {
    file("b.ts", USER_BASE, USER_BASE, &using(write))
}

/// An interface with these members on one line.
fn line(members: &str) -> String {
    format!("export interface K {{ {members} }}\n")
}

/// One side changes the members of the interface, the other adds `write`.
fn members(before: &str, after: &str, write: &str) -> [File; 2] {
    [home(&line(before), &line(after)), user(write)]
}

#[test]
fn the_smallest_cases_are_reported() {
    for write in ["k.n = 2", "k.n++"] {
        assert_broken_in(&[home(BEFORE, AFTER), user(write)], "b.ts", write);
    }
}

#[test]
fn every_shape_of_the_line_is_reported() {
    for (before, after) in [
        ("m: string; n: number", "m: string; readonly n: number"),
        ("n: number; m: string;", "readonly n: number; m: string;"),
        ("m: string, n: number", "m: string, readonly n: number"),
        // Another one was `readonly` already, or became so too.
        (
            "readonly m: string; n: number",
            "readonly m: string; readonly n: number",
        ),
        (
            "m: string; n: number",
            "readonly m: string; readonly n: number",
        ),
        ("n: number; f(): void", "readonly n: number; f(): void"),
    ] {
        assert_broken_in(&members(before, after, "k.n = 2"), "b.ts", "k.n = 2");
    }
}

#[test]
fn a_write_in_the_file_of_the_interface_is_reported() {
    let hidden = |text: &str| text.replace("export ", "");
    let (before, after) = (hidden(BEFORE), hidden(AFTER));
    let files = [file(
        "a.ts",
        &format!("{before}{PADS}"),
        &format!("{after}{PADS}"),
        &format!("{before}{PADS}\nfunction f(k: K) {{\n  k.n = 2;\n}}\n"),
    )];
    assert_broken_in(&files, "a.ts", "k.n = 2");
}

#[test]
fn a_default_export_is_reported() {
    let default = |text: &str| text.replace("export ", "export default ");
    let import = |text: &str| text.replace("{ K }", "K");
    let base = import(USER_BASE);
    let files = [
        home(&default(BEFORE), &default(AFTER)),
        file("b.ts", &base, &base, &import(&using("k.n = 2"))),
    ];
    assert_broken_in(&files, "b.ts", "k.n = 2");
}

#[test]
fn a_delete_of_an_optional_property_is_reported() {
    let files = members("n?: number", "readonly n?: number", "delete k.n");
    assert_broken_in(&files, "b.ts", "delete k.n");
    // Without the `?` it is an error already.
    assert_silent(&[home(BEFORE, AFTER), user("delete k.n")]);
}

#[test]
fn both_changes_to_an_array_are_reported() {
    let files = members(
        "a: number[]",
        "readonly a: readonly number[]",
        "k.a = [];\n  k.a.push(1)",
    );
    // Findings are sorted by message.
    let want = [
        ("K.a", "a readonly array", "k.a.push(1)"),
        ("K.a", "readonly", "k.a = []"),
    ];
    assert_all_broken_in(&files, "b.ts", &want);
}

#[test]
fn a_generic_or_extending_interface_is_silent() {
    for head in ["interface K<T>", "interface K extends B"] {
        let change = |text: &str| text.replace("interface K", head);
        assert_silent(&[home(&change(BEFORE), &change(AFTER)), user("k.n = 2")]);
    }
    // One that is extended, in its own file or in the using one.
    let extended = "\ninterface L extends K { n: number }\n";
    let change = |text: &str| format!("{text}{extended}");
    assert_silent(&[home(&change(BEFORE), &change(AFTER)), user("k.n = 2")]);
    let text = change(&using("k.n = 2"));
    let user = file("b.ts", USER_BASE, USER_BASE, &text);
    assert_silent(&[home(BEFORE, AFTER), user]);
}

#[test]
fn two_properties_of_the_same_name_are_silent() {
    for (before, after) in [
        ("n: number; n: number", "readonly n: number; n: number"),
        ("n: number; n: number", "n: number; readonly n: number"),
        (
            "n: number; n: number",
            "readonly n: number; readonly n: number",
        ),
        ("n: number; n(): void", "readonly n: number; n(): void"),
        // A name in quotes is the same name.
        ("n: number; 'n': number", "readonly n: number; 'n': number"),
        (
            "n: number; \"n\": number",
            "readonly n: number; \"n\": number",
        ),
        (
            "n: number; ['n']: number",
            "readonly n: number; ['n']: number",
        ),
    ] {
        assert_silent(&members(before, after, "k.n = 2"));
    }
}

#[test]
fn a_use_that_was_already_broken_is_silent() {
    // The side that made it `readonly` has such a write of its own.
    let old = using("k.n = 3");
    let other = file("c.ts", &old, &old, &old);
    assert_silent(&[home(BEFORE, AFTER), user("k.n = 2"), other]);
    let added = file("c.ts", "", &old, "");
    assert_silent(&[home(BEFORE, AFTER), user("k.n = 2"), added]);
    // It was `readonly` in base, also when another one became so.
    assert_silent(&[home(AFTER, AFTER), user("k.n = 2")]);
    let files = members(
        "readonly n: number; m: number",
        "readonly n: number; readonly m: number",
        "k.n = 2",
    );
    assert_silent(&files);
}

#[test]
fn the_same_code_on_one_side_only_is_silent() {
    let text = using("k.n = 2");
    let text = text.as_str();
    // Both changes on one side.
    assert_silent(&[
        home(BEFORE, AFTER),
        file("b.ts", USER_BASE, text, USER_BASE),
    ]);
    assert_silent(&[file("a.ts", BEFORE, BEFORE, AFTER), user("k.n = 2")]);
    // The write is in base, or both sides added it.
    assert_silent(&[home(BEFORE, AFTER), file("b.ts", text, text, text)]);
    assert_silent(&[home(BEFORE, AFTER), file("b.ts", USER_BASE, text, text)]);
}

#[test]
fn what_is_unclear_or_no_such_change_is_silent() {
    for (before, after, write) in [
        // Another property became `readonly`, or only the type did.
        (
            "n: number; m: number",
            "n: number; readonly m: number",
            "k.n = 2",
        ),
        ("n: number[]", "n: readonly number[]", "k.n = []"),
        ("n: number", "/* readonly */ n: number", "k.n = 2"),
        ("n: number", "n: number /* readonly n */", "k.n = 2"),
        ("'n': number", "readonly 'n': number", "k.n = 2"),
        // Known limit: another `readonly` went away in the same change.
        (
            "readonly m: number; n: number",
            "m: number; readonly n: number",
            "k.n = 2",
        ),
    ] {
        assert_silent(&members(before, after, write));
    }
    let alias = |text: &str| text.replace("interface K", "type K =");
    assert_silent(&[home(&alias(BEFORE), &alias(AFTER)), user("k.n = 2")]);
    let ignored = user("// @ts-ignore\n  k.n = 2");
    assert_silent(&[home(BEFORE, AFTER), ignored]);
    // Known limit: the side that made it `readonly` also split the line.
    let split = "export interface K {\n  readonly n: number;\n}\n";
    assert_silent(&[home(BEFORE, split), user("k.n = 2")]);
}
