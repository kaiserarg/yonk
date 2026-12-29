//! Bead yonk-1lp83.178: one side makes a TypeScript method static, and the
//! other adds a call of it on `const k = new K()`, on a `k: a.K` or on `this`.
//! Git merges both cleanly. Every case checks git's own merged text, with the
//! changing side on either side.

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
const B: &str = "  b(): number {\n    return 3;\n  }\n";
const THIS: &str = "  b(): number {\n    return this.run();\n  }\n";
const BASE: &str = "export const u = 0;\n";
const NEW: &str = "import { K } from './a';\nconst k = new K();\nexport const u = k.run();\n";
const QUALIFIED: &str =
    "import * as a from './a';\nexport function u(k: a.K) {\n  return k.run();\n}\n";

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
        "yonk-static-ecma-receivers-{}-{}",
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

/// The other side replaces the method `b` of the class with `b`.
fn in_class(b: &str) -> Vec<File> {
    let using = INSTANCE.replace(B, b);
    vec![file("a.ts", INSTANCE, &made_static(INSTANCE), &using)]
}

/// The other side makes `b` run `body`.
fn in_method(body: &str) -> Vec<File> {
    in_class(&format!("  b() {{\n    {body}\n  }}\n"))
}

/// The smallest case of each receiver.
fn each() -> [Vec<File>; 3] {
    [uses(NEW), uses(QUALIFIED), in_class(THIS)]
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

#[test]
fn a_call_on_a_new_local_is_reported() {
    let base = "export class K {\n  run(): number {\n    return 1;\n  }\n}\n";
    let home = file("a.ts", base, &made_static(base), base);
    assert_broken(&[home, user(NEW)], "`k.run()`");
}

#[test]
fn a_call_on_a_parameter_with_a_qualified_type_is_reported() {
    let base = "export class K {\n  run(): number {\n    return 1;\n  }\n}\n";
    let home = file("a.ts", base, &made_static(base), base);
    assert_broken(&[home, user(QUALIFIED)], "`k.run()`");
}

#[test]
fn a_call_on_this_is_reported() {
    assert_broken(&in_class(THIS), "`this.run()`");
}

#[test]
fn every_form_of_a_new_local_is_reported() {
    for added in [
        "const k = new K(1);\nk.run();",
        "export const k = new K();\nk.run();",
        "export function f() {\n  const k = new K();\n  return () => k.run();\n}",
        "const k = new K();\nk?.run();",
        "const k = new K();\nlog(k.other, K.name);\nk.run();",
    ] {
        assert_broken(&by_name(added), "`k.run()`");
    }
    let text = "import { K as V } from './a';\nconst k = new V();\nk.run();\n";
    assert_broken(&uses(text), "`k.run()`");
    let two = by_name("const k = new K();\nexport const u = k.run() + k.run();");
    assert_broken(&two, "2 calls of it, such as `k.run()`");
    // In the file of the class.
    let using = format!("{INSTANCE}\nconst k = new K();\nk.run();\n");
    let files = [file("a.ts", INSTANCE, &made_static(INSTANCE), &using)];
    assert_broken(&files, "`k.run()`");
}

#[test]
fn every_form_of_a_qualified_type_is_reported() {
    for added in [
        "const k: a.K = make();\nk.run();",
        "export const f = (k?: a.K) => k?.run();",
        // Nothing done to the class changes its instances.
        "export const f = (k: a.K) => [a.K.name, new a.K(), g(a.K), k.run()];",
    ] {
        assert_broken(&by_namespace(added), "`k.run()`");
    }
    let text = QUALIFIED.replace("import *", "import type *");
    assert_broken(&uses(&text), "`k.run()`");
    let text = format!("import {{ K }} from './a';\n{QUALIFIED}");
    assert_broken(&uses(&text), "`k.run()`");
    let two = by_namespace("export const f = (k: a.K) => k.run() + k.run();");
    assert_broken(&two, "2 calls of it, such as `k.run()`");
}

#[test]
fn every_form_of_this_is_reported() {
    for body in [
        "return [1].map((n) => n + this.run());",
        "if (this.count) {\n      return (this).run();\n    }",
        "return this!.run();",
    ] {
        assert_broken(&in_method(body), "`this.run()`");
    }
    for b in [
        "  constructor() {\n    this.run();\n  }\n",
        "  get b() {\n    return this.run();\n  }\n",
        "  b(n: number) {\n    return this.run();\n  }\n",
    ] {
        assert_broken(&in_class(b), "`this.run()`");
    }
    let two = in_method("return this.run() + this.run();");
    assert_broken(&two, "2 calls of it, such as `this.run()`");
    // `new K()` isn't needed.
    let files = replaced(&in_class(THIS), "export class", "export abstract class");
    assert_broken(&files, "`this.run()`");
}

#[test]
fn a_call_on_this_beside_one_the_other_side_fixed_is_reported() {
    let base = INSTANCE.replace("return 2", "return this.run()");
    let making = made_static(&base).replace("this.run()", "K.run()");
    let using = base.replace(B, THIS);
    assert_broken(&[file("a.ts", &base, &making, &using)], "`this.run()`");
}

/// "Do not flag": a `let k = new K()` that is assigned again.
#[test]
fn a_let_or_another_initializer_is_silent() {
    for added in [
        "let k = new K();\nk = make();\nk.run();",
        "let k = new K();\nk.run();",
        "var k = new K();\nk.run();",
        "const k = new K() as any;\nk.run();",
        "const k: any = new K();\nk.run();",
        "const k = c ? new K() : make();\nk.run();",
        "const k = new K().other;\nk.run();",
        "const { k } = new K();\nk.run();",
    ] {
        assert_silent(&by_name(added));
    }
    assert_silent(&by_namespace("const k = new a.K();\nk.run();"));
}

/// "Do not flag": `this` where it is something else.
#[test]
fn another_this_is_silent() {
    for b in [
        "  static b() {\n    return this.run();\n  }\n",
        "  static b = () => this.run();\n",
        "  b = () => this.run();\n",
        "  static {\n    this.run();\n  }\n",
        "  b(this: V) {\n    return this.run();\n  }\n",
        "  b(n = this.run()) {\n    return n;\n  }\n",
    ] {
        assert_silent(&in_class(b));
    }
    for body in [
        "return function () {\n      return this.run();\n    };",
        "function f() {\n      return this.run();\n    }",
        "return function* () {\n      yield this.run();\n    };",
        "function* f() {\n      yield this.run();\n    }",
        "return { run: g, c() {\n      return this.run();\n    } };",
        "return class {\n      c() {\n        return this.run();\n      }\n    };",
        "class V {\n      c() {\n        return this.run();\n      }\n    }",
        "class V {\n      c = () => this.run();\n    }",
    ] {
        assert_silent(&in_method(body));
    }
    // In another class of the file.
    let other = "\nclass V {\n  c() {\n    return this.run();\n  }\n}\n";
    let using = format!("{INSTANCE}{other}");
    assert_silent(&[file("a.ts", INSTANCE, &made_static(INSTANCE), &using)]);
}

/// "Do not flag": a class that may have the member anyway.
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
        let text = "import './a';\ndeclare module './a' {\n  interface K {\n    run(): 1;\n  }\n}\n";
        let mut files = files;
        files.push(file("c.ts", text, text, text));
        assert_silent(&files);
    }
}

/// "Do not flag": a namespace import used as a value, or another binding of
/// its name.
#[test]
fn a_namespace_in_doubt_is_silent() {
    for added in [
        "f(a);",
        "const o = { a };",
        "export const g = (a: any) => a;",
        "export function g() {\n  const a = make();\n}",
        "namespace N.a {\n  export class K {}\n}",
        "namespace N.a.b {\n  export class K {}\n}",
        "namespace a.b.c {\n  export class K {}\n}",
        "namespace N {\n  namespace a {\n    export class K {}\n  }\n}",
    ] {
        let added = format!("{added}\nexport const u = (k: a.K) => k.run();");
        assert_silent(&by_namespace(&added));
    }
    let nested = "namespace N.a {\n  export class K {\n    run() {}\n  }\n  export const u = (k: a.K) => k.run();\n}";
    assert_silent(&by_namespace(nested));
    let two = format!("import * as b from './a';\n{QUALIFIED}");
    assert_silent(&uses(&two));
    for source in ["./b", "a", "@/a"] {
        assert_silent(&uses(&QUALIFIED.replace("./a", source)));
    }
    assert_silent(&uses(&QUALIFIED.replace("* as a", "a")));
}

/// The same binding hides a static call.
#[test]
fn a_static_call_beside_a_dotted_namespace_is_silent() {
    let using = "import * as a from './a';\nnamespace N.a {\n  export const u = a.K.run();\n}\n";
    let home = file("a.ts", &made_static(INSTANCE), INSTANCE, &made_static(INSTANCE));
    assert_silent(&[home, user(using)]);
}

/// "Do not flag": a call that allows for a missing method.
#[test]
fn an_optional_call_is_silent() {
    for files in each() {
        let files: Vec<File> = files
            .into_iter()
            .map(|f| File {
                using: f.using.replace(".run()", ".run?.()"),
                ..f
            })
            .collect();
        assert_silent(&files);
    }
}

/// "Do not flag": a `K` that a local shadows.
#[test]
fn a_shadowed_class_is_silent() {
    for added in [
        "export function f(K: any) {\n  const k = new K();\n  k.run();\n}",
        "export function f() {\n  const K = make();\n  const k = new K();\n  k.run();\n}",
        "export function f() {\n  class K {}\n  const k = new K();\n  k.run();\n}",
    ] {
        assert_silent(&by_name(added));
    }
    assert_silent(&uses("const k = new K();\nk.run();\n"));
}

/// "Do not flag": anything unclear.
#[test]
fn a_receiver_in_doubt_is_silent() {
    for added in [
        // Narrowed to a subclass, which may have the method.
        "const k = new K();\nisV(k) && k.run();",
        "const k = new K();\nk instanceof V && k.run();",
        "if (isSub(K)) {\n  const k = new K();\n  k.run();\n}",
        "if (K === V) {\n  const k = new K();\n  k.run();\n}",
        "switch (K) {\n  case V: {\n    const k = new K();\n    k.run();\n  }\n}",
        // Another `k`.
        "const k = new K();\nxs.map((k) => k.run());",
        // The error is expected.
        "const k = new K();\n// @ts-ignore\nk.run();",
    ] {
        assert_silent(&by_name(added));
    }
    // A type can't be constructed: broken all along.
    for import in ["import type { K }", "import { type K }"] {
        assert_silent(&uses(&NEW.replace("import { K }", import)));
    }
    for added in [
        "export const f = (k: a.K) => isV(k) && k.run();",
        "export const f = (k: a.K | V) => k.run();",
        "export const f = (k: a.b.K) => k.run();",
        "export const f = (k: a.V) => k.run();",
        "// @ts-expect-error\nexport const f = (k: a.K) => k.run();",
    ] {
        assert_silent(&by_namespace(added));
    }
    for body in [
        "return isV(this) && this.run();",
        "return this instanceof V && this.run();",
        "return this.isV() && this.run();",
        "switch (this) {\n      case v:\n        this.run();\n    }",
        "return (this as any).run();",
        "return this.run;",
        "// @ts-ignore\n    return this.run();",
    ] {
        assert_silent(&in_method(body));
    }
}

/// `new K()` may be an error whatever the merge does.
#[test]
fn a_class_that_cannot_be_constructed_is_silent() {
    for (from, to) in [
        ("export class", "export abstract class"),
        ("class K {\n", "class K {\n  private constructor() {}\n"),
        ("class K {\n", "class K {\n  protected constructor(a: string) {}\n"),
    ] {
        assert_silent(&replaced(&uses(NEW), from, to));
        // A written type doesn't need the constructor.
        assert_broken(&replaced(&uses(QUALIFIED), from, to), "`k.run()`");
    }
    let public = "class K {\n  public constructor() {}\n";
    assert_broken(&replaced(&uses(NEW), "class K {\n", public), "`k.run()`");
}

/// JavaScript may give an instance the method.
#[test]
fn javascript_is_silent() {
    let js = |f: &File, path| File { path, ..f.clone() };
    let untyped = |files: Vec<File>| replaced(&files, "(): number", "()");
    let files = untyped(uses(NEW));
    assert_silent(&[js(&files[0], "a.js"), js(&files[1], "u.js")]);
    assert_silent(&[js(&files[0], "a.js"), files[1].clone()]);
    assert_silent(&[files[0].clone(), js(&files[1], "u.js")]);
    let files = in_class(&THIS.replace(": number", ""));
    assert_silent(&[js(&untyped(files)[0], "a.js")]);
}

#[test]
fn what_the_merge_did_not_break_is_silent() {
    for text in [NEW, QUALIFIED] {
        // Only one side changes anything: the changing side, or the using side.
        assert_silent(&[home(), file("u.ts", BASE, text, BASE)]);
        assert_silent(&[
            file("a.ts", INSTANCE, INSTANCE, &made_static(INSTANCE)),
            user(text),
        ]);
        // Broken before the merge: the call is in base already.
        let edited = format!("{text}export const other = 1;\n");
        assert_silent(&[home(), file("u.ts", text, text, text)]);
        assert_silent(&[home(), file("u.ts", text, text, &edited)]);
        // Both sides add the call.
        assert_silent(&[home(), file("u.ts", BASE, text, text)]);
        // The call only moved.
        assert_silent(&[home(), file("v.ts", text, text, ""), user(text)]);
        // The using side made the same change.
        let made = made_static(INSTANCE);
        assert_silent(&[file("a.ts", INSTANCE, &made, &made), user(text)]);
    }
    let with = INSTANCE.replace(B, THIS);
    let made = made_static(&with);
    let one = |base: &str, making: &str, using: &str| {
        assert_silent(&[file("a.ts", base, making, using)]);
    };
    one(INSTANCE, &made, INSTANCE);
    one(INSTANCE, INSTANCE, &made);
    one(&with, &made, &with);
    one(&with, &made, &format!("{with}export const other = 1;\n"));
    one(INSTANCE, &made, &with);
    // Moved out of the class.
    let moved = "import { K } from './a';\nexport const u = (k: K) => k.run();\n";
    assert_silent(&[file("a.ts", &with, &made, INSTANCE), user(moved)]);
    // The changing side has another such call left.
    let old = INSTANCE.replace("return 2", "return this.run()");
    one(&old, &made_static(&old), &old.replace(B, THIS));
}

/// In base, a call that can't be judged must not look like none.
#[test]
fn a_call_that_was_in_doubt_in_base_is_silent() {
    let old = format!("{NEW}export const g = isSub(K);\n");
    let new = format!("{NEW}export const g = w.run();\n");
    assert_silent(&[home(), file("u.ts", &old, &old, &new)]);
    let old = format!("{QUALIFIED}export const g = f(a);\n");
    let new = format!("{QUALIFIED}export const g = w.run();\n");
    assert_silent(&[home(), file("u.ts", &old, &old, &new)]);
}
