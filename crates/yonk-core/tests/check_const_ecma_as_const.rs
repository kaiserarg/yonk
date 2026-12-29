//! Bead yonk-1lp83.174: one side makes a TypeScript constant `as const` and the
//! other adds a write to a property of it. Git merges both cleanly. Every case
//! checks git's own merged text, with the changing side on either side.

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
        "yonk-const-as-const-{}-{}",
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

const BEFORE: &str = "export const s = { n: 1, a: { b: 1 } };\n";
const AFTER: &str = "export const s = { n: 1, a: { b: 1 } } as const;\n";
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

/// [`adds`] of a function with these statements.
fn body(statements: &str) -> Vec<File> {
    adds(&format!(
        "export function u(o: any, xs: any) {{\n  {statements}\n}}"
    ))
}

/// A constant `s` with this value that became `as const`, and `s.n = 2`.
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

#[test]
fn the_smallest_case_is_reported() {
    let files = [
        home(
            "export const s = { n: 1 };\n",
            "export const s = { n: 1 } as const;\n",
        ),
        user("import { s } from './a';\nexport function u() {\n  s.n = 2;\n}\n"),
    ];
    assert_broken(&files, "s.n", "s.n = 2");
}

#[test]
fn every_kind_of_write_is_reported() {
    for write in [
        "s.n = 2",
        "s.n += 1",
        "s.n ??= 1",
        "s.n++",
        "--s.n",
        "delete s.n",
        "delete (s.n)",
        "s[\"n\"] = 2",
        "s!.n = 2",
        "s.n! = 2",
        "(s.n) = 2",
        "[s.n] = xs",
        "[, ...s.n] = xs",
        "[s.n = 1] = xs",
    ] {
        assert_broken(&body(&format!("{write};")), "s.n", write);
    }
    assert_broken(&body("({ q: s.n } = o);"), "s.n", "{ q: s.n } = o");
    assert_broken(&body("for (s.n of xs) {\n  }"), "s.n", "for (s.n of xs)");
    assert_broken(&body("for ([s.n] of xs) o();"), "s.n", "for ([s.n] of xs)");
    // Two writes, one finding.
    assert_broken(&body("s.n = 2;\n  s.n = 3;"), "s.n", "s.n = 2");
    let long = format!("s.n = {}", "1 + ".repeat(30) + "1");
    let cut = format!("{}...", &long[..60]);
    assert_broken(&body(&format!("{long};")), "s.n", &cut);
}

#[test]
fn a_nested_property_is_reported() {
    assert_broken(&body("s.a.b = 2;"), "s.a.b", "s.a.b = 2");
    assert_broken(&body("s.a['b']++;"), "s.a.b", "s.a['b']++");
    assert_broken(&body("s.a = o;"), "s.a", "s.a = o");
}

#[test]
fn every_way_to_import_it_is_reported() {
    for (import, write) in [
        ("import { s as t } from './a';", "t.n = 2"),
        ("import { s } from './a.js';", "s.n = 2"),
        ("import d, { q, s } from './a';", "s.n = 2"),
    ] {
        let text = format!("{import}\nexport const u = () => {{ {write}; }};\n");
        assert_broken(&[home(BEFORE, AFTER), user(&text)], "s.n", write);
    }
}

#[test]
fn every_way_to_write_the_constant_is_reported() {
    for (before, after) in [
        (" = { n: 1 } satisfies T", " = { n: 1 } as const satisfies T"),
        (" = { n: 1 }", " = ({ n: 1 }) as const"),
        (" = { 'n': other }", " = { 'n': other } as const"),
        (" = { ['n']: 1, 3: 1 }", " = { ['n']: 1, 3: 1 } as const"),
        (" = { n: 1, m() {} }", " = { n: 1, m() {} } as const"),
        // Only the inner object is unknown.
        (" = { n: { ...other } }", " = { n: { ...other } } as const"),
    ] {
        assert_broken(&value(before, after, "s.n = 2"), "s.n", "s.n = 2");
    }
    let shorthand = home(
        "const n = 1;\nconst s = { n };\nexport { s };\n",
        "const n = 1;\nconst s = { n } as const;\nexport { s };\n",
    );
    let user = user(&importing("export const u = () => { s.n = 2; };"));
    assert_broken(&[shorthand, user], "s.n", "s.n = 2");
}

#[test]
fn a_write_in_the_file_of_the_constant_is_reported() {
    let added = "\nexport function f() {\n  s.n = 2;\n}\n";
    for export in ["export ", ""] {
        let text = |s: &str| format!("{}{PADS}", s.replace("export ", export));
        let files = [file(
            "a.ts",
            &text(BEFORE),
            &text(AFTER),
            &format!("{}{added}", text(BEFORE)),
        )];
        assert_broken_in(&files, "a.ts", "s.n", "s.n = 2");
    }
}

/// Reading a property, or passing something else, narrows nothing.
#[test]
fn a_write_after_harmless_code_is_reported() {
    for code in [
        "if (s.n === 1) s.n = 2;",
        "if (s !== null) s.n = 2;",
        "o(s.n);\n  s.n = 2;",
        "o(s.a);\n  s.n = 2;",
        "s.n = 2;\n  o(s);",
        "const g = () => o(s);\n  s.n = 2;",
    ] {
        assert_broken(&body(code), "s.n", "s.n = 2");
    }
}

#[test]
fn a_javascript_caller_is_silent() {
    for path in ["u.js", "u.jsx", "u.mjs"] {
        let user = importing("export function u() {\n  s.n = 2;\n}");
        assert_silent(&[home(BEFORE, AFTER), file(path, UNUSED, UNUSED, &user)]);
    }
}

#[test]
fn a_shadowed_name_is_silent() {
    for code in [
        "export function u() {\n  const s = { n: 1 };\n  s.n = 2;\n}",
        "export function u() {\n  s.n = 2;\n  var s: any;\n}",
        "export function u(s: any) {\n  s.n = 2;\n}",
        "export const u = (s: any) => (s.n = 2);",
        "export const u = ({ s }: any) => (s.n = 2);",
        "export function u() {\n  try {\n  } catch (s: any) {\n    s.n = 2;\n  }\n}",
        "export function u(xs: any) {\n  for (const s of xs) s.n = 2;\n}",
        "namespace N {\n  s.n = 2;\n}",
    ] {
        assert_silent(&adds(code));
    }
}

#[test]
fn a_write_through_another_variable_is_silent() {
    assert_silent(&body("const t = s;\n  t.n = 2;"));
    assert_silent(&body("o.s.n = 2;"));
}

#[test]
fn a_write_through_a_cast_is_silent() {
    for write in [
        "(s as any).n = 2;",
        "(<any>s).n = 2;",
        "(s.a as any).b = 2;",
        "(s.n as any) = 2;",
    ] {
        assert_silent(&body(write));
    }
}

#[test]
fn a_file_with_a_typescript_comment_is_silent() {
    for comment in ["@ts-ignore", "@ts-expect-error"] {
        assert_silent(&body(&format!("// {comment}\n  s.n = 2;")));
    }
    let text = format!("// @ts-nocheck\n{}", importing("s.n = 2;"));
    assert_silent(&[home(BEFORE, AFTER), user(&text)]);
}

#[test]
fn a_property_the_literal_does_not_have_is_silent() {
    for write in ["s.m = 2;", "s.a.c = 2;", "s.n.b = 2;", "s[o] = 2;", "s = o;"] {
        assert_silent(&body(write));
    }
}

#[test]
fn a_literal_with_a_spread_is_silent() {
    for (literal, write) in [
        ("{ n: 1, ...other }", "s.n = 2"),
        ("{ ...other, n: 1 }", "s.n = 2"),
        ("{ n: 1, a: { b: 1, ...other } }", "s.a.b = 2"),
    ] {
        let (before, after) = (format!(" = {literal}"), format!(" = {literal} as const"));
        assert_silent(&value(&before, &after, write));
    }
}

#[test]
fn a_constant_of_an_unclear_type_is_silent() {
    for (before, after, write) in [
        (": T = { n: 1 }", ": T = { n: 1 } as const", "s.n = 2"),
        (
            " = Object.freeze({ n: 1 })",
            " = Object.freeze({ n: 1 } as const)",
            "s.n = 2",
        ),
        (" = { n: 1 }", " = { n: 1 } as const as T", "s.n = 2"),
        // Only an inner object is `as const`.
        (" = { n: { b: 1 } }", " = { n: { b: 1 } as const }", "s.n = 2"),
        // `other` keeps its own type.
        (" = { a: other }", " = { a: other } as const", "s.a.b = 2"),
        (" = { n: 1, [k]: 1 }", " = { n: 1, [k]: 1 } as const", "s.n = 2"),
        (" = { n: 1, n: 2 }", " = { n: 1, n: 2 } as const", "s.n = 2"),
        (" = { m() {} }", " = { m() {} } as const", "s.m = 2"),
        (" = [1]", " = [1] as const", "s[0] = 2"),
        (" = { n: 1 }", " = { n: 1 } /* as const */", "s.n = 2"),
    ] {
        assert_silent(&value(before, after, write));
    }
}

/// A type guard can make the object one that can be written.
#[test]
fn a_write_after_a_possible_type_guard_is_silent() {
    for code in [
        "if (o(s)) s.n = 2;",
        "if (s instanceof o) s.n = 2;",
        "if (s === o) s.n = 2;",
        "if (s.constructor === o) s.n = 2;",
        "if (o(s.a)) s.a.b = 2;",
        "if (o(s?.a)) s.a.b = 2;",
        "o(s);\n  xs.map(() => (s.n = 2));",
    ] {
        assert_silent(&body(code));
    }
}

#[test]
fn an_import_of_something_else_is_silent() {
    for import in [
        "import type { s } from './a';",
        "import { type s } from './a';",
        "import { s } from './b';",
        "import { s } from 'a';",
        "import { t as s } from './a';",
        "import s from './a';",
        "import * as s from './a';",
        "import { s as t } from './a';\nimport { s } from './b';",
        "declare const s: any;",
    ] {
        let text = format!("{import}\nexport const u = () => {{ s.n = 2; }};\n");
        assert_silent(&[home(BEFORE, AFTER), user(&text)]);
    }
}

#[test]
fn a_constant_that_is_not_exported_is_silent() {
    for (before, after) in [
        ("const s = { n: 1 };\n", "const s = { n: 1 } as const;\n"),
        (
            "const s = { n: 1 };\nexport { s as t };\n",
            "const s = { n: 1 } as const;\nexport { s as t };\n",
        ),
    ] {
        let user = user(&importing("export const u = () => { s.n = 2; };"));
        assert_silent(&[home(before, after), user]);
    }
}

#[test]
fn a_file_with_a_syntax_error_is_silent() {
    assert_none(&adds("export function u() {\n  s.n = 2;\n"));
}

#[test]
fn either_change_alone_is_silent() {
    let used = importing("export function u() {\n  s.n = 2;\n}");
    let write = user(&used);
    // Only the write, or only `as const`.
    assert_silent(&[home(BEFORE, BEFORE), write.clone()]);
    assert_silent(&[home(BEFORE, AFTER), user(UNUSED)]);
    // Both on the same side.
    let both = [
        file("a.ts", BEFORE, AFTER, BEFORE),
        file("u.ts", UNUSED, &used, UNUSED),
    ];
    assert_silent(&both);
}

#[test]
fn code_broken_before_the_merge_is_silent() {
    let used = importing("export function u() {\n  s.n = 2;\n}");
    // Base is `as const` already, and the other side changes its value.
    let changed = AFTER.replace("n: 1", "n: 3");
    assert_silent(&[home(AFTER, &changed), user(&used)]);
    // The side that adds `as const` has a write itself: from base, or added.
    let more = format!("{used}export const v = () => {{ s.n = 3; }};\n");
    assert_silent(&[home(BEFORE, AFTER), file("u.ts", &used, &used, &more)]);
    let own = file("v.ts", UNUSED, &used, UNUSED);
    assert_silent(&[home(BEFORE, AFTER), own, user(&used)]);
}

#[test]
fn a_write_that_was_there_is_not_called_new() {
    let used = importing("export function u() {\n  s.n = 2;\n}");
    let edited = format!("{used}export const v = 1;\n");
    assert_silent(&[home(BEFORE, AFTER), file("u.ts", &used, &used, &edited)]);
}
