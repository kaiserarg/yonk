//! Bead yonk-1lp83.367: one side turns a TypeScript method into a getter and
//! the other adds a call of it on an imported `k`, which the class's own file
//! exports as `export const k = new K()`. Git merges both cleanly. Every case
//! checks git's own merged text, with the changing side on either side.

use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::parse::parse_entities;
use yonk_core::Language;

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

const METHOD: &str = "  size(): number {\n    return 1;\n  }\n";
/// The getter with a written type, and below one that only returns a literal.
const GETTER: &str = "  get size(): number {\n    return 1;\n  }\n";
const LITERAL: &str = "  get size() {\n    return 1;\n  }\n";
const INSTANCE: &str = "export const k = new K();\n";
const CALL: &str = "import { k } from './a.js';\nexport const v = k.size();\n";
const NONE: &str = "export const u = 0;\n";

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
        "yonk-member-kind-ecma-exported-instance-{}-{}",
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

/// Exactly one finding, for `K.size` in the file `path`, in both orders.
/// `added` is what its message says of the side that adds the call.
fn assert_broken_in(files: &[File], path: &str, added: &str) {
    for side in SIDES {
        let what: Vec<_> = files.iter().map(|f| &f.using).collect();
        let found = check_files(files, side);
        assert_eq!(found.len(), 1, "({side:?}) {found:?}\n{what:#?}");
        let f = &found[0];
        assert_eq!(f.kind, FindingKind::ArityMismatch, "{what:#?}");
        assert_eq!(f.symbol, "K.size", "{what:#?}");
        assert_eq!(f.side, Some(side), "{what:#?}");
        assert_eq!(f.path.as_deref(), Some(path), "{what:#?}");
        let (x, y) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = format!("{x} made `K.size` a getter, but {y} added {added}");
        assert_eq!(f.message, want, "{what:#?}");
    }
}

fn assert_broken(files: &[File], added: &str) {
    assert_broken_in(files, "u.ts", added);
}

/// No finding in either order, with files that can all be read.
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

/// `a.ts`: `K`, starting with `head`, whose method becomes `after`, then `rest`.
fn home(head: &str, after: &str, rest: &str) -> File {
    let text = |member: &str| format!("{head} {{\n{member}}}\n{rest}");
    file("a.ts", &text(METHOD), &text(after), &text(METHOD))
}

/// A file that only the using side changes.
fn user(path: &'static str, text: &str) -> File {
    file(path, NONE, NONE, text)
}

/// `K` and `k`, with each kind of getter, and `u.ts` with `text`.
fn uses(text: &str) -> [Vec<File>; 2] {
    [GETTER, LITERAL].map(|getter| {
        vec![
            home("export class K", getter, INSTANCE),
            user("u.ts", text),
        ]
    })
}

/// [`CALL`], with `rest` after `K` in `a.ts`, and each kind of getter.
fn exports(head: &str, rest: &str) -> [Vec<File>; 2] {
    [GETTER, LITERAL].map(|getter| vec![home(head, getter, rest), user("u.ts", CALL)])
}

fn all_broken(cases: [Vec<File>; 2], added: &str) {
    for files in cases {
        assert_broken(&files, added);
    }
}

fn all_silent(cases: [Vec<File>; 2]) {
    for files in cases {
        assert_silent(&files);
    }
}

/// The case of the bead, as it is written there.
#[test]
fn the_smallest_case_is_reported() {
    let base = "export class K { size() { return 1; } }\nexport const k = new K();\n";
    let making = "export class K { get size() { return 1; } }\nexport const k = new K();\n";
    let z = "export const z = 1;\n";
    let using =
        "import { k } from \"./a.js\";\nexport const v = k.size();\nexport const z = 1;\n";
    let files = [file("a.ts", base, making, base), file("b.ts", z, z, using)];
    assert_broken_in(&files, "b.ts", "a call `k.size()`");
}

#[test]
fn every_form_of_the_export_is_reported() {
    for (head, rest) in [
        ("export class K", INSTANCE),
        ("export class K", "export const k: K = new K();\n"),
        ("export class K", "export const k = new K(1);\n"),
        ("export class K", "export const n = 0, k = new K();\n"),
        ("export class K<T>", "export const k = new K<string>();\n"),
        ("class K", INSTANCE),
        ("export default class K", INSTANCE),
    ] {
        all_broken(exports(head, rest), "a call `k.size()`");
    }
}

#[test]
fn every_literal_getter_is_reported() {
    for value in ["1", "'a'", "`a`", "true", "false /* no */"] {
        let getter = format!("  get size() {{\n    // Why.\n    return {value};\n  }}\n");
        // A setter of another name says nothing.
        let more = format!("{getter}  set other(v: any) {{}}\n");
        for getter in [getter, more] {
            let k = home("export class K", &getter, INSTANCE);
            assert_broken(&[k, user("u.ts", CALL)], "a call `k.size()`");
        }
    }
}

#[test]
fn every_form_of_the_use_is_reported() {
    let call = "a call `k.size()`";
    for text in [
        "import { k } from './a';\nk.size();\n",
        "import { k, K } from './a';\nexport const v = k.size();\nexport let w: K;\n",
        "import { K } from './a';\nimport { k } from './a';\nk.size();\ng(K);\n",
        "import d, { other, k } from './a';\nk.size();\n",
        "import { k } from './a';\nexport function f() {\n  return k.size();\n}\n",
        "import { k } from './a';\nexport const f = () => k.size() + g(k);\n",
    ] {
        all_broken(uses(text), call);
    }
    let alias = "import { k as m } from './a';\nm.size();\n";
    all_broken(uses(alias), "a call `m.size()`");
    let two = "import { k } from './a';\nk.size();\nk.size();\n";
    all_broken(uses(two), "2 calls of it, such as `k.size()`");
    let js = [
        home("export class K", LITERAL, INSTANCE),
        user("u.js", CALL),
    ];
    assert_broken_in(&js, "u.js", call);
}

/// An imported `k` and a receiver that was reported before it, in one file.
#[test]
fn other_receivers_count_beside_an_instance() {
    let text =
        "import { K, k } from './a';\nk.size();\nexport const f = (u: K) => u.size();\n";
    let [typed, literal] = uses(text);
    assert_broken(&typed, "2 calls of it, such as `k.size()`");
    assert_broken(&literal, "a call `k.size()`");
}

#[test]
fn an_export_that_may_be_no_instance_is_silent() {
    for rest in [
        "export const k: Other = new K();\n",
        "export const k: any = new K();\n",
        "export const k: K | Other = new K();\n",
        "export let k = new K();\n",
        "export var k = new K();\n",
        "export const k = new K() as Other;\n",
        "export const k = make();\n",
        "export const k = new Other();\n",
        "export const k = ok ? new K() : o;\n",
        "export const { k } = new K();\n",
        "const k = new K();\n",
        // Still limits, which the module's docs list.
        "const k = new K();\nexport { k };\n",
        "const k = new K();\nexport default k;\n",
    ] {
        all_silent(exports("export class K", rest));
    }
    all_silent(exports(
        "class B {}\nexport class K extends B",
        INSTANCE,
    ));
    let guard = format!("{INSTANCE}export class L {{\n  isL(): this is L {{\n    return true;\n  }}\n}}\n");
    all_silent(exports("export class K", &guard));
}

#[test]
fn an_instance_on_one_side_only_is_silent() {
    let text = |member: &str, k: &str| format!("export class K {{\n{member}}}\n{k}");
    let other = "export const k = make();\n";
    for getter in [GETTER, LITERAL] {
        let a = file(
            "a.ts",
            &text(METHOD, other),
            &text(getter, INSTANCE),
            &text(METHOD, other),
        );
        assert_silent(&[a, user("u.ts", CALL)]);
    }
}

#[test]
fn a_getter_that_may_return_a_function_is_silent() {
    for getter in [
        "  get size() {\n    return g;\n  }\n",
        "  get size() {\n    return () => 1;\n  }\n",
        "  get size() {\n    if (g) return 1;\n    return 2;\n  }\n",
        "  get size() {\n    return;\n  }\n",
        "  get size() {}\n",
        "  get size(): any {\n    return 1;\n  }\n",
        "  get size(): Size {\n    return 1;\n  }\n",
        "  get size() {\n    return 1;\n  }\n  set size(v: any) {}\n",
        "  set size(v: any) {}\n  get size() {\n    return 1;\n  }\n",
        "  get size() {\n    return 1;\n  }\n  set 'size'(v: any) {}\n",
    ] {
        let k = home("export class K", getter, INSTANCE);
        assert_silent(&[k, user("u.ts", CALL)]);
    }
    // In JavaScript a comment may give the getter any type.
    let mut k = home("export class K", LITERAL, INSTANCE);
    k.path = "a.js";
    for f in [&mut k.base, &mut k.making, &mut k.using] {
        *f = f.replace(": number", "");
    }
    assert_silent(&[k, user("u.ts", CALL)]);
}

#[test]
fn a_file_that_sets_up_mocks_is_silent() {
    for mock in ["vi.mock('./a.js');\n", "mock.module('./a.js', () => ({}));\n"] {
        all_silent(uses(&format!("{CALL}{mock}")));
        // Also one that no longer does: its old call is not new.
        for getter in [GETTER, LITERAL] {
            let old = format!("{CALL}{mock}");
            let new = format!("{CALL}x.size();\n");
            assert_silent(&[
                home("export class K", getter, INSTANCE),
                file("u.ts", &old, &old, &new),
            ]);
        }
    }
}

#[test]
fn an_import_of_something_else_is_silent() {
    for import in [
        "import type { k } from './a';",
        "import { type k } from './a';",
        "import { k } from './other';",
        "import { k } from './other/a';",
        "import { k } from 'a';",
        "import { k } from '@/a';",
        "import { other as k } from './a';",
        "import k from './a';",
        "",
    ] {
        all_silent(uses(&format!("{import}\nexport const v = k.size();\n")));
    }
    // Still a limit, which the module's docs list.
    all_silent(uses("import * as a from './a';\na.k.size();\n"));
}

#[test]
fn a_barrel_or_an_ambiguous_path_is_silent() {
    let barrel = "export * from './a';\n";
    for mut files in uses(&CALL.replace("./a.js", "./index")) {
        files.push(file("index.ts", barrel, barrel, barrel));
        assert_silent(&files);
    }
    // `./a` fits two files.
    for mut files in uses(CALL) {
        files.push(file("a.tsx", NONE, NONE, NONE));
        assert_silent(&files);
    }
}

#[test]
fn a_name_that_is_bound_again_is_silent() {
    for inner in [
        "function g(k: any) {\n  k.size();\n}\n",
        "function g() {\n  const k = make();\n  k.size();\n}\n",
        "function g() {\n  const { k } = make();\n  k.size();\n}\n",
        "xs.map((k) => k.size());\n",
        "try {} catch (k) {\n  k.size();\n}\n",
    ] {
        all_silent(uses(&format!("import {{ k }} from './a';\n{inner}")));
        all_silent(uses(&format!("{CALL}{inner}")));
    }
}

#[test]
fn what_is_no_plain_call_is_silent() {
    for used in ["k?.size()", "k.size?.()", "k.size", "g(k.size)", "k.size + 1", "k.other()"] {
        all_silent(uses(&format!("import {{ k }} from './a';\n{used};\n")));
    }
}

#[test]
fn what_the_merge_did_not_break_is_silent() {
    let text = |member: &str| format!("export class K {{\n{member}}}\n{INSTANCE}");
    let method = text(METHOD);
    for getter in [text(GETTER), text(LITERAL)] {
        for (a, u) in [
            // One side makes both changes, or only one of them is made.
            ([&method, &getter, &method], [NONE, CALL, NONE]),
            ([&method, &method, &getter], [NONE, NONE, CALL]),
            ([&method, &getter, &method], [NONE, NONE, NONE]),
            ([&method, &method, &method], [NONE, NONE, CALL]),
            // The call is in base already.
            ([&method, &getter, &method], [CALL, CALL, CALL]),
            ([&getter, &getter, &getter], [CALL, CALL, CALL]),
            // Both sides add the call.
            ([&method, &getter, &method], [NONE, CALL, CALL]),
            // The using side has the getter too.
            ([&method, &getter, &getter], [NONE, NONE, CALL]),
        ] {
            assert_silent(&[
                file("a.ts", a[0], a[1], a[2]),
                file("u.ts", u[0], u[1], u[2]),
            ]);
        }
        let shadow = format!("{CALL}function g(k: any) {{}}\n");
        for (old, new) in [
            // An old call in a file that the using side edits elsewhere.
            (CALL.to_string(), format!("{CALL}export const w = 1;\n")),
            (CALL.to_string(), format!("{CALL}x.size();\n")),
            // Base also binds the name otherwise.
            (shadow, format!("{CALL}x.size();\n")),
        ] {
            assert_silent(&[
                file("a.ts", &method, &getter, &method),
                file("u.ts", &old, &old, &new),
            ]);
        }
    }
}

#[test]
fn an_untyped_getter_counts_for_no_other_receiver() {
    for text in [
        "new K().size();\n",
        "const l = new K();\nl.size();\n",
        "export const f = (u: K) => u.size();\n",
        "class L extends K {\n  f() {\n    return this.size();\n  }\n}\n",
    ] {
        for import in ["import { K } from './a';\n", "import { K, k } from './a';\n"] {
            for rest in ["", INSTANCE] {
                let k = home("export class K", LITERAL, rest);
                assert_silent(&[k, user("u.ts", &format!("{import}{text}"))]);
            }
        }
    }
    // Nor for uses in the class's own file.
    let text = |member: &str, call: &str| {
        format!("export class K {{\n{member}\n  a = 0;\n\n  f() {{\n    return {call};\n  }}\n}}\n{INSTANCE}")
    };
    for call in ["this.size()", "k.size()"] {
        assert_silent(&[file(
            "a.ts",
            &text(METHOD, "0"),
            &text(LITERAL, "0"),
            &text(METHOD, call),
        )]);
    }
}
