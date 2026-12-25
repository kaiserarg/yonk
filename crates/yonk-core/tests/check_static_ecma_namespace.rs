//! Bead yonk-1lp83.130: one side makes a static TypeScript or JavaScript
//! method an instance method, and the other adds a call of it through a
//! namespace import, `a.K.run()`. Git merges both cleanly. Every case checks
//! git's own merged text, with the changing side on either side.

use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::parse::parse_entities;
use yonk_core::Language;

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

const STATIC: &str = "export class K {\n  static run() {\n    return 1;\n  }\n}\n";
const INSTANCE: &str = "export class K {\n  run() {\n    return 1;\n  }\n}\n";
const BASE: &str = "export const u = 0;\n";
const IMPORT: &str = "import * as a from './a';\n";
const USING: &str = "import * as a from './a';\nexport const u = a.K.run();\n";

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
        "yonk-static-ecma-namespace-{}-{}",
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

/// One file: base, the side that changes the method, the side that uses it.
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

/// `a.ts`, whose static method becomes an instance method.
fn home() -> File {
    file("a.ts", STATIC, INSTANCE, STATIC)
}

/// `u.ts`, which only the using side changes.
fn user(text: &str) -> File {
    file("u.ts", BASE, BASE, text)
}

/// The method changes, and the other side adds `added` below the import.
fn adds(added: &str) -> Vec<File> {
    vec![home(), user(&format!("{IMPORT}{added}\n"))]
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

/// Exactly one finding, in the last file, that says `added` was added.
fn assert_broken(files: &[File], added: &str) {
    let user = files.last().unwrap();
    for side in SIDES {
        let what = &user.using;
        let found = check_files(files, side);
        assert_eq!(found.len(), 1, "({side:?}) {found:?}\n{what}");
        let f = &found[0];
        assert_eq!(f.kind, FindingKind::ArityMismatch, "{what}");
        assert_eq!(f.symbol, "K.run", "{what}");
        assert_eq!(f.side, Some(side), "{what}");
        assert_eq!(f.path.as_deref(), Some(user.path), "{what}");
        let (x, y) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = format!("{x} made `K.run` an instance method, but {y} added {added}");
        assert_eq!(f.message, want, "{what}");
    }
}

/// No finding in either order, and not because a file can't be read.
fn assert_silent(files: &[File]) {
    for f in files {
        let lang = Language::from_path(Path::new(f.path)).unwrap();
        for text in [&f.base, &f.making, &f.using] {
            assert!(parse_entities(lang, text).is_ok(), "{text}");
        }
    }
    for side in SIDES {
        let found = check_files(files, side);
        let what: Vec<_> = files.iter().map(|f| &f.using).collect();
        assert!(found.is_empty(), "({side:?}) {found:?}\n{what:#?}");
    }
}

#[test]
fn the_smallest_case_is_reported() {
    assert_broken(&[home(), user(USING)], "`a.K.run()`");
}

#[test]
fn every_way_to_write_the_call_is_reported() {
    for (added, shown) in [
        ("export const u = a?.K.run();", "`a?.K.run()`"),
        ("export const u = (a.K).run();", "`a.K.run()`"),
        ("export const u = a.K?.run();", "`a.K.run()`"),
        ("export const u = a.K\n  .run();", "`a.K.run()`"),
        ("export const u = a\n  .K\n  .run();", "`K.run()`"),
        ("export const u = a\n  // the class\n  .K.run();", "`K.run()`"),
        ("export const u = a/* x */.K.run();", "`K.run()`"),
        ("export const f = (k: a.K) => [k, a.K.run()];", "`a.K.run()`"),
        ("export const u = [new a.K(), a.K.run()];", "`a.K.run()`"),
        ("export const u = [a.other(), a.K.run()];", "`a.K.run()`"),
        ("export const f = (x: any) => x instanceof a.K && a.K.run();", "`a.K.run()`"),
        ("export class V extends a.K {}\na.K.run();", "`a.K.run()`"),
        ("type T = typeof a.K;\na.K.run();", "`a.K.run()`"),
        (
            "export const u = a.K.run() + a.K.run();",
            "2 calls of it, such as `a.K.run()`",
        ),
    ] {
        assert_broken(&adds(added), shown);
    }
}

#[test]
fn every_way_to_import_the_file_is_reported() {
    for import in [
        "import D, * as a from './a';",
        "import * as a from './a.js';",
        "import { K } from './a';\nimport * as a from './a';",
        "import * as a from './a';\nimport * as b from './b';",
    ] {
        let text = format!("{import}\nexport const u = a.K.run();\n");
        assert_broken(&[home(), user(&text)], "`a.K.run()`");
    }
    let js = |f: File, path| File { path, ..f };
    let files = [js(home(), "a.js"), js(user(USING), "u.js")];
    assert_broken(&files, "`a.K.run()`");
}

/// A type-only namespace has nothing to call, and hides nothing else.
#[test]
fn a_call_by_name_beside_a_type_only_namespace_is_reported() {
    let text = "import { K } from './a';\nimport type * as a from './a';\nexport const u = K.run();\n";
    assert_broken(&[home(), user(text)], "`K.run()`");
}

/// "Do not flag": `a` shadowed by a local or parameter.
#[test]
fn a_shadowed_namespace_is_silent() {
    for added in [
        "export function f(a: any) {\n  return a.K.run();\n}",
        "export const f = (a) => a.K.run();",
        "export const f = a => a.K.run();",
        "export function f() {\n  const a = make();\n  return a.K.run();\n}",
        "try {\n  go();\n} catch (a) {\n  a.K.run();\n}",
        "export const f = ({ a }) => a.K.run();",
        "export const f = ({ x: a }) => a.K.run();",
        "export const f = (...a) => a.K.run();",
        "for (const a of xs) {\n  a.K.run();\n}",
        "export function f() {\n  function a() {}\n  a.K.run();\n}",
        "export function f() {\n  class a {}\n  a.K.run();\n}",
    ] {
        assert_silent(&adds(added));
    }
}

/// "Do not flag": a class with a base class, or not `a.K` at all.
#[test]
fn a_class_that_cannot_be_judged_is_silent() {
    for head in [
        "export class K extends B {",
        "class K {",
        "export default class K {",
        "@dec\nexport class K {",
    ] {
        let form = |text: &str| text.replace("export class K {", head);
        let home = file("a.ts", &form(STATIC), &form(INSTANCE), &form(STATIC));
        assert_silent(&[home, user(USING)]);
    }
}

/// "Do not flag": a path that could be another file, or a barrel file.
#[test]
fn an_import_that_may_be_of_another_file_is_silent() {
    let other = "export const x = 1;\n";
    for path in ["a.tsx", "a/index.ts"] {
        assert_silent(&[home(), file(path, other, other, other), user(USING)]);
    }
    let barrel = |text: &str| file("index.ts", text, text, text);
    for (index, import, call) in [
        ("export * from './a';\n", "import * as a from './index';", "a.K.run()"),
        ("export * from './a';\n", "import * as a from '.';", "a.K.run()"),
        ("export * as a from './a';\n", "import { a } from './index';", "a.K.run()"),
        ("export * as a from './a';\n", "import * as i from './index';", "i.a.K.run()"),
    ] {
        let text = format!("{import}\nexport const u = {call};\n");
        assert_silent(&[home(), barrel(index), user(&text)]);
    }
    for source in ["@/a", "a", "./b", "../a"] {
        let text = USING.replace("./a", source);
        assert_silent(&[home(), user(&text)]);
    }
}

/// "Do not flag": anything unclear.
#[test]
fn a_call_in_doubt_is_silent() {
    for added in [
        // The class may be given the method.
        "Object.assign(a.K, x);\na.K.run();",
        "a.K.run = g;\na.K.run();",
        "patch(a.K);\na.K.run();",
        "const V = a.K;\na.K.run();",
        // Asks whether it has one, or narrows the class.
        "a.K.run && a.K.run();",
        "'run' in a.K && a.K.run();",
        "a.K instanceof V && a.K.run();",
        "a.K === V && a.K.run();",
        // No plain call.
        "a.K.run?.();",
        "new a.K.run();",
        "log(a.K.run);",
        "a.K.run`x`;",
        "a.K['run']();",
        "a['K'].run();",
        "(a.K as any).run();",
        "new a.K().run();",
        "a.V.run(new a.K());",
        // The namespace as a value.
        "f(a);\na.K.run();",
        "const o = { a };\na.K.run();",
        "const { K } = a;\na.K.run();",
        "export { a };\na.K.run();",
        // The error is expected.
        "// @ts-expect-error\na.K.run();",
        "// @ts-ignore\na.K.run();",
    ] {
        assert_silent(&adds(added));
    }
    for import in [
        "import type * as a from './a';",
        "import a from './a';",
        "import a = require('./a');",
        "import * as a from './a';\nimport * as b from './a';",
    ] {
        let text = format!("{import}\nexport const u = a.K.run();\n");
        assert_silent(&[home(), user(&text)]);
    }
}

#[test]
fn what_the_merge_did_not_break_is_silent() {
    // Only one side changes anything: the changing side, or the using side.
    assert_silent(&[home(), file("u.ts", BASE, USING, BASE)]);
    assert_silent(&[
        file("a.ts", STATIC, STATIC, INSTANCE),
        file("u.ts", BASE, BASE, USING),
    ]);
    // Broken before the merge: the call is in base already.
    assert_silent(&[home(), file("u.ts", USING, USING, USING)]);
    let edited = format!("{USING}export const other = 1;\n");
    assert_silent(&[home(), file("u.ts", USING, USING, &edited)]);
    // Both sides add the call.
    assert_silent(&[home(), file("u.ts", BASE, USING, USING)]);
    // The changing side has the call in another file the other side changed.
    let edited = format!("{USING}export const other = 1;\n");
    assert_silent(&[home(), file("v.ts", USING, USING, &edited), user(USING)]);
    // The call only moved.
    assert_silent(&[home(), file("v.ts", USING, USING, ""), user(USING)]);
    let named = "import { K } from './a';\nexport const u = K.run();\n";
    assert_silent(&[home(), file("v.ts", named, named, ""), user(USING)]);
    // The using side made the same change.
    assert_silent(&[file("a.ts", STATIC, INSTANCE, INSTANCE), user(USING)]);
}

/// Made static, `a.K.run()` is the call that works.
#[test]
fn the_other_direction_is_silent() {
    let home = file("a.ts", INSTANCE, STATIC, INSTANCE);
    assert_silent(&[home.clone(), user(USING)]);
    let text = format!("{IMPORT}export const f = (k: a.K) => k.run();\n");
    assert_silent(&[home, user(&text)]);
}
