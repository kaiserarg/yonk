//! Bead yonk-1lp83.248: one side turns a TypeScript method into a getter and
//! the other adds a call of it on `new K()`, on a `const k = new K()` or on
//! `this` in a subclass. Git merges both cleanly. Every case checks git's own
//! merged text, with the changing side on either side.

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
const CALLS: &str = "  f() {\n    return this.size();\n  }\n";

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
        "yonk-member-kind-ecma-receivers-{}-{}",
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

/// One user for each new form of the receiver.
fn forms() -> [String; 3] {
    [
        format!("{IMPORT}export const v = new K().size();\n"),
        format!("{IMPORT}const k = new K();\nexport const v = k.size();\n"),
        format!("{IMPORT}export class L extends K {{\n{CALLS}}}\n"),
    ]
}

/// The cases of the bead, as they are written there.
#[test]
fn the_smallest_cases_are_reported() {
    let base = "export class K {\n  size(): number {\n    return 1;\n  }\n}\n";
    let making = "export class K {\n  get size(): number {\n    return 1;\n  }\n}\n";
    for (using, added) in [
        (
            "import { K } from './a.js';\nexport const v = new K().size();\n",
            "a call `new K().size()`",
        ),
        (
            "import { K } from './a.js';\nconst k = new K();\nexport const v = k.size();\n",
            "a call `k.size()`",
        ),
        (
            "import { K } from './a.js';\nexport class L extends K {\n  f(): number {\n    return this.size();\n  }\n}\n",
            "a call `this.size()`",
        ),
    ] {
        let a = file("a.ts", base, making, base);
        assert_broken(&[a, user("u.ts", using)], added);
    }
}

#[test]
fn every_form_of_new_is_reported() {
    for (text, label) in [
        ("export const v = (new K()).size();\n", "new K()"),
        ("export const v = new K()!.size();\n", "new K()"),
        ("export const v = (new K).size();\n", "new K()"),
        ("export const v = new K(1).size();\n", "new K(..)"),
        ("export const v = new K<string>().size();\n", "new K()"),
        ("const k = new K();\nexport const v = k.size();\n", "k"),
        ("export const k = new K(1);\nk.size();\n", "k"),
        ("const k = new K<string>();\nk.size();\n", "k"),
        ("export function f() {\n  const k = new K();\n  return k.size();\n}\n", "k"),
        ("const k = new K();\nexport const f = () => k.size();\n", "k"),
    ] {
        assert_broken(&uses(text), &format!("a call `{label}.size()`"));
    }
    let renamed = "import { K as V } from './a';\nexport const v = new V().size();\n";
    assert_broken(&raw(renamed), "a call `new V().size()`");
    // What `K` extends doesn't matter to its own member.
    let files = [
        home("export class K extends B", METHOD, GETTER),
        user("u.ts", &forms()[0]),
    ];
    assert_broken(&files, "a call `new K().size()`");
}

#[test]
fn every_form_of_the_subclass_is_reported() {
    let call = "a call `this.size()`";
    for head in [
        "class L extends K",
        "export default class L extends K",
        "export abstract class L extends K implements I",
        "export class L extends K<string>",
        "export class L<T> extends K",
    ] {
        assert_broken(&uses(&format!("{head} {{\n{CALLS}}}\n")), call);
    }
    for body in [
        "  f = () => this.size();\n",
        "  total = this.size() + 1;\n",
        "  constructor(size: number) {\n    super();\n    this.size();\n  }\n",
        "  f(xs: number[]) {\n    return xs.map((x) => x + this.size());\n  }\n",
        "  sizes = 1;\n  'other' = 2;\n  f() {\n    return this.size();\n  }\n",
    ] {
        assert_broken(&uses(&format!("class L extends K {{\n{body}}}\n")), call);
    }
    let renamed = format!("import {{ K as V }} from './a';\nclass L extends V {{\n{CALLS}}}\n");
    assert_broken(&raw(&renamed), call);
}

#[test]
fn a_use_in_the_file_of_the_class_is_reported() {
    for (added, what) in [
        ("export const v = new K().size();\n", "new K()"),
        ("const k = new K();\nk.size();\n", "k"),
        ("class L extends K {\n  f = () => this.size();\n}\n", "this"),
    ] {
        let text = |member: &str, added: &str| format!("export class K {{\n{member}}}\n\n{added}");
        let files = [file(
            "a.ts",
            &text(METHOD, "export const u = 0;\n"),
            &text(GETTER, "export const u = 0;\n"),
            &text(METHOD, &format!("export const u = 0;\n\n{added}")),
        )];
        assert_broken_in(&files, "a.ts", &format!("a call `{what}.size()`"));
    }
}

#[test]
fn a_javascript_user_is_reported() {
    for (text, what) in [
        (forms()[0].clone(), "new K()"),
        (forms()[1].clone(), "k"),
        (forms()[2].clone(), "this"),
        (
            format!("{IMPORT}class L extends /* a */ K {{\n  total = this.size();\n}}\n"),
            "this",
        ),
    ] {
        let files = [
            home("export class K", METHOD, GETTER),
            user("u.js", &text),
        ];
        assert_broken_in(&files, "u.js", &format!("a call `{what}.size()`"));
    }
}

#[test]
fn several_calls_are_one_finding() {
    let files = uses("export const v = new K().size() + new K().size();\n");
    assert_broken(&files, "2 calls of it, such as `new K().size()`");
    let files = uses("const k = new K();\nk.size();\nnew K(1).size();\n");
    assert_broken(&files, "2 calls of it, such as `k.size()`");
}

#[test]
fn a_receiver_that_may_be_something_else_is_silent() {
    for text in [
        "let k = new K();\nk.size();\n",
        "var k = new K();\nk.size();\n",
        "const k: Other = new K();\nk.size();\n",
        "const k = new K() as Other;\nk.size();\n",
        "const k = ok ? new K() : other;\nk.size();\n",
        "const { k } = new K();\nk.size();\n",
        "const k = new K().other;\nk.size();\n",
        "const k = new m.K();\nk.size();\n",
        // Another `k` inside the scope of the first.
        "const k = new K();\nxs.map((k) => k.size());\n",
        "const k = new K();\nxs.map(k => k.size());\n",
        "const k = new K();\nxs.map(({ k }) => k.size());\n",
        "const k = new K();\nfunction f() {\n  const k = make();\n  k.size();\n}\n",
        "const k = new K();\nfunction f() {\n  const [k] = make();\n  k.size();\n}\n",
        "const k = new K();\nfor (const k of xs) k.size();\n",
        // Outside its scope.
        "function f() {\n  const k = new K();\n}\nk.size();\n",
        // Another `K`.
        "function f(K: any) {\n  return new K().size();\n}\n",
        "function f() {\n  class K {}\n  return new K().size();\n}\n",
    ] {
        assert_silent(&uses(text));
    }
    assert_silent(&raw("import { K } from './b.js';\nnew K().size();\n"));
    assert_silent(&raw("import { K } from './b.js';\nconst k = new K();\nk.size();\n"));
}

#[test]
fn what_is_no_plain_call_is_silent() {
    for text in [
        "(new K() as any).size();\n",
        "new K()?.size();\n",
        "new K().size?.();\n",
        "new K()['size']();\n",
        "new K().size;\n",
        "new K().other.size();\n",
        "new (new K().size)();\n",
        "const k = new K();\nk?.size();\n",
        "const k = new K();\nk.size;\n",
    ] {
        assert_silent(&uses(text));
    }
}

fn subclass(head: &str, member: &str) -> String {
    format!("{head} {{\n{member}{CALLS}}}\n")
}

#[test]
fn a_subclass_that_is_not_directly_of_the_class_is_silent() {
    for text in [
        format!("class M extends K {{}}\n{}", subclass("class L extends M", "")),
        format!("import {{ M }} from './m';\n{}", subclass("class L extends M", "")),
        subclass("class L extends mix(K)", ""),
        subclass("class L extends m.K", ""),
        subclass("class L extends (K as any)", ""),
        subclass("class L implements K", ""),
        subclass("const L = class extends K", ""),
        format!("function f() {{\n{}}}\n", subclass("class L extends K", "")),
    ] {
        assert_silent(&uses(&text));
    }
    assert_silent(&raw(&format!(
        "import {{ K }} from './b.js';\n{}",
        subclass("class L extends K", "")
    )));
}

#[test]
fn a_subclass_that_may_declare_the_member_is_silent() {
    for member in [
        "  size = () => 1;\n",
        "  size() {\n    return 1;\n  }\n",
        "  declare size: any;\n",
        "  static size() {}\n",
        "  'size' = () => 1;\n",
        "  's\\x69ze' = () => 1;\n",
        "  ['size']() {}\n",
        "  [name]() {}\n",
        "  get size(): any {\n    return 1;\n  }\n",
        "  constructor(public size: any) {\n    super();\n  }\n",
        "  constructor(readonly size: any) {\n    super();\n  }\n",
    ] {
        assert_silent(&uses(&subclass("export class L extends K", member)));
    }
    let js = |member: &str| {
        let text = format!("{IMPORT}{}", subclass("class L extends K", member));
        [home("export class K", METHOD, GETTER), user("u.js", &text)]
    };
    assert_silent(&js("  size = () => 1;\n"));
    assert_silent(&js("  ['size'] = () => 1;\n"));
}

#[test]
fn a_subclass_that_is_declared_elsewhere_too_is_silent() {
    let class = subclass("export class L extends K", "");
    let more = "export interface L {\n  size: any;\n}\n";
    assert_silent(&uses(&format!("{class}{more}")));
    for text in [
        "import './u';\ndeclare module './u' {\n  interface L {\n    size: any;\n  }\n}\n",
        "import './u';\ndeclare global {\n  interface L {\n    size: any;\n  }\n}\n",
    ] {
        let mut files = uses(&class);
        files.push(file("c.ts", text, text, text));
        assert_silent(&files);
    }
}

#[test]
fn another_this_in_a_subclass_is_silent() {
    for body in [
        "  static f() {\n    return this.size();\n  }\n",
        "  static total = this.size();\n",
        "  static {\n    this.size();\n  }\n",
        "  static get\n  f() {\n    return this.size();\n  }\n",
        "  f() {\n    return function () { return this.size(); };\n  }\n",
        "  f() {\n    return { g() { return this.size(); } };\n  }\n",
        "  f(this: M) {\n    return this.size();\n  }\n",
        "  f() {\n    if (this instanceof M) return this.size();\n  }\n",
        "  f() {\n    if (isM(this)) return this.size();\n  }\n",
        "  isM(): this is M {\n    return true;\n  }\n  f() {\n    return this.size();\n  }\n",
        "  f() {\n    return super.size();\n  }\n",
    ] {
        let text = format!("class L extends K {{\n{body}}}\n");
        assert_silent(&uses(&text));
        let files = [
            home("export class K", METHOD, GETTER),
            user("u.js", &format!("{IMPORT}{text}")),
        ];
        // The other forms are no JavaScript.
        if !body.contains("this: M") && !body.contains("this is") {
            assert_silent(&files);
        }
    }
}

#[test]
fn a_subclass_of_a_class_that_may_have_more_members_is_silent() {
    let l = user("u.ts", &forms()[2]);
    let k = home("export class K extends B", METHOD, GETTER);
    assert_silent(&[k, l.clone()]);
    let guard = "  isL(): this is L {\n    return true;\n  }\n";
    let k = home(
        "export class K",
        &format!("{guard}{METHOD}"),
        &format!("{guard}{GETTER}"),
    );
    assert_silent(&[k, l]);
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
fn a_file_with_mocks_is_silent() {
    for text in forms() {
        for mock in ["vi.mock('./a.js');\n", "mock.module('./a.js', () => ({}));\n"] {
            assert_silent(&raw(&format!("{text}{mock}")));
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
}

/// Still a limit: only calls of a new getter are looked for on these.
#[test]
fn a_property_read_of_a_new_method_is_silent() {
    for text in forms() {
        for before in ["  size = 1;\n", GETTER] {
            let k = home("export class K", before, METHOD);
            let read = text.replace("size()", "size + 1");
            assert_silent(&[k, user("u.ts", &read)]);
        }
    }
}
