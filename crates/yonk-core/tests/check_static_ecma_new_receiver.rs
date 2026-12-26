//! Bead yonk-1lp83.316: one side makes a TypeScript method static, and the
//! other adds a call of it directly on `new K()`, or on `new a.K()` through a
//! namespace import. Git merges both cleanly. Every case checks git's own
//! merged text, with the changing side on either side.

use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::parse::parse_entities;
use yonk_core::Language;

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

const INSTANCE: &str = "export class K {
  run(): number {
    return 1;
  }

  a(): number {
    return 2;
  }

  b(): number {
    return 3;
  }
}
";
const BASE: &str = "export const u = 0;\n";
const NEW: &str = "import { K } from './a';\nexport const u = new K().run();\n";
const QUALIFIED: &str = "import * as a from './a';\nexport const u = new a.K().run();\n";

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
        "yonk-static-ecma-new-receiver-{}-{}",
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

/// `text` with the method made static.
fn made_static(text: &str) -> String {
    text.replacen("  run()", "  static run()", 1)
}

/// `a.ts`, whose method becomes static.
fn home() -> File {
    file("a.ts", INSTANCE, &made_static(INSTANCE), INSTANCE)
}

/// `u.ts`, which only the using side changes.
fn user(text: &str) -> File {
    file("u.ts", BASE, BASE, text)
}

/// The method becomes static, and `u.ts` becomes `text`.
fn uses(text: &str) -> Vec<File> {
    vec![home(), user(text)]
}

/// `u.ts` gets `added` below an import of the class by name.
fn by_name(added: &str) -> Vec<File> {
    uses(&format!("import {{ K }} from './a';\n{added}\n"))
}

/// `u.ts` gets `added` below a namespace import of the class's file.
fn by_namespace(added: &str) -> Vec<File> {
    uses(&format!("import * as a from './a';\n{added}\n"))
}

/// The smallest case of each form.
fn each() -> [Vec<File>; 2] {
    [uses(NEW), uses(QUALIFIED)]
}

/// `files` with `from` replaced by `to` in each version of each one.
fn replaced(files: &[File], from: &str, to: &str) -> Vec<File> {
    assert!(files.iter().any(|f| f.base.contains(from)));
    files
        .iter()
        .map(|f| File {
            path: f.path,
            base: f.base.replace(from, to),
            making: f.making.replace(from, to),
            using: f.using.replace(from, to),
        })
        .collect()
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
        let want = format!("{x} made `K.run` static, but {y} added {added}");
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

/// A control: one finding in either order.
fn assert_broken_somehow(files: &[File]) {
    for side in SIDES {
        let found = check_files(files, side);
        assert_eq!(found.len(), 1, "({side:?}) {found:?}");
    }
}

/// `u.ts` starts as `base`, which the changing side leaves alone.
fn edits(base: &str, using: &str) -> Vec<File> {
    vec![home(), file("u.ts", base, base, using)]
}

/// The bead's `ts-static-new`.
#[test]
fn a_call_on_a_new_instance_is_reported() {
    let base = "export class K { run(): number { return 1 } }\n";
    let making = "export class K { static run(): number { return 1 } }\n";
    let using = "import { K } from './a'\nexport const f = () => new K().run()\n";
    let files = [
        file("a.ts", base, making, base),
        file("u.ts", "export {}\n", "export {}\n", using),
    ];
    assert_broken(&files, "`new K().run()` (line 2)");
}

#[test]
fn a_call_on_a_new_instance_through_a_namespace_is_reported() {
    assert_broken(&uses(QUALIFIED), "`new a.K().run()` (line 2)");
}

#[test]
fn every_form_of_the_call_is_reported() {
    for (call, on) in [("new K", "K"), ("new a.K", "a.K")] {
        let one = format!("`new {on}().run()` (line 2)");
        let with = |added: &str| {
            if on == "K" {
                by_name(added)
            } else {
                by_namespace(added)
            }
        };
        for added in [
            format!("export const u = {call}(1, 'b').run();"),
            format!("export const u = ({call}()).run();"),
            format!("export const u = {call}()?.run();"),
            format!("export const u = {call}().run<string>();"),
            format!("export const u = async () => await {call}().run();"),
            format!("{call}().run().toFixed();"),
            format!("export const u = [{call}().run(), {call}().other];"),
        ] {
            assert_broken(&with(&added), &one);
        }
        let two = format!("export const u = {call}().run() + {call}().run();");
        assert_broken(&with(&two), &format!("2 calls of it, such as {one}"));
        let later = format!("\n// A comment.\nexport function f() {{\n  return {call}().run();\n}}");
        let want = format!("`new {on}().run()` (line 5)");
        assert_broken(&with(&later), &want);
    }
    let text = "import { K as V } from './a';\nexport const u = new V().run();\n";
    assert_broken(&uses(text), "`new V().run()` (line 2)");
    // In the file of the class.
    let using = format!("{INSTANCE}\nexport const u = new K().run();\n");
    let files = [file("a.ts", INSTANCE, &made_static(INSTANCE), &using)];
    assert_broken(&files, "`new K().run()` (line 15)");
}

#[test]
fn a_call_beside_one_on_another_receiver_is_reported() {
    let text = "export const f = (k: K) => k.run();\nexport const u = new K().run();";
    let want = "2 calls of it, such as `new K().run()` (line 3)";
    assert_broken(&by_name(text), want);
}

#[test]
fn a_call_added_beside_one_the_other_side_fixed_is_reported() {
    let pad = "\n// 1\n// 2\n// 3\n// 4\n";
    let old = format!("import {{ K }} from './a';\nexport const g = new K().run();\n{pad}");
    let making = old.replace("new K().run()", "K.run()");
    let using = format!("{old}export const u = new K().run();\n");
    let files = [home(), file("u.ts", &old, &making, &using)];
    assert_broken(&files, "`new K().run()` (line 8)");
}

/// "Do not flag": a plain JavaScript file.
#[test]
fn javascript_is_silent() {
    let js = |f: &File, path| File { path, ..f.clone() };
    for files in each() {
        let files = replaced(&files, "(): number", "()");
        assert_broken_somehow(&files);
        assert_silent(&[js(&files[0], "a.js"), js(&files[1], "u.js")]);
        assert_silent(&[js(&files[0], "a.js"), files[1].clone()]);
        assert_silent(&[files[0].clone(), js(&files[1], "u.js")]);
    }
}

/// "Do not flag": a class that keeps an instance member, inherits one or is
/// merged with an interface that has it.
#[test]
fn a_class_that_may_have_the_member_anyway_is_silent() {
    for files in each() {
        for (from, to) in [
            ("class K {\n", "class K extends B {\n"),
            ("class K {\n", "class K {\n  [key: string]: any;\n"),
            ("class K {\n", "interface K {\n  run(): number;\n}\n\nexport class K {\n"),
        ] {
            assert_silent(&replaced(&files, from, to));
        }
        // The changing side keeps an instance member.
        for kept in ["  run(): number {\n    return 1;\n  }\n", "  run = () => 1;\n"] {
            let mut files = files.clone();
            let class = "export class K {\n";
            files[0].making = files[0].making.replace(class, &format!("{class}{kept}"));
            assert_silent(&files);
        }
        let text = "import './a';\ndeclare module './a' {\n  interface K {\n    run(): 1;\n  }\n}\n";
        let mut files = files;
        files.push(file("c.ts", text, text, text));
        assert_silent(&files);
    }
}

/// "Do not flag": a file where `K` may be another class.
#[test]
fn another_class_is_silent() {
    for added in [
        "export const f = (K: any) => new K().run();",
        "export function f() {\n  const K = make();\n  return new K().run();\n}",
        "export function f() {\n  class K {\n    run() {}\n  }\n  return new K().run();\n}",
        "export function f<K>() {\n  return new K().run();\n}",
    ] {
        assert_silent(&by_name(added));
    }
    assert_silent(&uses("export const u = new K().run();\n"));
    for source in ["./b", "a", "@/a"] {
        for text in [NEW, QUALIFIED] {
            assert_silent(&uses(&text.replace("./a", source)));
        }
    }
    assert_silent(&uses(&NEW.replace("{ K }", "K")));
    assert_silent(&uses(&NEW.replace("{ K }", "{ V as K }")));
    assert_silent(&uses(&QUALIFIED.replace("* as a", "a")));
    for added in [
        "export const f = (a: any) => new a.K().run();",
        "export function f() {\n  const a = make();\n  return new a.K().run();\n}",
        "namespace N.a {\n  export const u = new a.K().run();\n}",
        "f(a);\nexport const u = new a.K().run();",
        "const o = { a };\nexport const u = new a.K().run();",
        "export const u = new a.b.K().run();",
        "export const u = new b.K().run();",
        "export const u = new a.V().run();",
    ] {
        assert_silent(&by_namespace(added));
    }
    assert_silent(&uses(&format!("import * as b from './a';\n{QUALIFIED}")));
}

/// "Do not flag": a file with `@ts-ignore` or the like.
#[test]
fn a_silenced_file_is_silent() {
    for text in [NEW, QUALIFIED] {
        for comment in ["@ts-ignore", "@ts-expect-error", "@ts-nocheck"] {
            let call = format!("// {comment}\nexport const u");
            assert_silent(&uses(&text.replace("export const u", &call)));
        }
    }
}

/// "Do not flag": anything unclear.
#[test]
fn a_call_in_doubt_is_silent() {
    for (call, on) in [("new K", "K"), ("new a.K", "a.K")] {
        let import = if on == "K" { "{ K }" } else { "* as a" };
        let with = |added: &str| uses(&format!("import {import} from './a';\n{added}\n"));
        for added in [
            // Narrowed to a subclass, which may have the method.
            format!("export const u = isSub({on}) && {call}().run();"),
            format!("export const u = {on} === V && {call}().run();"),
            format!("switch ({on}) {{\n  case V:\n    log({call}().run());\n}}"),
            // Allows for a missing method, or is no call.
            format!("export const u = {call}().run?.();"),
            format!("export const u = {call}().run;"),
            format!("export const u = {call}().other();"),
            format!("export const u = {call}().other.run();"),
        ] {
            assert_silent(&with(&added));
        }
        for skipped in skipped(call, on) {
            assert_silent(&with(&skipped));
        }
        // A type can't be constructed: broken all along.
        let text = format!("import type {import} from './a';\nexport const u = {call}().run();\n");
        assert_silent(&uses(&text));
    }
    assert_silent(&uses(&NEW.replace("{ K }", "{ type K }")));
}

/// The forms of the call that the check leaves alone, as statements.
fn skipped(call: &str, on: &str) -> [String; 8] {
    [
        format!("{call}().run();"),
        format!("({call}()).run();"),
        format!("export const u = {call}<V>().run();"),
        format!("export const u = ({call}).run();"),
        format!("export const u = new ({on})().run();"),
        format!("export const u = {call}()!.run();"),
        format!("export const u = ({call}() as any).run();"),
        format!("export const u = ({call}() satisfies V).run();"),
    ]
}

/// `new K()` may be an error whatever the merge does.
#[test]
fn a_class_that_cannot_be_constructed_is_silent() {
    for files in each() {
        for (from, to) in [
            ("export class", "export abstract class"),
            ("class K {\n", "class K {\n  private constructor() {}\n"),
            ("class K {\n", "class K {\n  protected constructor(a: string) {}\n"),
        ] {
            assert_silent(&replaced(&files, from, to));
        }
        let public = "class K {\n  public constructor() {}\n";
        assert_broken_somehow(&replaced(&files, "class K {\n", public));
    }
}

/// "Do not flag": a use that was already broken on one side.
#[test]
fn what_the_merge_did_not_break_is_silent() {
    for text in [NEW, QUALIFIED] {
        // Only one side changes anything: the changing side, or the using side.
        assert_silent(&[home(), file("u.ts", BASE, text, BASE)]);
        let made = made_static(INSTANCE);
        assert_silent(&[file("a.ts", INSTANCE, INSTANCE, &made), user(text)]);
        // The call is in base already.
        assert_silent(&edits(text, text));
        assert_silent(&edits(text, &format!("{text}export const other = 1;\n")));
        // Both sides add the call, or make the method static.
        assert_silent(&[home(), file("u.ts", BASE, text, text)]);
        assert_silent(&[file("a.ts", INSTANCE, &made, &made), user(text)]);
        // The call only moved.
        assert_silent(&[home(), file("v.ts", text, text, ""), user(text)]);
        // The changing side has another such call left.
        let edited = format!("{text}export const other = 1;\n");
        assert_silent(&[home(), file("v.ts", text, text, &edited), user(text)]);
    }
}

/// In base, a call that is not reported must not look like none.
#[test]
fn a_call_that_took_another_form_is_silent() {
    for (text, call, on) in [(NEW, "new K", "K"), (QUALIFIED, "new a.K", "a.K")] {
        let import = text.lines().next().unwrap();
        let new = format!("{text}export const g = w.run();\n");
        let narrowed = format!("export const u = isSub({on}) && {call}().run();");
        for old in skipped(call, on).into_iter().chain([narrowed]) {
            assert_silent(&edits(&format!("{import}\n{old}\n"), &new));
        }
    }
}
