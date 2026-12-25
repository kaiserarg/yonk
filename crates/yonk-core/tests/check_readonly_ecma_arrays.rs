//! Bead yonk-1lp83.204: one side changes the type of a TypeScript property from
//! an array to a readonly array and the other adds a write to its elements. Git
//! merges both cleanly. Every case checks git's own merged text, with the
//! changing side on either side.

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
        "yonk-readonly-ecma-arrays-{}-{}",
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

/// Exactly one finding, for `K.a` in the file at `path`, in both orders.
fn assert_broken_in(files: &[File], path: &str, write: &str) {
    for side in SIDES {
        let what = &files.last().unwrap().using;
        let found = check_files(files, side);
        assert_eq!(found.len(), 1, "({side:?}) {found:?}\n{what}");
        let f = &found[0];
        // Any kind but `BothEdited` makes `yonk check` exit 2.
        assert_eq!(f.kind, FindingKind::MissingField, "{what}");
        assert_eq!(f.symbol, "K.a", "{what}");
        assert_eq!(f.side, Some(side), "{what}");
        assert_eq!(f.path.as_deref(), Some(path), "{what}");
        let (x, y) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = format!("{x} made `K.a` a readonly array, but {y} added `{write}`");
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
const USER: &str = "import { K } from './a';\nexport function g(k: K) {\n  k.a.push(1);\n}\n";

/// The interface with this property.
fn interface(field: &str) -> String {
    format!("export interface K {{\n  {field};\n}}\n")
}

/// `a.ts`, where one side changes the property like this.
fn types(before: &str, after: &str) -> File {
    home(&interface(before), &interface(after))
}

fn array() -> File {
    types("a: number[]", "a: readonly number[]")
}

/// The interface, and a user with this text after its import.
fn adds(text: &str) -> Vec<File> {
    let text = format!("import {{ K }} from './a';\n{text}\n");
    vec![array(), user(&text)]
}

/// [`adds`] of a function of `k` with this body.
fn body(statements: &str) -> Vec<File> {
    adds(&format!(
        "export function g(k: K, l: any, m: number[]) {{\n  {statements}\n}}"
    ))
}

/// A class with the property `field`, and `members` well after it.
fn class(field: &str, members: &str) -> String {
    format!("export class K {{\n  {field};\n\n  pad1() {{\n    one();\n  }}\n\n  pad2() {{\n    two();\n  }}\n{members}}}\n")
}

/// One side makes the array of the class readonly, the other adds `members`.
fn own(members: &str) -> Vec<File> {
    vec![file(
        "a.ts",
        &class("a: number[] = []", ""),
        &class("a: readonly number[] = []", ""),
        &class("a: number[] = []", members),
    )]
}

#[test]
fn the_smallest_case_is_reported() {
    // Kind, symbol, path and the message that names both changes; the kind makes
    // `yonk check` exit 2.
    let before = "import { K } from \"./a\"\nexport type Z = K\n";
    let after = format!("{before}export function u(k: K) {{ k.a.push(1) }}\n");
    let files = [
        home(
            "export interface K { a: number[] }\n",
            "export interface K { a: readonly number[] }\n",
        ),
        file("b.ts", before, before, &after),
    ];
    assert_broken_in(&files, "b.ts", "k.a.push(1)");
}

#[test]
fn every_method_that_changes_an_array_is_reported() {
    for call in [
        "push(1)",
        "pop()",
        "shift()",
        "unshift(1)",
        "splice(0, 1)",
        "sort()",
        "reverse()",
        "fill(0)",
        "copyWithin(0, 1)",
    ] {
        let write = format!("k.a.{call}");
        assert_broken_in(&body(&format!("{write};")), "u.ts", &write);
    }
}

#[test]
fn every_way_to_write_an_element_is_reported() {
    for (statement, write) in [
        ("k.a[0] = 1;", "k.a[0] = 1"),
        ("k.a[l] = 1;", "k.a[l] = 1"),
        ("k.a[0] += 1;", "k.a[0] += 1"),
        ("k.a[0]++;", "k.a[0]++"),
        ("[k.a[0]] = [1];", "[k.a[0]] = [1]"),
        ("k.a![0] = 1;", "k.a![0] = 1"),
    ] {
        assert_broken_in(&body(statement), "u.ts", write);
    }
}

#[test]
fn every_way_to_write_the_call_is_reported() {
    for (statement, write) in [
        ("k.a?.push(1);", "k.a?.push(1)"),
        ("k.a!.push(1);", "k.a!.push(1)"),
        ("(k.a).push(1);", "(k.a).push(1)"),
        ("return k.a.sort().map(l);", "k.a.sort()"),
        ("if (k.a.length > 0) {\n    k.a.pop();\n  }", "k.a.pop()"),
        // Only a look before the write may narrow the type.
        ("k.a.push(1);\n  l(k.a);", "k.a.push(1)"),
        ("l(k.a[0]);\n  k.a.push(1);", "k.a.push(1)"),
    ] {
        assert_broken_in(&body(statement), "u.ts", write);
    }
    for text in [
        "export const g = (k: K) => k.a.push(1);",
        "export function g(l: any) {\n  const k: K = l;\n  k.a.push(1);\n}",
    ] {
        assert_broken_in(&adds(text), "u.ts", "k.a.push(1)");
    }
}

#[test]
fn every_way_to_write_the_type_is_reported() {
    for before in ["number[]", "Array<number>"] {
        for after in ["readonly number[]", "ReadonlyArray<number>"] {
            let (before, after) = (format!("a: {before}"), format!("a: {after}"));
            let user = user(USER);
            assert_broken_in(
                &[types(&before, &after), user.clone()],
                "u.ts",
                "k.a.push(1)",
            );
            let line = |field: &str| format!("export interface K {{ {field} }}\n");
            let home = home(&line(&before), &line(&after));
            assert_broken_in(&[home, user], "u.ts", "k.a.push(1)");
        }
    }
}

#[test]
fn every_way_to_declare_the_property_is_reported() {
    let parameter = |p: &str| format!("export class K {{\n  constructor({p}) {{}}\n}}\n");
    for (before, after) in [
        (
            class("a: number[] = []", ""),
            class("a: readonly number[] = []", ""),
        ),
        (
            parameter("public a: number[]"),
            parameter("public a: readonly number[]"),
        ),
        (
            parameter("public a: number[]"),
            parameter("public a: ReadonlyArray<number>"),
        ),
        (
            parameter("readonly a: number[]"),
            parameter("readonly a: readonly number[]"),
        ),
        (
            interface("readonly a: number[]"),
            interface("readonly a: readonly number[]"),
        ),
        (
            interface("a: number[]"),
            interface("readonly a: readonly number[]"),
        ),
        // The built-in name is also used as a value.
        (
            class(
                "a: Array<number> = new Array()",
                "\n  c = Array.from([1]);\n",
            ),
            class(
                "a: ReadonlyArray<number> = new Array()",
                "\n  c = Array.from([1]);\n",
            ),
        ),
    ] {
        assert_broken_in(&[home(&before, &after), user(USER)], "u.ts", "k.a.push(1)");
    }
    let method = "\n  b() {\n    this.a.push(1);\n  }\n";
    assert_broken_in(&own(method), "a.ts", "this.a.push(1)");
}

#[test]
fn a_write_to_a_copy_is_silent() {
    for statement in [
        "[...k.a].sort();",
        "k.a.slice().sort();",
        "Array.from(k.a).push(1);",
        "k.a.concat([1]).reverse();",
    ] {
        assert_silent(&body(statement));
    }
}

#[test]
fn a_method_of_that_name_on_something_else_is_silent() {
    for (before, after, call) in [
        (
            "a: Map<string, number>",
            "a: ReadonlyMap<string, number>",
            "sort()",
        ),
        (
            "a: Map<string, number[]>",
            "a: ReadonlyMap<string, number[]>",
            "sort()",
        ),
        ("a: Set<number>", "a: ReadonlySet<number>", "fill(1)"),
        ("a: Stack", "a: ReadonlyStack", "push(1)"),
    ] {
        let using = USER.replace("push(1)", call);
        assert_silent(&[types(before, after), user(&using)]);
    }
    // Another property, class or variable.
    for statement in [
        "k.b.push(1);",
        "l.a.push(1);",
        "m.push(1);",
        "k.a.b.push(1);",
    ] {
        assert_silent(&body(statement));
    }
}

#[test]
fn a_receiver_with_no_written_type_is_silent() {
    for text in [
        "export const g = (k) => {\n  k.a.push(1);\n};\nexport type V = K;",
        "export const g = (k: any) => {\n  k.a.push(1);\n};\nexport type V = K;",
        "const k = make<K>();\nk.a.push(1);",
        "export function g(l: K) {\n  const { a } = l;\n  a.push(1);\n}",
    ] {
        assert_silent(&adds(text));
    }
}

#[test]
fn an_array_that_may_be_narrowed_is_silent() {
    for statement in [
        "if (Array.isArray(k.a)) k.a.push(1);",
        "if (Array.isArray(k.a)) k.a[0] = 1;",
        "if (Array.isArray(k[\"a\"])) k.a.push(1);",
        "if (Array.isArray((k.a))) k.a.push(1);",
        "if (!Array.isArray(k.a)) return;\n  k.a.push(1);",
        "if (k.a instanceof Array) k.a.push(1);",
        "if (k.a === m) k.a.push(1);",
        "if (isK(k)) k.a.push(1);",
    ] {
        assert_silent(&body(statement));
    }
    assert_silent(&own(
        "\n  b() {\n    if (Array.isArray(this.a)) this.a.push(1);\n  }\n",
    ));
}

#[test]
fn what_is_unclear_or_no_write_is_silent() {
    for statement in [
        "(k.a as number[]).push(1);",
        "k.a[0].push(1);",
        "k.a[0].b = 1;",
        "k.a.map(l);",
        "k.a = [];",
        "k.a.length = 0;",
        "delete k.a[0];",
        "k.a[\"push\"](1);",
        "k.a.push.apply(k.a, m);",
        "l(k.a.push);",
        "k?.a.push(1);",
        "l[k.a[0]] = 1;",
        "k = l;\n  k.a.push(1);",
        "// @ts-ignore\n  k.a.push(1);",
        "// @ts-expect-error\n  k.a.push(1);",
    ] {
        assert_silent(&body(statement));
    }
    assert_silent(&own("\n  constructor() {\n    this.a.push(1);\n  }\n"));
}

#[test]
fn an_unclear_type_is_silent() {
    for (before, after) in [
        ("a?: number[]", "a?: readonly number[]"),
        ("a: number[] | null", "a: readonly number[] | null"),
        ("a: [number]", "a: readonly [number]"),
        ("a: number[]", "a: Readonly<number[]>"),
        ("a: number[]", "a: List"),
        ("a: number[][]", "a: (readonly number[])[]"),
        ("static a: number[]", "static a: readonly number[]"),
    ] {
        let home = if before.starts_with("static") {
            home(&class(before, ""), &class(after, ""))
        } else {
            types(before, after)
        };
        assert_silent(&[home, user(USER)]);
    }
    // Of an array of arrays, only the inner ones can still be changed.
    let nested = types("a: number[][]", "a: readonly number[][]");
    let inner = USER.replace("k.a.push", "k.a[0].push");
    assert_silent(&[nested.clone(), user(&inner)]);
    assert_broken_in(&[nested, user(USER)], "u.ts", "k.a.push(1)");
}

#[test]
fn an_array_type_of_the_projects_own_is_silent() {
    for (own, before, after) in [
        (
            "import { Array } from './c';",
            "a: Array<number>",
            "a: readonly number[]",
        ),
        (
            "type ReadonlyArray<T> = T[];",
            "a: number[]",
            "a: ReadonlyArray<number>",
        ),
        (
            "interface ReadonlyArray<T> { push(t: T): void }",
            "a: number[]",
            "a: readonly number[]",
        ),
    ] {
        let text = |field: &str| format!("{own}\n{}", interface(field));
        assert_silent(&[home(&text(before), &text(after)), user(USER)]);
    }
}

#[test]
fn what_the_merge_did_not_break_is_silent() {
    // Only one side changes anything.
    assert_silent(&[array(), file("u.ts", U, USER, U)]);
    let (before, after) = (interface("a: number[]"), interface("a: readonly number[]"));
    assert_silent(&[file("a.ts", &before, &before, &after), user(USER)]);
    // The write is in base, or on both sides.
    assert_silent(&[array(), file("u.ts", USER, USER, USER)]);
    assert_silent(&[array(), file("u.ts", U, USER, USER)]);
    // The array was readonly already.
    assert_silent(&[home(&after, &after), user(USER)]);
    // The other side only adds a type to an old write.
    let untyped = USER.replace("(k: K)", "(k)");
    assert_silent(&[array(), file("u.ts", &untyped, &untyped, USER)]);
}

#[test]
fn a_readonly_side_with_such_a_write_of_its_own_is_silent() {
    let other = USER.replace("push(1)", "pop()");
    assert_silent(&[array(), user(USER), file("c.ts", &other, &other, &other)]);
}

/// Both changes at once: a write to the property and one to its elements.
#[test]
fn each_change_has_its_own_finding() {
    let home = types("a: number[]", "readonly a: readonly number[]");
    let using = USER.replace("k.a.push(1);", "k.a = [];\n  k.a.push(1);");
    for side in SIDES {
        let found = check_files(&[home.clone(), user(&using)], side);
        let made: Vec<_> = found
            .iter()
            .map(|f| f.message.split_once(" added ").unwrap().1)
            .collect();
        assert_eq!(made, ["`k.a.push(1)`", "`k.a = []`"], "{found:?}");
    }
}
