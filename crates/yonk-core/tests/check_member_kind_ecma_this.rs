//! Bead yonk-1lp83.131: one side turns a TypeScript method into a getter and
//! the other adds a call of it on `this`, inside the class. Git merges both
//! cleanly. Every case checks git's own merged text, with the changing side on
//! either side.

use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::parse::parse_entities;
use yonk_core::Language;

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

const METHOD: &str = "  size(): number {\n    return 1;\n  }\n";
const GETTER: &str = "  get size(): number {\n    return 1;\n  }\n";
/// Keeps the two sides' hunks apart.
const PAD: &str = "\n  other(): number {\n    return 0;\n  }\n\n";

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
        "yonk-member-kind-ecma-this-{}-{}",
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

/// One file: base, the side that changes the member, the side that uses it.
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

/// Exactly one finding, for `K.size` in `a.ts`, in both orders. `added` is what
/// its message says of the side that adds the call.
fn assert_broken(files: &[File], added: &str) {
    for side in SIDES {
        let what = &files[0].using;
        let found = check_files(files, side);
        assert_eq!(found.len(), 1, "({side:?}) {found:?}\n{what}");
        let f = &found[0];
        assert_eq!(f.kind, FindingKind::ArityMismatch, "{what}");
        assert_eq!(f.symbol, "K.size", "{what}");
        assert_eq!(f.side, Some(side), "{what}");
        assert_eq!(f.path.as_deref(), Some("a.ts"), "{what}");
        let (x, y) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = format!("{x} made `K.size` a getter, but {y} added {added}");
        assert_eq!(f.message, want, "{what}");
    }
}

fn assert_call(files: &[File]) {
    assert_broken(files, "a call `this.size()`");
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

/// `a.ts`: a class that starts with `head`, whose member `before` becomes
/// `after` on one side while the other adds the member `added`. `rest` follows
/// the class in every version.
fn class(head: &str, before: &str, after: &str, added: &str, rest: &str) -> Vec<File> {
    let text = |member: &str, added: &str| format!("{head} {{\n{member}{PAD}{added}}}\n{rest}");
    vec![file(
        "a.ts",
        &text(before, ""),
        &text(after, ""),
        &text(before, added),
    )]
}

fn adds(added: &str) -> Vec<File> {
    class("export class K", METHOD, GETTER, added, "")
}

/// A new method with the statements `body`.
fn in_method(body: &str) -> Vec<File> {
    adds(&format!("  f(l: L, xs: number[]) {{\n    {body}\n  }}\n"))
}

const CALLS: &str = "  f() {\n    return this.size();\n  }\n";

/// The case of the bead, as it is written there.
#[test]
fn the_smallest_case_is_reported() {
    let base = "export class K {\n  size(): number {\n    return 1;\n  }\n\n  other(): number {\n    return 0;\n  }\n}\n";
    let making = base.replace("size()", "get size()");
    let using = base.replace("return 0", "return this.size()");
    assert_call(&[file("a.ts", base, &making, &using)]);
}

#[test]
fn every_place_where_this_is_the_class_is_reported() {
    for added in [
        CALLS,
        "  f(xs: number[]) {\n    return xs.map((x) => x + this.size());\n  }\n",
        "  f = () => this.size();\n",
        "  total = this.size() + 1;\n",
        "  constructor() {\n    log(this.size());\n  }\n",
        "  get twice(): number {\n    return 2 * this.size();\n  }\n",
        "  async f() {\n    if (this.other()) {\n      await g((this.size)());\n    }\n  }\n",
        "  f() {\n    return this.size!() + this.v.length;\n  }\n",
        // The outer `this`, beside another one.
        "  f() {\n    return { a: this.size(), g() { return this.b; } };\n  }\n",
        // Narrowed in another member only.
        "  f() {\n    return this.size();\n  }\n\n  g(l: L) {\n    return this === l;\n  }\n",
    ] {
        assert_call(&adds(added));
    }
}

#[test]
fn every_form_of_the_class_is_reported() {
    for head in [
        "class K",
        "export default class K",
        "export abstract class K",
        "export class K<T>",
        "export class K implements I",
    ] {
        assert_call(&class(head, METHOD, GETTER, CALLS, ""));
    }
}

#[test]
fn several_calls_are_one_finding() {
    let files = in_method("return this.size() + this.size();");
    assert_broken(&files, "2 calls of it, such as `this.size()`");
}

#[test]
fn a_call_added_beside_an_old_one_is_reported() {
    let old = |call: &str| format!("\n  old() {{\n    return this.{call};\n  }}\n");
    let text = |member: &str, call: &str, added: &str| {
        format!(
            "export class K {{\n{member}{PAD}{}{PAD}{added}}}\n",
            old(call)
        )
        .replacen("other", "first", 1)
    };
    assert_call(&[file(
        "a.ts",
        &text(METHOD, "size()", ""),
        &text(GETTER, "size", ""),
        &text(METHOD, "size()", CALLS),
    )]);
}

#[test]
fn another_this_is_silent() {
    for body in [
        "return function () { return this.size(); };",
        "return function () { return () => this.size(); };",
        "function g() { return this.size(); }",
        "return function* () { yield this.size(); };",
        "function* g() { yield this.size(); }",
        "return { g() { return this.size(); } };",
        "return { get g() { return this.size(); } };",
        "return { g() { return () => this.size(); } };",
        "class N { size() { return 1; } g() { return this.size(); } }",
        "return class { size() { return 1; } g = this.size(); };",
        "return class { static { this.size(); } };",
    ] {
        assert_silent(&in_method(body));
    }
    for added in [
        "  g = function () {\n    return this.size();\n  };\n",
        "  g = { h() { return this.size(); } };\n",
        "  static f() {\n    return this.size();\n  }\n",
        "  static total = this.size();\n",
        "  static f = () => this.size();\n",
        "  static {\n    this.size();\n  }\n",
        "  f(this: L) {\n    return this.size();\n  }\n",
        "  f(n = this.size()) {\n    return n;\n  }\n",
    ] {
        assert_silent(&adds(added));
    }
}

#[test]
fn a_getter_that_may_return_a_function_is_silent() {
    let untyped = GETTER.replace(": number", "");
    assert_silent(&class("export class K", METHOD, &untyped, CALLS, ""));
    for ty in ["any", "() => number", "Size", "number | Size"] {
        let after = GETTER.replace("number", ty);
        assert_silent(&class("export class K", METHOD, &after, CALLS, ""));
    }
}

#[test]
fn a_class_with_other_members_is_silent() {
    for head in [
        "export class K extends B",
        "export class K extends B implements I",
        "export class K extends mix(B)",
    ] {
        assert_silent(&class(head, METHOD, GETTER, CALLS, ""));
    }
    let merged = "\nexport interface K {\n  more: string;\n}\n";
    assert_silent(&class("export class K", METHOD, GETTER, CALLS, merged));
    // A subclass may declare the member itself.
    let sub = |added: &str| format!("\nexport class S extends K {{\n  size = () => 1;\n{added}}}\n");
    let text = |member: &str, added: &str| {
        format!("export class K {{\n{member}{PAD}}}\n{}", sub(added))
    };
    assert_silent(&[file(
        "a.ts",
        &text(METHOD, ""),
        &text(GETTER, ""),
        &text(METHOD, CALLS),
    )]);
}

#[test]
fn a_this_that_may_be_narrowed_is_silent() {
    for body in [
        "if (this instanceof L) return this.size();",
        "if (isL(this)) return this.size();",
        "if (isL((this))) return xs.map(() => this.size());",
        "if (this === l) return this.size();",
        "if (l == this) return this.size();",
        "if (this.constructor === L) return this.size();",
        "if (this['constructor'] === L) return this.size();",
        "switch (this) { case l: return this.size(); }",
        // The narrowing comes later in the text, but earlier in the loop.
        "for (;;) { this.size(); if (!isL(this)) return; }",
    ] {
        assert_silent(&in_method(body));
    }
    let guard = "  isL(): this is L {\n    return true;\n  }\n\n";
    assert_silent(&adds(&format!("{guard}{CALLS}")));
    let guard = "  must(): asserts this is L {\n    check();\n  }\n\n";
    assert_silent(&adds(&format!("{guard}{CALLS}")));
}

#[test]
fn what_is_no_plain_call_is_silent() {
    for body in [
        "return this?.size();",
        "return this.size?.();",
        "return this.v.size();",
        "return this['size']();",
        "return new this.size();",
        "return this.size`a`;",
        "return this.size;",
        "return (this as L).size();",
    ] {
        assert_silent(&in_method(body));
    }
}

/// Still a limit: only calls of a new getter are looked for on `this`.
#[test]
fn a_property_read_of_a_new_method_is_silent() {
    let read = CALLS.replace("size()", "size + 1");
    for before in ["  size = 1;\n", GETTER] {
        assert_silent(&class("export class K", before, METHOD, &read, ""));
    }
}

#[test]
fn what_the_merge_did_not_break_is_silent() {
    let text = |member: &str, added: &str| format!("export class K {{\n{member}{PAD}{added}}}\n");
    let (base, getter) = (text(METHOD, ""), text(GETTER, ""));
    let (calls, both) = (text(METHOD, CALLS), text(GETTER, CALLS));
    for (base, making, using) in [
        // One side makes both changes, or only one of them is made.
        (&base, &both, &base),
        (&base, &base, &both),
        (&base, &getter, &base),
        (&base, &base, &calls),
        // The call is in base already.
        (&calls, &both, &calls),
        (&both, &both, &both),
        // Both sides add the call.
        (&base, &both, &calls),
        // The using side has the getter too.
        (&base, &getter, &both),
    ] {
        assert_silent(&[file("a.ts", base, making, using)]);
    }
    // An old call that another edit of the using side leaves as it is.
    let edited = calls.replace("return 0", "return 2");
    assert_silent(&[file("a.ts", &calls, &both, &edited)]);
}

#[test]
fn a_file_that_does_not_parse_is_silent() {
    let rest = "\nfunction (((\n";
    assert_none(&class("export class K", METHOD, GETTER, CALLS, rest));
}
