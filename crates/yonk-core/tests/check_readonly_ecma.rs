//! Bead yonk-jls5j: one side makes a TypeScript property `readonly` and the
//! other adds a write to it. Git merges both cleanly. Every case checks git's
//! own merged text, with the changing side on either side.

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

const BEFORE: &str = "export class K {\n  n = 1;\n}\n";
const AFTER: &str = "export class K {\n  readonly n = 1;\n}\n";
const USER: &str =
    "import { K } from \"./k\";\n\nexport function f(k: K) {\n  k.n = 2;\n}\n";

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
        "yonk-readonly-ecma-{}-{}",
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

/// `k.ts`, which one side changes.
fn home(before: &str, after: &str) -> File {
    file("k.ts", before, after, before)
}

/// `b.ts`, which only the writing side adds.
fn user(text: &str) -> File {
    file("b.ts", "", "", text)
}

/// The class of the bead's case, and a user that imports it.
fn adds(text: &str) -> Vec<File> {
    let text = format!("import {{ K }} from \"./k\";\n\n{text}\n");
    vec![home(BEFORE, AFTER), user(&text)]
}

/// [`adds`] of a function of `k` with this body.
fn body(statements: &str) -> Vec<File> {
    adds(&format!(
        "export function f(k: K, l: any) {{\n  {statements}\n}}"
    ))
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

fn assert_broken(files: &[File], write: &str) {
    assert_broken_in(files, "b.ts", write);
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

#[test]
fn the_smallest_case_is_reported() {
    assert_broken(&[home(BEFORE, AFTER), user(USER)], "k.n = 2");
}

#[test]
fn every_kind_of_write_is_reported() {
    for write in ["k.n = 2", "k.n += 1", "k.n ??= 1", "k.n++", "--k.n", "(k.n) = 2"] {
        assert_broken(&body(&format!("{write};")), write);
    }
    assert_broken(&body("k.n = 2;\n  k.n = 3;"), "k.n = 2");
    let long = format!("k.n = {}", "1 + ".repeat(30) + "1");
    let cut = format!("{}...", &long[..60]);
    assert_broken(&body(&format!("{long};")), &cut);
}

#[test]
fn every_way_to_write_the_receiver_is_reported() {
    for text in [
        "const k: K = make();\nk.n = 2;",
        "export let k: K = make();\nk.n = 2;",
        "export const f = (k?: K) => {\n  if (k) k.n = 2;\n};",
        "class V {\n  f(k: K) {\n    return () => (k.n = 2);\n  }\n}",
        "function f(k: K) {\n  if (k !== null && k.n > 1) {\n    k.n = 2;\n  }\n  save(k);\n}",
        "function f(k: K) {\n  k.save();\n  k.n = 2;\n}",
    ] {
        assert_broken(&adds(text), "k.n = 2");
    }
    for import in [
        "import { K as V } from './k';\n\nexport const f = (k: V) => (k.n = 2);\n",
        "import type { K } from './k';\n\nexport const f = (k: K) => (k.n = 2);\n",
        "import { K } from './k.js';\n\nexport const f = (k: K) => (k.n = 2);\n",
    ] {
        assert_broken(&[home(BEFORE, AFTER), user(import)], "k.n = 2");
    }
}

#[test]
fn a_write_in_the_file_of_the_class_is_reported() {
    let added = "\nexport function f(k: K) {\n  k.n = 2;\n}\n";
    let files = [file(
        "k.ts",
        &format!("{BEFORE}{PADS}"),
        &format!("{AFTER}{PADS}"),
        &format!("{BEFORE}{PADS}{added}"),
    )];
    assert_broken_in(&files, "k.ts", "k.n = 2");
}

fn with_constructor(parameters: &str) -> String {
    format!("export class K {{\n  constructor({parameters}) {{}}\n}}\n")
}

#[test]
fn a_parameter_property_that_became_readonly_is_reported() {
    for (before, after) in [
        ("public n: number", "public readonly n: number"),
        ("a: string, public n = 1", "a: string, readonly n = 1"),
    ] {
        let home = home(&with_constructor(before), &with_constructor(after));
        assert_broken(&[home, user(USER)], "k.n = 2");
    }
}

#[test]
fn a_parameter_property_that_is_not_readonly_is_silent() {
    for (before, after) in [
        ("public n: number", "public n: number | string"),
        // Another one became `readonly`.
        ("public n: number, public m: number", "public n: number, public readonly m: number"),
        // A parameter that is no property, and ones that are not public.
        ("n: number, public m: number", "n: number, public readonly m: number"),
        ("private n: number", "private readonly n: number"),
        ("protected n: number", "protected readonly n: number"),
    ] {
        let home = home(&with_constructor(before), &with_constructor(after));
        assert_silent(&[home, user(USER)]);
    }
}

#[test]
fn a_write_through_this_in_the_constructor_is_silent() {
    let class = |readonly: &str, write: &str| {
        format!("export class K {{\n  {readonly}n = 1;\n{PADS_IN_CLASS}\n  constructor() {{\n    log();\n{write}  }}\n}}\n")
    };
    let files = [file(
        "k.ts",
        &class("", ""),
        &class("readonly ", ""),
        &class("", "    this.n = 2;\n"),
    )];
    assert_silent(&files);
}

/// Keeps the hunks inside a class apart.
const PADS_IN_CLASS: &str = "\n  pad1() {\n    one();\n  }\n\n  pad2() {\n    two();\n  }\n";

#[test]
fn a_member_of_the_same_name_elsewhere_is_silent() {
    for text in [
        "class W {\n  n = 1;\n}\nexport const f = (w: W, k: K) => (w.n = 2);",
        "interface W {\n  n: number;\n}\nexport const f = (w: W, k: K) => (w.n = 2);",
        "export const f = (k: K, w: any) => (w.k.n = 2);",
    ] {
        assert_silent(&adds(text));
    }
    // A class of the same name from another module, or an unknown one.
    for import in ["'./w'", "'k'", "'@/k'", "'./index'"] {
        let text = USER.replace("\"./k\"", import);
        assert_silent(&[home(BEFORE, AFTER), file("w.ts", "", "", BEFORE), user(&text)]);
    }
}

#[test]
fn a_receiver_with_no_written_type_is_silent() {
    for text in [
        "export const f = (k) => (k.n = 2);\nnew K();",
        "const k = new K();\nk.n = 2;",
        "const k = make<K>();\nk.n = 2;",
        "make().n = 2;\nnew K();",
    ] {
        assert_silent(&adds(text));
    }
}

#[test]
fn what_is_no_write_to_the_property_is_silent() {
    for statement in [
        "return k.n;",
        "l = k.n;",
        "l[k.n] = 2;",
        "k.n.m = 2;",
        "k.m = 2;",
        "(k as any).n = 2;",
        "// k.n = 2;",
        "l('k.n = 2');",
    ] {
        assert_silent(&body(statement));
    }
}

#[test]
fn a_receiver_that_may_be_something_else_is_silent() {
    for statement in [
        "l.map((k) => (k.n = 2));",
        "l.map(({ k }) => (k.n = 2));",
        "{\n    const k = l();\n    k.n = 2;\n  }",
        "for (const k of l) k.n = 2;",
        "k = l;\n  k.n = 2;",
    ] {
        assert_silent(&body(statement));
    }
    for text in [
        "export const f = (k: Partial<K>) => (k.n = 2);",
        "export const f = (k: K | W) => (k.n = 2);",
        "export const f = (k: Writable<K>) => (k.n = 2);",
        "export function f<K>(k: K) {\n  k.n = 2;\n}",
        "var k: K = make();\nk.n = 2;",
    ] {
        assert_silent(&adds(text));
    }
}

/// A subclass may make the property writable again.
#[test]
fn a_receiver_that_may_be_narrowed_is_silent() {
    for statement in [
        "if (k instanceof L) {\n    k.n = 2;\n  }",
        "if (!(k instanceof L)) return;\n  k.n = 2;",
        "if (isL(k)) k.n = 2;",
        "isL(k) && (k.n = 2);",
        "const ok = l.isL(k);\n  if (ok) k.n = 2;",
        "assertL(k);\n  k.n = 2;",
        "if (k === l) k.n = 2;",
        "if (k.constructor === L) k.n = 2;",
    ] {
        assert_silent(&body(statement));
    }
    // A method of the class itself may be the guard.
    let used = user(&USER.replace("k.n = 2", "if (k.isL()) k.n = 2"));
    let guard = |text: &str| text.replace("n = 1;", "n = 1;\n  isL(): this is L {\n    return l();\n  }");
    assert_silent(&[home(&guard(BEFORE), &guard(AFTER)), used.clone()]);
    let inherits = |text: &str| text.replace("class K", "class K extends B");
    assert_silent(&[home(&inherits(BEFORE), &inherits(AFTER)), used.clone()]);
    assert_broken(&[home(BEFORE, AFTER), used], "k.n = 2");
}

#[test]
fn a_property_that_cannot_be_judged_is_silent() {
    let class = |member: &str| format!("export class K {{\n  {member}\n}}\n");
    for (before, after) in [
        ("static n = 1;", "static readonly n = 1;"),
        ("private n = 1;", "private readonly n = 1;"),
        ("protected n = 1;", "protected readonly n = 1;"),
        ("@dec n = 1;", "@dec readonly n = 1;"),
        ("'n' = 1;", "readonly 'n' = 1;"),
        ("n = 1;\n  static n = 2;", "readonly n = 1;\n  static n = 2;"),
        // It was `readonly` before, or still isn't.
        ("readonly n = 1;", "readonly n = 3;"),
        ("n = 1;", "n = 3; // readonly"),
        ("n = 1;\n  m = 1;", "n = 1;\n  readonly m = 1;"),
    ] {
        assert_silent(&[home(&class(before), &class(after)), user(USER)]);
    }
    let interface = |text: &str| text.replace("class", "interface").replace(" = 1", ": number");
    assert_silent(&[home(&interface(BEFORE), &interface(AFTER)), user(USER)]);
    // The class is not exported by its name, or something else shares it.
    let hidden = |text: &str| text.replace("export ", "");
    assert_silent(&[home(&hidden(BEFORE), &hidden(AFTER)), user(USER)]);
    let twin = |text: &str| format!("{text}\nexport interface K {{\n  m: number;\n}}\n");
    assert_silent(&[home(&twin(BEFORE), &twin(AFTER)), user(USER)]);
}

#[test]
fn a_suppressed_error_is_silent() {
    for comment in ["@ts-ignore", "@ts-expect-error"] {
        assert_silent(&body(&format!("// {comment}\n  k.n = 2;")));
    }
    let nocheck = format!("// @ts-nocheck\n{USER}");
    assert_silent(&[home(BEFORE, AFTER), user(&nocheck)]);
}

#[test]
fn a_file_that_does_not_parse_is_silent() {
    let broken = "\nfunction (((\n";
    assert_none(&[home(BEFORE, AFTER), user(&format!("{USER}{broken}"))]);
    let home = home(&format!("{BEFORE}{broken}"), &format!("{AFTER}{broken}"));
    assert_none(&[home, user(USER)]);
}

#[test]
fn what_the_merge_did_not_break_is_silent() {
    // Only one side changes anything.
    assert_silent(&[home(BEFORE, AFTER), file("b.ts", "", USER, "")]);
    assert_silent(&[file("k.ts", BEFORE, BEFORE, AFTER), user(USER)]);
    // Broken before the merge: the write is in base, or on both sides.
    assert_silent(&[home(BEFORE, AFTER), file("b.ts", USER, USER, USER)]);
    assert_silent(&[home(BEFORE, AFTER), file("b.ts", "", USER, USER)]);
    // That side has another such write already.
    let old = USER.replace("k.n = 2", "k.n = 3");
    let other = file("c.ts", &old, &old, &old);
    assert_silent(&[home(BEFORE, AFTER), user(USER), other]);
    // The property was `readonly` in base, or both sides made it so.
    assert_silent(&[home(AFTER, AFTER), user(USER)]);
    assert_silent(&[file("k.ts", BEFORE, AFTER, AFTER), user(USER)]);
    // The other side only adds a type to an old write.
    let untyped = USER.replace("(k: K)", "(k)");
    assert_silent(&[home(BEFORE, AFTER), file("b.ts", &untyped, &untyped, USER)]);
}
