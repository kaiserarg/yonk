//! Bead yonk-1lp83.267: one side makes a TypeScript constant `as const` and the
//! other adds a write to it through `import * as a`, or a call that changes an
//! array in it. Git merges both cleanly. Every case checks git's own merged
//! text, with the changing side on either side.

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
        "yonk-const-namespace-methods-{}-{}",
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

/// One file: base, the side that adds `as const`, the side that writes.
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

const BEFORE: &str = "export const s = { x: 1, xs: [1, 2], a: { xs: [1] } };\n";
const AFTER: &str = "export const s = { x: 1, xs: [1, 2], a: { xs: [1] } } as const;\n";
const UNUSED: &str = "export const u = 0;\n";

/// `a.ts`, which one side changes.
fn home(before: &str, after: &str) -> File {
    file("a.ts", before, after, before)
}

/// `u.ts`, which the writing side replaces.
fn user(text: &str) -> File {
    file("u.ts", UNUSED, UNUSED, text)
}

fn importing(code: &str) -> String {
    format!("import {{ s }} from './a';\n{code}\n")
}

/// The usual constant, and a user that imports it and has `code`.
fn adds(code: &str) -> Vec<File> {
    vec![home(BEFORE, AFTER), user(&importing(code))]
}

/// A user that has the module as the namespace `a`, and `code`.
fn spacing(code: &str) -> String {
    format!("import * as a from './a';\n{code}\n")
}

/// The usual constant, and a user with the namespace `a` and `code`.
fn adds_space(code: &str) -> Vec<File> {
    vec![home(BEFORE, AFTER), user(&spacing(code))]
}

/// [`adds_space`] of a function with these statements.
fn space_body(statements: &str) -> Vec<File> {
    adds_space(&format!(
        "export function u(o: any, xs: any) {{\n  {statements}\n}}"
    ))
}

/// [`adds`] of a function with these statements.
fn body(statements: &str) -> Vec<File> {
    adds(&format!(
        "export function u(o: any, xs: any) {{\n  {statements}\n}}"
    ))
}

/// A constant `s` with this value that became `as const`, and `write`.
fn value(before: &str, after: &str, write: &str) -> Vec<File> {
    vec![
        home(
            &format!("const other = {{ b: 1 }};\nexport const s{before};\n"),
            &format!("const other = {{ b: 1 }};\nexport const s{after};\n"),
        ),
        user(&importing(&format!("export const u = () => {{ {write}; }};"))),
    ]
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

/// Exactly one finding, for `symbol` in the file at `path`, in both orders.
fn assert_broken_in(files: &[File], path: &str, symbol: &str, write: &str) {
    for side in SIDES {
        let (x, y) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        // Any kind but `BothEdited` makes `yonk check` exit 2.
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::MissingField,
            symbol: symbol.to_string(),
            side: Some(side),
            message: format!("{x} made `s` `as const`, but {y} added `{write}`"),
        };
        let what = &files.last().unwrap().using;
        assert_eq!(check_files(files, side), [want], "{what}");
    }
}

fn assert_broken(files: &[File], symbol: &str, write: &str) {
    assert_broken_in(files, "u.ts", symbol, write);
}

/// No finding in either order, whatever the files hold.
fn assert_none(files: &[File]) {
    for side in SIDES {
        let found = check_files(files, side);
        let what: Vec<_> = files.iter().map(|f| (&f.making, &f.using)).collect();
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

const Z: &str = "export function z(): number {\n  return 0;\n}\n";

#[test]
fn the_smallest_case_of_a_namespace_is_reported() {
    let used = format!("import * as a from \"./a\";\n{Z}export function f() {{\n  a.s.x = 2;\n}}\n");
    let files = [
        home(
            "export const s = { x: 1 };\n",
            "export const s = { x: 1 } as const;\n",
        ),
        file("b.ts", Z, Z, &used),
    ];
    assert_broken_in(&files, "b.ts", "s.x", "a.s.x = 2");
}

#[test]
fn the_smallest_case_of_a_call_is_reported() {
    let used =
        format!("import {{ s }} from \"./a\";\n{Z}export function f() {{\n  s.xs.push(3);\n}}\n");
    let files = [
        home(
            "export const s = { xs: [1, 2] };\n",
            "export const s = { xs: [1, 2] } as const;\n",
        ),
        file("b.ts", Z, Z, &used),
    ];
    assert_broken_in(&files, "b.ts", "s.xs", "s.xs.push(3)");
}

#[test]
fn every_method_that_changes_an_array_is_reported() {
    for call in [
        "s.xs.push(3)",
        "s.xs.pop()",
        "s.xs.shift()",
        "s.xs.unshift(3)",
        "s.xs.splice(0, 1)",
        "s.xs.sort()",
        "s.xs.reverse()",
        "s.xs.fill(0)",
        "s.xs.copyWithin(0, 1)",
        "s[\"xs\"].push(3)",
        "s.xs!.push(3)",
        "s.xs.push(s.xs.length)",
    ] {
        assert_broken(&body(&format!("{call};")), "s.xs", call);
    }
    assert_broken(&body("s.a.xs.push(3);"), "s.a.xs", "s.a.xs.push(3)");
    assert_broken(&body("return s.xs.sort()[0];"), "s.xs", "s.xs.sort()");
    // Harmless code before it.
    assert_broken(&body("o(s.x);\n  s.xs.pop();"), "s.xs", "s.xs.pop()");
    assert_broken(&body("o(s.a);\n  s.xs.pop();"), "s.xs", "s.xs.pop()");
}

#[test]
fn a_call_in_the_file_of_the_constant_is_reported() {
    let text = |s: &str| format!("{s}{PADS}");
    let using = format!("{}\nexport function f() {{\n  s.xs.push(3);\n}}\n", text(BEFORE));
    let files = [file("a.ts", &text(BEFORE), &text(AFTER), &using)];
    assert_broken_in(&files, "a.ts", "s.xs", "s.xs.push(3)");
}

#[test]
fn every_write_through_a_namespace_is_reported() {
    for (write, symbol) in [
        ("a.s.x = 2", "s.x"),
        ("a.s.x++", "s.x"),
        ("delete a.s.x", "s.x"),
        ("a[\"s\"].x = 2", "s.x"),
        ("a.s.a.xs = o", "s.a.xs"),
        ("a.s.xs.push(3)", "s.xs"),
        ("a.s.a.xs.push(3)", "s.a.xs"),
    ] {
        assert_broken(&space_body(&format!("{write};")), symbol, write);
    }
    // Neither narrows `a.s`.
    assert_broken(&space_body("o(a.t);\n  a.s.x = 2;"), "s.x", "a.s.x = 2");
    assert_broken(&space_body("o(a.s.x);\n  a.s.x = 2;"), "s.x", "a.s.x = 2");
}

#[test]
fn every_way_to_import_the_namespace_is_reported() {
    for (import, write) in [
        ("import * as t from './a.js';", "t.s.x = 2"),
        ("import d, * as a from './a';", "a.s.x = 2"),
        ("import * as s from './a';", "s.s.x = 2"),
        ("import { s } from './a';\nimport * as a from './a';", "a.s.x = 2"),
        ("import { s } from './a';\nimport * as a from './a';", "s.x = 2"),
        ("import * as b from './a';\nimport * as a from './a';", "a.s.x = 2"),
    ] {
        let text = format!("{import}\nexport const u = () => {{ {write}; }};\n");
        assert_broken(&[home(BEFORE, AFTER), user(&text)], "s.x", write);
    }
    // The first write in the file is the one reported.
    let text = "import { s } from './a';\nimport * as a from './a';\nexport const u = () => { a.s.x = 2; s.x = 3; };\n";
    assert_broken(&[home(BEFORE, AFTER), user(text)], "s.x", "a.s.x = 2");
}

#[test]
fn a_call_that_a_readonly_array_has_is_silent() {
    for code in [
        "s.xs.map(o);",
        "s.xs.slice();",
        "s.xs.includes(1);",
        "s.xs.toSorted();",
        "o(s.xs.push);",
    ] {
        assert_silent(&body(code));
    }
}

/// The docs of the module list these as missed.
#[test]
fn other_ways_to_change_an_array_are_silent() {
    for code in [
        "s.xs[0] = 1;",
        "s.xs.length = 0;",
        "s.xs[\"push\"](1);",
        "s.xs?.push(1);",
        "s.xs.push?.(1);",
        "s?.xs.push(1);",
    ] {
        assert_silent(&body(code));
    }
}

#[test]
fn a_call_on_anything_but_an_array_literal_is_silent() {
    for value_text in [
        "other",
        "new Q()",
        "[1] as number[]",
        "[1] satisfies number[]",
        "{ b: 1 }",
        "[]",
        "[/* none */]",
        "[...other].map(o)",
    ] {
        let before = format!(" = {{ xs: {value_text} }}");
        assert_silent(&value(&before, &format!("{before} as const"), "s.xs.push(3)"));
    }
    // Not there, or not an array at all.
    for code in ["s.ys.push(3);", "s.x.push(3);", "s.push(3);", "s.a.push(3);"] {
        assert_silent(&body(code));
    }
}

#[test]
fn an_array_literal_in_some_versions_only_is_silent() {
    let array = "export const s = { xs: [1] };\n";
    let other = "export const s = { xs: other };\n";
    let frozen = |text: &str| text.replace(" };", " } as const;");
    let write = user(&importing("export const u = () => { s.xs.push(3); };"));
    // It became one, or stopped being one, on the side of the `as const`.
    assert_silent(&[home(other, &frozen(array)), write.clone()]);
    assert_silent(&[home(array, &frozen(other)), write.clone()]);
    // The writing side changed it on a line of its own. That both edited `s`
    // is a finding of another kind.
    let text = |xs: &str, end: &str| {
        format!("export const s = {{\n  xs: {xs},\n  b: 1,\n  c: 2,\n  d: 3,\n}}{end};\n")
    };
    for (base, using, want) in [("[1]", "other", 0), ("other", "[1]", 0), ("[1]", "[2]", 1)] {
        let a = file(
            "a.ts",
            &text(base, ""),
            &text(base, " as const"),
            &text(using, ""),
        );
        for side in SIDES {
            let mut found = check_files(&[a.clone(), write.clone()], side);
            found.retain(|f| f.kind != FindingKind::BothEdited);
            assert_eq!(found.len(), want, "{base} -> {using}: {found:?}");
        }
    }
}

/// `satisfies` with a mutable array type keeps the array mutable.
#[test]
fn a_call_on_a_constant_with_satisfies_is_silent() {
    for (before, after) in [
        (" = { x: 1, xs: [1] }", " = { x: 1, xs: [1] } as const satisfies T"),
        (
            " = { x: 1, xs: [1] } satisfies T",
            " = { x: 1, xs: [1] } as const satisfies T",
        ),
    ] {
        assert_silent(&value(before, after, "s.xs.push(3)"));
        assert_broken(&value(before, after, "s.x = 2"), "s.x", "s.x = 2");
    }
}

#[test]
fn a_shadowed_name_is_silent() {
    for (name, write) in [
        ("a", "a.s.x = 2"),
        ("a", "a.s.xs.push(3)"),
        ("s", "s.xs.push(3)"),
    ] {
        for code in [
            format!("export function u({name}: any) {{\n  {write};\n}}"),
            format!("export const u = ({{ {name} }}: any) => {write};"),
            format!("export function u(o: any) {{\n  const {name} = o;\n  {write};\n}}"),
            format!("export function u() {{\n  {write};\n  var {name}: any;\n}}"),
            format!("export function u() {{\n  try {{\n  }} catch ({name}: any) {{\n    {write};\n  }}\n}}"),
            format!("namespace N {{\n  {write};\n}}"),
        ] {
            if name == "a" {
                assert_silent(&adds_space(&code));
            } else {
                assert_silent(&adds(&code));
            }
        }
    }
}

#[test]
fn a_write_through_a_cast_is_silent() {
    for write in [
        "(s.xs as number[]).push(3);",
        "(<number[]>s.xs).push(3);",
        "(s as any).xs.push(3);",
        "(s.xs.push as any)(3);",
    ] {
        assert_silent(&body(write));
    }
    for write in [
        "(a.s as any).x = 2;",
        "(a as any).s.x = 2;",
        "(a.s.xs as number[]).push(3);",
    ] {
        assert_silent(&space_body(write));
    }
}

#[test]
fn a_file_with_a_typescript_comment_is_silent() {
    for comment in ["@ts-ignore", "@ts-expect-error"] {
        assert_silent(&body(&format!("// {comment}\n  s.xs.push(3);")));
        assert_silent(&space_body(&format!("// {comment}\n  a.s.x = 2;")));
    }
    for text in [importing("s.xs.push(3);"), spacing("a.s.x = 2;")] {
        let text = format!("// @ts-nocheck\n{text}");
        assert_silent(&[home(BEFORE, AFTER), user(&text)]);
    }
}

#[test]
fn a_write_after_a_possible_type_guard_is_silent() {
    for code in [
        "if (Array.isArray(s.xs)) s.xs.push(3);",
        "if (s.xs instanceof Array) s.xs.push(3);",
        "if (o(s)) s.xs.push(3);",
        "if (o(s.a)) s.a.xs.push(3);",
    ] {
        assert_silent(&body(code));
    }
    for code in [
        "if (o(a)) a.s.x = 2;",
        "if (o(a.s)) a.s.x = 2;",
        "if (a.s === o) a.s.x = 2;",
        "if (Array.isArray(a.s.xs)) a.s.xs.push(3);",
    ] {
        assert_silent(&space_body(code));
    }
}

#[test]
fn a_write_to_something_else_in_the_namespace_is_silent() {
    for code in [
        "a.t.x = 2;",
        "a.s = o;",
        "a.s.y = 2;",
        "a.x = 2;",
        "a.xs.push(3);",
        "a.s.push(3);",
        "a.push(3);",
        "o.a.s.x = 2;",
        "a?.s.xs.push(3);",
    ] {
        assert_silent(&space_body(code));
    }
}

#[test]
fn another_import_is_silent() {
    for import in [
        "import type * as a from './a';",
        "import * as a from './b';",
        "import * as a from 'a';",
        "import a from './a';",
        "import a = require('./a');",
        "declare const a: any;",
    ] {
        for write in ["a.s.x = 2", "a.s.xs.push(3)"] {
            let text = format!("{import}\nexport const u = () => {{ {write}; }};\n");
            assert_silent(&[home(BEFORE, AFTER), user(&text)]);
        }
    }
    // `s` is the module, not the constant.
    let text = "import * as s from './a';\nexport const u = () => { s.x = 2; s.xs.push(3); };\n";
    assert_silent(&[home(BEFORE, AFTER), user(text)]);
}

#[test]
fn a_constant_that_is_not_exported_is_silent() {
    let hidden = |text: &str| text.replace("export ", "");
    for code in ["a.s.x = 2;", "a.s.xs.push(3);"] {
        let user = user(&spacing(code));
        assert_silent(&[home(&hidden(BEFORE), &hidden(AFTER)), user]);
    }
}

#[test]
fn a_javascript_caller_is_silent() {
    for text in [importing("s.xs.push(3);"), spacing("a.s.x = 2;")] {
        assert_silent(&[home(BEFORE, AFTER), file("u.js", UNUSED, UNUSED, &text)]);
    }
}

/// Files that use the constant in each new way.
fn uses() -> [String; 2] {
    [
        importing("export function u() {\n  s.xs.push(3);\n}"),
        spacing("export function u() {\n  a.s.x = 2;\n}"),
    ]
}

#[test]
fn either_change_alone_is_silent() {
    for used in uses() {
        assert_broken_somehow(&[home(BEFORE, AFTER), user(&used)]);
        // Only the write, or only `as const`.
        assert_silent(&[home(BEFORE, BEFORE), user(&used)]);
        assert_silent(&[home(BEFORE, AFTER), user(UNUSED)]);
        // Both on the same side.
        let both = [home(BEFORE, AFTER), file("u.ts", UNUSED, &used, UNUSED)];
        assert_silent(&both);
    }
}

/// The silent cases around it would be reported but for what they change.
fn assert_broken_somehow(files: &[File]) {
    for side in SIDES {
        assert_eq!(check_files(files, side).len(), 1);
    }
}

#[test]
fn code_broken_before_the_merge_is_silent() {
    for used in uses() {
        // Base is `as const` already, and the other side changes its value.
        let changed = AFTER.replace("x: 1", "x: 3");
        assert_silent(&[home(AFTER, &changed), user(&used)]);
        // The side that adds `as const` has a write itself, of either form.
        for own in uses() {
            let own = file("v.ts", UNUSED, &own, UNUSED);
            assert_silent(&[home(BEFORE, AFTER), own, user(&used)]);
        }
        // The write was in base.
        let edited = format!("{used}export const v = 1;\n");
        assert_silent(&[home(BEFORE, AFTER), file("u.ts", &used, &used, &edited)]);
    }
}
