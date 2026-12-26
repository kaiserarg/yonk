//! Bead yonk-1lp83.296: one side turns a TypeScript method into a getter and
//! the other adds a call of it on a parameter `k: a.K`, through
//! `import * as a`, or after `let k = new K()`. Git merges both cleanly. Every
//! case checks git's own merged text, with the changing side on either side.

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
const IMPORT: &str = "import { K } from './a.js';\n";
const SPACE: &str = "import * as a from './a';\n";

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
        "yonk-member-kind-ecma-let-namespace-{}-{}",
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

/// `a.ts`, where `K` starts with `head` and its member `before` becomes `after`.
fn home(head: &str, before: &str, after: &str) -> File {
    let text = |member: &str| format!("{head} {{\n{member}}}\n");
    file("a.ts", &text(before), &text(after), &text(before))
}

/// A file that only the using side changes, from the text of the bead.
fn user(path: &'static str, text: &str) -> File {
    let base = "export const u = 0;\n";
    file(path, base, base, text)
}

/// The method becomes a getter, and `u.ts` is `text`.
fn raw(text: &str) -> Vec<File> {
    vec![
        home("export class K", METHOD, GETTER),
        user("u.ts", text),
    ]
}

/// [`raw`], with the import of `K` before `text`.
fn uses(text: &str) -> Vec<File> {
    raw(&format!("{IMPORT}{text}"))
}

/// [`raw`], with the namespace import before `text`.
fn in_space(text: &str) -> Vec<File> {
    raw(&format!("{SPACE}{text}"))
}

/// One user for each new form of the receiver.
fn forms() -> [String; 2] {
    [
        format!("{IMPORT}let k = new K();\nexport const v = k.size();\n"),
        format!("{SPACE}export function f(k: a.K) {{\n  return k.size();\n}}\n"),
    ]
}

/// The cases of the bead, as they are written there.
#[test]
fn the_smallest_cases_are_reported() {
    let base = "export class K {\n  size(): number {\n    return 1;\n  }\n}\n";
    let making = "export class K {\n  get size(): number {\n    return 1;\n  }\n}\n";
    let z = "export function z(): number {\n  return 0;\n}\n";
    for using in [
        "import * as a from \"./a\";\n\nexport function z(): number {\n  return 0;\n}\n\nexport function f(k: a.K) {\n  return k.size();\n}\n",
        "import { K } from \"./a\";\n\nexport function z(): number {\n  return 0;\n}\n\nexport function f() {\n  let k = new K();\n  return k.size();\n}\n",
    ] {
        let files = [file("a.ts", base, making, base), file("b.ts", z, z, using)];
        assert_broken_in(&files, "b.ts", "a call `k.size()`");
    }
}

#[test]
fn every_form_of_let_is_reported() {
    for text in [
        "export let k = new K();\nk.size();\n",
        "let k = new K(1);\nexport const f = () => k.size();\n",
        "let k = new K<string>();\nk.size();\n",
        "let n = 0, k = new K();\nn = 1;\nk.size();\n",
        "export function f() {\n  let k = new K();\n  return k.size();\n}\n",
    ] {
        assert_broken(&uses(text), "a call `k.size()`");
    }
    let js = user("u.js", &forms()[0]);
    let files = [home("export class K", METHOD, GETTER), js];
    assert_broken_in(&files, "u.js", "a call `k.size()`");
}

#[test]
fn every_form_of_the_namespace_type_is_reported() {
    let call = "a call `k.size()`";
    for text in [
        "export const f = (k: a.K) => k.size();\n",
        "export function f(k?: a.K) {\n  if (k) k.size();\n}\n",
        "const k: a.K = make();\nk.size();\n",
        "let k: a.K = new a.K();\nk.size();\n",
        "export class C {\n  f(k: a.K) {\n    return k.size();\n  }\n}\n",
        // Other uses of the namespace.
        "a.other();\nexport const f = (k: a.K, x: a.Other, l: a.K[]) => k.size();\n",
        "const o = { a: 1 };\nexport const f = (k: a.K) => k.size() + o.a;\n",
    ] {
        assert_broken(&in_space(text), call);
    }
    for import in [
        "import type * as a from './a';\n",
        "import d, * as a from './a.js';\n",
        "import { K } from './a';\nimport * as a from './a';\n",
        "import { K as V } from './a';\nimport * as a from './a';\n",
        "import * as a from './a';\nimport * as m from './m';\n",
    ] {
        let text = format!("{import}export const f = (k: a.K) => k.size();\n");
        assert_broken(&raw(&text), call);
    }
}

#[test]
fn several_calls_are_one_finding() {
    let two = "2 calls of it, such as `k.size()`";
    assert_broken(&uses("let k = new K();\nk.size();\nk.size();\n"), two);
    let text = "export const f = (k: a.K) => k.size() + k.size();\n";
    assert_broken(&in_space(text), two);
    // One through each import.
    let text = format!("{IMPORT}{SPACE}let k = new K();\nk.size();\nexport const f = (l: a.K) => l.size();\n");
    assert_broken(&raw(&text), two);
}

#[test]
fn a_getter_that_may_return_a_function_is_silent() {
    for after in [
        GETTER.replace(": number", ""),
        GETTER.replace("number", "any"),
        GETTER.replace("number", "() => number"),
        GETTER.replace("number", "Size"),
    ] {
        for text in forms() {
            let k = home("export class K", METHOD, &after);
            assert_silent(&[k, user("u.ts", &text)]);
        }
    }
}

#[test]
fn a_let_that_is_assigned_again_is_silent() {
    for again in [
        "k = other();\n",
        "k = new K();\n",
        "k ??= other();\n",
        "[k] = xs;\n",
        "({ k } = o);\n",
        "({ a: k } = o);\n",
        "for (k of xs) {}\n",
        "function g() {\n  k = other();\n}\n",
    ] {
        assert_silent(&uses(&format!("let k = new K();\n{again}k.size();\n")));
        assert_silent(&uses(&format!("let k = new K();\nk.size();\n{again}")));
    }
}

#[test]
fn a_let_whose_name_an_inner_scope_binds_is_silent() {
    for inner in [
        "function g() {\n  let k = make();\n  k.size();\n}\n",
        "function g() {\n  const { k } = make();\n  k.size();\n}\n",
        "function g() {\n  const [k] = make();\n  k.size();\n}\n",
        "function g(k: any) {\n  k.size();\n}\n",
        "xs.map((k) => k.size());\n",
        "xs.map(k => k.size());\n",
        "try {} catch (k) {\n  k.size();\n}\n",
        "for (const k of xs) k.size();\n",
    ] {
        assert_silent(&uses(&format!("let k = new K();\n{inner}")));
    }
}

#[test]
fn what_is_no_plain_let_is_silent() {
    for text in [
        "var k = new K();\nk.size();\n",
        "for (let k = new K();;) {\n  k.size();\n}\n",
        "let k: Other = new K();\nk.size();\n",
        "let k = ok ? new K() : other;\nk.size();\n",
        "let k;\nk = new K();\nk.size();\n",
        "let k = new K();\nk?.size();\n",
        "{\n  let k = new K();\n}\nk.size();\n",
    ] {
        assert_silent(&uses(text));
    }
    for mock in ["vi.mock('./a.js');\n", "mock.module('./a.js', () => ({}));\n"] {
        assert_silent(&raw(&format!("{}{mock}", forms()[0])));
    }
}

#[test]
fn a_class_with_a_base_is_silent() {
    for before in [
        "class B {\n  size(): number {\n    return 0;\n  }\n}\nexport class K extends B",
        "import { B } from './b';\nexport class K extends B",
    ] {
        for text in forms() {
            let k = home(before, METHOD, GETTER);
            assert_silent(&[k, user("u.ts", &text)]);
        }
    }
}

#[test]
fn a_barrel_file_is_silent() {
    let barrel = "export * from './a';\n";
    for text in forms() {
        let text = text.replace("'./a.js'", "'./index'").replace("'./a'", "'./index'");
        assert!(text.contains("./index"));
        let mut files = raw(&text);
        files.push(file("index.ts", barrel, barrel, barrel));
        assert_silent(&files);
        // Also when the merge changes it.
        files.pop();
        files.push(file("index.ts", "", "", barrel));
        assert_silent(&files);
    }
}

#[test]
fn a_namespace_that_may_be_of_another_file_is_silent() {
    let call = "export const f = (k: a.K) => k.size();\n";
    for source in ["./other/a", "a", "@/a", "./index"] {
        assert_silent(&raw(&format!("import * as a from '{source}';\n{call}")));
    }
    assert_silent(&raw(&format!("import a from './a';\n{call}")));
    assert_silent(&raw(call));
    // `./a` fits two files.
    let mut files = in_space(call);
    let other = "export const b = 1;\n";
    files.push(file("a.tsx", other, other, other));
    assert_silent(&files);
    // The class is not exported by its name.
    for head in ["class K", "export default class K"] {
        assert_silent(&[
            home(head, METHOD, GETTER),
            user("u.ts", &format!("{SPACE}{call}")),
        ]);
    }
}

#[test]
fn a_namespace_name_that_is_used_otherwise_is_silent() {
    let call = "export const f = (k: a.K) => k.size();\n";
    for more in [
        "g(a);\n",
        "const o = { a };\n",
        "function g(a: any) {}\n",
        "function g() {\n  const a = 1;\n}\n",
        "namespace m {\n  namespace a {\n    export class K {}\n  }\n}\n",
        "namespace m {\n  import a = other;\n}\n",
        "let x: a.b.K;\n",
        "export { a };\n",
    ] {
        assert_silent(&in_space(&format!("{call}{more}")));
        assert_silent(&in_space(&format!("{more}{call}")));
    }
    assert_silent(&in_space("export const f = (a: a.K) => a.size();\n"));
}

#[test]
fn another_type_than_the_class_is_silent() {
    for ty in [
        "a.K[]", "a.K | null", "m.K", "a.b.K", "a.Other", "typeof a.K", "Partial<a.K>",
    ] {
        let text = format!("export const f = (k: {ty}) => k.size();\n");
        assert_silent(&in_space(&text));
    }
    // The name in the namespace is the exported one.
    let text = "import { K as V } from './a';\nexport const f = (k: a.V) => k.size();\n";
    assert_silent(&in_space(text));
    for text in [
        "export const f = (k: a.K) => { k = other(); k.size(); };\n",
        "export const f = (k: a.K) => xs.map((k) => k.size());\n",
        "export const f = (k: a.K) => k?.size();\n",
        "export const f = (k: a.K) => k.size;\n",
    ] {
        assert_silent(&in_space(text));
    }
}

/// Still limits, which the module's docs list.
#[test]
fn other_uses_of_the_namespace_are_silent() {
    for text in [
        "new a.K().size();\n",
        "const k = new a.K();\nk.size();\n",
        "class L extends a.K {\n  f() {\n    return this.size();\n  }\n}\n",
    ] {
        assert_silent(&in_space(text));
    }
    for text in forms() {
        for before in ["  size = 1;\n", GETTER] {
            let k = home("export class K", before, METHOD);
            let read = text.replace("size()", "size + 1");
            assert_silent(&[k, user("u.ts", &read)]);
        }
    }
}

#[test]
fn what_the_merge_did_not_break_is_silent() {
    let text = |member: &str| format!("export class K {{\n{member}}}\n");
    let (method, getter) = (text(METHOD), text(GETTER));
    let none = "export const u = 0;\n";
    for call in &forms() {
        let call = call.as_str();
        for (a, u) in [
            // One side makes both changes, or only one of them is made.
            ([&method, &getter, &method], [none, call, none]),
            ([&method, &method, &getter], [none, none, call]),
            ([&method, &getter, &method], [none, none, none]),
            ([&method, &method, &method], [none, none, call]),
            // The call is in base already.
            ([&method, &getter, &method], [call, call, call]),
            ([&getter, &getter, &getter], [call, call, call]),
            // Both sides add the call.
            ([&method, &getter, &method], [none, call, call]),
            // The using side has the getter too.
            ([&method, &getter, &getter], [none, none, call]),
        ] {
            assert_silent(&[
                file("a.ts", a[0], a[1], a[2]),
                file("u.ts", u[0], u[1], u[2]),
            ]);
        }
        // An old call in a file that the using side edits elsewhere.
        let edited = format!("{call}export const w = 1;\n");
        assert_silent(&[
            file("a.ts", &method, &getter, &method),
            file("u.ts", call, call, &edited),
        ]);
    }
    // An old call whose receiver only gets its type now.
    let old = format!("{SPACE}export const f = (k: any) => k.size();\n");
    let typed = old.replace("any", "a.K");
    assert_silent(&[
        file("a.ts", &method, &getter, &method),
        file("u.ts", &old, &old, &typed),
    ]);
    // An old call on `a.K`, in a file whose base also used `a` otherwise.
    let old = format!("{SPACE}export const f = (k: a.K) => k.size();\n");
    assert_silent(&[
        file("a.ts", &method, &getter, &method),
        file(
            "u.ts",
            &format!("{old}g(a);\n"),
            &format!("{old}g(a);\n"),
            &format!("{old}x.size();\n"),
        ),
    ]);
}
