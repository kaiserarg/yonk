//! Bead yonk-j5ac5: one side makes a TypeScript or JavaScript method static,
//! or a static one an instance method, and the other adds a call that fits
//! only the old kind. Git merges both cleanly. Every case checks git's own
//! merged text, with the changing side on either side.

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

const INSTANCE: &str = "  run() {\n    return 1;\n  }\n";
const STATIC: &str = "  static run() {\n    return 1;\n  }\n";
const IMPORT: &str = "import { K } from \"./k\";\n";
/// Fits an instance method.
const CALL: &str = "\nexport const f = (k: K) => k.run();\n";
/// Fits a static one.
const STATIC_CALL: &str = "\nexport const f = () => K.run();\n";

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
        "yonk-static-ecma-{}-{}",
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

fn class(member: &str) -> String {
    format!("export class K {{\n{member}}}\n")
}

/// `k.ts`, whose class member `before` becomes `after` on one side.
fn home(before: &str, after: &str) -> File {
    file("k.ts", &class(before), &class(after), &class(before))
}

/// `b.ts`, which only the using side adds.
fn user(text: &str) -> File {
    file("b.ts", "", "", text)
}

/// The method becomes static, and the other side adds `added`.
fn to_static(added: &str) -> Vec<File> {
    vec![home(INSTANCE, STATIC), user(&format!("{IMPORT}{added}"))]
}

/// The static method becomes an instance method.
fn to_instance(added: &str) -> Vec<File> {
    vec![home(STATIC, INSTANCE), user(&format!("{IMPORT}{added}"))]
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

/// Exactly one finding, for `K.run` in the file at `path`, in both orders.
/// `change` and `added` are what its message says of each side.
fn assert_broken(files: &[File], path: &str, change: &str, added: &str) {
    for side in SIDES {
        let what = &files.last().unwrap().using;
        let found = check_files(files, side);
        assert_eq!(found.len(), 1, "({side:?}) {found:?}\n{what}");
        let f = &found[0];
        assert_eq!(f.kind, FindingKind::ArityMismatch, "{what}");
        assert_eq!(f.symbol, "K.run", "{what}");
        assert_eq!(f.side, Some(side), "{what}");
        assert_eq!(f.path.as_deref(), Some(path), "{what}");
        let (x, y) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = format!("{x} made `K.run` {change}, but {y} added {added}");
        assert_eq!(f.message, want, "{what}");
    }
}

fn assert_call(files: &[File]) {
    assert_broken(files, "b.ts", "static", "`k.run()`");
}

fn assert_static_call(files: &[File]) {
    assert_broken(files, "b.ts", "an instance method", "`K.run()`");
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

/// `files`, each version of the first with `text` appended.
fn with(mut files: Vec<File>, text: &str) -> Vec<File> {
    let f = &mut files[0];
    for version in [&mut f.base, &mut f.making, &mut f.using] {
        version.push_str(text);
    }
    files
}

/// `files`, each version of the first with `from` replaced by `to`.
fn replaced(mut files: Vec<File>, from: &str, to: &str) -> Vec<File> {
    let f = &mut files[0];
    for version in [&mut f.base, &mut f.making, &mut f.using] {
        assert!(version.contains(from));
        *version = version.replace(from, to);
    }
    files
}

#[test]
fn the_smallest_case_is_reported() {
    assert_call(&to_static(CALL));
}

#[test]
fn the_reverse_is_reported() {
    assert_static_call(&to_instance(STATIC_CALL));
    // JavaScript has no types to write, and needs none here.
    let js = |f: File, path| File { path, ..f };
    let using = format!("{IMPORT}{STATIC_CALL}");
    let files = [js(home(STATIC, INSTANCE), "k.js"), js(user(&using), "b.js")];
    assert_broken(&files, "b.js", "an instance method", "`K.run()`");
}

#[test]
fn every_way_to_write_the_call_is_reported() {
    for added in [
        "\nexport function f(k: K) {\n  return k.run();\n}\n",
        "\nexport function f(a: string, k?: K) {\n  if (k) {\n    log(a, k.run());\n  }\n}\n",
        "\nexport const f = (k?: K) => k?.run();\n",
        "\nexport const f = (k?: K) => k!.run();\n",
        "\nexport const f = (k: K) => (k.run)();\n",
        "\nexport const f = (k: K) => k.run<string>(1);\n",
        "\nconst k: K = make();\nlog(k.run());\n",
        "\nexport const k: K = make();\nlog(k.run());\n",
        "\nfunction f() {\n  let k: K = make();\n  return [1].map((a) => a + k.run());\n}\n",
        "\nclass V {\n  f(k: K) {\n    return k.run();\n  }\n}\n",
        "\nexport const f = (k: K, v = { k }) => k.other || !k || k.run();\n",
    ] {
        assert_call(&to_static(added));
    }
    for added in [
        "\nK.run();\n",
        "\nexport const f = () => K?.run();\n",
        "\nexport const f = () => (K).run();\n",
        "\nexport const f = (k: K) => k instanceof K && K.run();\n",
        "\nexport const k = new K();\nK.run();\n",
    ] {
        assert_static_call(&to_instance(added));
    }
}

#[test]
fn every_way_to_import_the_class_is_reported() {
    for text in [
        "import { K as V } from './k';\n\nexport const f = (k: V) => k.run();\n",
        "import type { K } from './k';\n\nexport const f = (k: K) => k.run();\n",
        "import { type K } from './k.js';\n\nexport const f = (k: K) => k.run();\n",
    ] {
        assert_call(&[home(INSTANCE, STATIC), user(text)]);
    }
    let text = "import { K as V } from './k';\n\nexport const f = () => V.run();\n";
    let files = [home(STATIC, INSTANCE), user(text)];
    assert_broken(&files, "b.ts", "an instance method", "`V.run()`");
    // A type can't be called: that was broken all along.
    for import in ["import type { K }", "import { type K }"] {
        let text = format!("{import} from './k';\n{STATIC_CALL}");
        assert_silent(&[home(STATIC, INSTANCE), user(&text)]);
    }
}

#[test]
fn a_call_in_a_tsx_file_is_reported() {
    let tsx = |jsx: &str| {
        let text = format!("{IMPORT}\nexport const F = (k: K) => <p>{{{jsx}}}</p>;\n");
        file("b.tsx", "", "", &text)
    };
    let files = [home(INSTANCE, STATIC), tsx("k.run()")];
    assert_broken(&files, "b.tsx", "static", "`k.run()`");
    let files = [home(STATIC, INSTANCE), tsx("K.run()")];
    assert_broken(&files, "b.tsx", "an instance method", "`K.run()`");
}

#[test]
fn other_forms_of_the_method_are_reported() {
    for (from, to) in [
        ("run()", "async run()"),
        ("run()", "*run()"),
        ("run()", "async *run()"),
        ("run()", "run<T>(a?: T)"),
    ] {
        let form = |text: &str| text.replace(from, to);
        let call = user(&format!("{IMPORT}{CALL}"));
        assert_call(&[home(&form(INSTANCE), &form(STATIC)), call]);
        let call = user(&format!("{IMPORT}{STATIC_CALL}"));
        assert_static_call(&[home(&form(STATIC), &form(INSTANCE)), call]);
    }
    let public = |text: &str| format!("  public {}", text.trim_start());
    let call = user(&format!("{IMPORT}{CALL}"));
    assert_call(&[home(&public(INSTANCE), &public(STATIC)), call]);
    // Other members, and an interface, change nothing.
    let files = replaced(
        to_static(CALL),
        "K {\n",
        "K implements I {\n  other = 1;\n  constructor(private a: string) {}\n  static {\n    log();\n  }\n",
    );
    assert_call(&files);
}

#[test]
fn a_call_in_the_file_of_the_class_is_reported() {
    let adds = |before: &str, after: &str, added: &str| {
        file(
            "k.ts",
            &format!("{}{PADS}", class(before)),
            &format!("{}{PADS}", class(after)),
            &format!("{}{PADS}{added}", class(before)),
        )
    };
    let files = [adds(INSTANCE, STATIC, CALL)];
    assert_broken(&files, "k.ts", "static", "`k.run()`");
    let files = [adds(STATIC, INSTANCE, STATIC_CALL)];
    assert_broken(&files, "k.ts", "an instance method", "`K.run()`");
    // There the class needs no export.
    let files = replaced(files.to_vec(), "export class", "class");
    assert_broken(&files, "k.ts", "an instance method", "`K.run()`");
}

#[test]
fn several_calls_in_a_file_are_one_finding() {
    let files = to_static("\nexport const f = (k: K) => k.run() + k.run();\n");
    let added = "2 calls of it, such as `k.run()`";
    assert_broken(&files, "b.ts", "static", added);
    let files = to_instance("\nexport const f = () => K.run() + K.run();\n");
    let added = "2 calls of it, such as `K.run()`";
    assert_broken(&files, "b.ts", "an instance method", added);
}

#[test]
fn a_call_added_beside_one_the_other_side_fixed_is_reported() {
    let old = |on: &str| format!("{IMPORT}\nexport const g = (v: K) => {on}.run();\n{PADS}");
    let files = [
        home(INSTANCE, STATIC),
        file("b.ts", &old("v"), &old("K"), &format!("{}{CALL}", old("v"))),
    ];
    assert_call(&files);
}

/// "Do not flag": a class that has both.
#[test]
fn a_class_with_both_methods_is_silent() {
    for (before, after) in [
        (INSTANCE.to_string(), format!("{INSTANCE}{STATIC}")),
        (format!("{INSTANCE}{STATIC}"), STATIC.to_string()),
        (INSTANCE.to_string(), format!("{STATIC}  run = () => 1;\n")),
        (INSTANCE.to_string(), format!("{STATIC}  get run() {{\n    return g;\n  }}\n")),
    ] {
        assert_silent(&[home(&before, &after), user(&format!("{IMPORT}{CALL}"))]);
    }
    for (before, after) in [
        (STATIC.to_string(), format!("{STATIC}{INSTANCE}")),
        (STATIC.to_string(), format!("{INSTANCE}  static run = () => 1;\n")),
    ] {
        assert_silent(&[home(&before, &after), user(&format!("{IMPORT}{STATIC_CALL}"))]);
    }
}

/// "Do not flag": a receiver with no written type.
#[test]
fn a_receiver_without_a_written_type_is_silent() {
    for added in [
        "\nexport const f = (k) => k.run() + new K();\n",
        "\nconst k = make();\nlog(k.run(), new K());\n",
        "\nconst k = new K();\nlog(k.run());\n",
        "\nconst k = make<K>();\nlog(k.run());\n",
        "\nnew K().run();\n",
    ] {
        assert_silent(&to_static(added));
    }
}

/// "Do not flag": a member of the same name elsewhere.
#[test]
fn a_member_of_the_same_name_elsewhere_is_silent() {
    for other in [
        "\nclass W {\n  run() {\n    return 1;\n  }\n}\n\nexport const g = (w: W, k: K) => w.run();\n",
        "\ninterface W {\n  run(): number;\n}\n\nexport const g = (w: W, k: K) => w.run();\n",
        "\nconst o = { run: () => 1, K };\no.run();\n",
    ] {
        assert_silent(&to_static(other));
        assert_call(&to_static(&format!("{other}{CALL}")));
    }
    let other = "\nclass W {\n  static run() {\n    return 1;\n  }\n}\n\nexport const g = (k: K) => W.run();\n";
    assert_silent(&to_instance(other));
    assert_static_call(&to_instance(&format!("{other}{STATIC_CALL}")));
    // A `K` from another module, or from nowhere.
    for import in [
        "import { K } from './w';\n",
        "import { K } from 'k';\n",
        "import { K } from '@/k';\n",
        "import { V as K } from './k';\n",
        "import K from './k';\n",
        "",
    ] {
        let text = format!("{import}{CALL}");
        assert_silent(&[home(INSTANCE, STATIC), user(&text)]);
        let text = format!("{import}{STATIC_CALL}");
        assert_silent(&[home(STATIC, INSTANCE), user(&text)]);
    }
}

#[test]
fn a_class_that_may_have_the_member_anyway_is_silent() {
    for (from, to) in [
        ("K {\n", "K extends B {\n"),
        ("K {\n", "K extends B implements I {\n"),
        ("K {\n", "K {\n  [key: string]: any;\n"),
        ("K {\n", "K {\n  'a'() {}\n"),
        ("K {\n", "K {\n  ['run']() {}\n"),
        ("K {\n", "K {\n  constructor(public run: any) {}\n"),
        ("K {\n", "K {\n  constructor() {\n    this.run = g;\n  }\n"),
    ] {
        assert_silent(&replaced(to_static(CALL), from, to));
        assert_silent(&replaced(to_instance(STATIC_CALL), from, to));
    }
    for text in [
        "\nexport interface K {\n  other: string;\n}\n",
        "\nexport namespace K {\n  export const a = 1;\n}\n",
        "\nK.prototype.run = g;\n",
        "\ndeclare global {\n  interface V {\n    k: K;\n  }\n}\n",
    ] {
        assert_silent(&with(to_static(CALL), text));
        assert_silent(&with(to_instance(STATIC_CALL), text));
    }
    // Static members a class may be given.
    for text in ["\nObject.assign(K, { run });\n", "\nK.run = g;\n"] {
        assert_silent(&with(to_instance(STATIC_CALL), text));
        assert_silent(&to_instance(&format!("{text}{STATIC_CALL}")));
        // They are not on its instances.
        assert_call(&with(to_static(CALL), text));
    }
    let block = "K {\n  static {\n    Object.assign(this, { run });\n  }\n";
    assert_silent(&replaced(to_instance(STATIC_CALL), "K {\n", block));
    let decorated = "@dec\nexport class K";
    assert_silent(&replaced(to_instance(STATIC_CALL), "export class K", decorated));
    // Another file of the merge augments it.
    let mut files = to_static(CALL);
    let text = "import './k';\ndeclare module './k' {\n  interface K {\n    run(): 1;\n  }\n}\n";
    files.push(file("c.ts", text, text, text));
    assert_silent(&files);
}

#[test]
fn a_method_that_cannot_be_judged_is_silent() {
    let call = user(&format!("{IMPORT}{CALL}"));
    for (from, to) in [
        ("run()", "'run'()"),
        ("run()", "['run']()"),
        ("run()", "#run()"),
    ] {
        let form = |text: &str| text.replace(from, to);
        assert_silent(&[home(&form(INSTANCE), &form(STATIC)), call.clone()]);
    }
    for modifier in ["private", "protected", "@dec"] {
        let form = |text: &str| format!("  {modifier} {}", text.trim_start());
        assert_silent(&[home(&form(INSTANCE), &form(STATIC)), call.clone()]);
    }
    for (before, after) in [
        ("  run = () => 1;\n", "  static run = () => 1;\n"),
        ("  get run() {\n    return g;\n  }\n", "  static get run() {\n    return g;\n  }\n"),
        (
            "  run(a: string): number;\n  run() {\n    return 1;\n  }\n",
            "  static run(a: string): number;\n  static run() {\n    return 1;\n  }\n",
        ),
    ] {
        assert_silent(&[home(before, after), call.clone()]);
    }
    // Every object and every function has these.
    let named = |text: &str| text.replace("run", "toString");
    let using = user(&named(&format!("{IMPORT}{CALL}")));
    assert_silent(&[home(&named(INSTANCE), &named(STATIC)), using]);
    let using = user(&named(&format!("{IMPORT}{STATIC_CALL}")));
    assert_silent(&[home(&named(STATIC), &named(INSTANCE)), using]);
}

#[test]
fn a_receiver_that_may_be_something_else_is_silent() {
    for added in [
        // Narrowed to a subclass, which may have the method.
        "\nconst f = (k: K) => k instanceof V && k.run();\n",
        "\nconst f = (k: K) => isV(k) && k.run();\n",
        "\nconst f = (k: K) => k.isV() && k.run();\n",
        "\nconst f = (k: K) => k.constructor === V && k.run();\n",
        "\nconst f = (k: K) => 'v' in k && k.run();\n",
        // Another `k` inside the scope of the first.
        "\nconst f = (k: K) => xs.map((k) => k.run());\n",
        "\nconst f = (k: K) => xs.map(({ k }) => k.run());\n",
        "\nfunction f(k: K) {\n  {\n    const k = make();\n    k.run();\n  }\n}\n",
        "\nfunction f(k: K) {\n  k = make();\n  k.run();\n}\n",
        // Not exactly the class.
        "\nconst f = (k: K | V) => k.run();\n",
        "\nconst f = (k: K & V) => k.run();\n",
        "\nconst f = (k: typeof K) => k.run();\n",
        "\nconst f = (...k: K) => k.run();\n",
        // The name of the class is another type.
        "\nfunction f<K>(k: K) {\n  k.run();\n}\n",
        "\nfunction f() {\n  class K {}\n  const k: K = make();\n  k.run();\n}\n",
        // No call, or one that allows for a missing method.
        "\nconst f = (k: K) => k.run;\n",
        "\nconst f = (k: K) => k.run?.();\n",
        "\nconst f = (k: K) => new k.run();\n",
        "\nconst f = (k: K) => k.run`a`;\n",
        "\nconst f = (k: K) => k.v.run();\n",
        "\nconst f = (k: K) => k['run']();\n",
        // The error is expected.
        "\n// @ts-expect-error\nexport const f = (k: K) => k.run();\n",
        "\n// @ts-ignore\nexport const f = (k: K) => k.run();\n",
    ] {
        assert_silent(&to_static(added));
    }
}

#[test]
fn a_static_call_that_may_be_of_something_else_is_silent() {
    for added in [
        "\nconst f = (K) => K.run();\n",
        "\nconst f = K => K.run();\n",
        "\nfunction f() {\n  const K = make();\n  K.run();\n}\n",
        "\nfunction f() {\n  class K {}\n  K.run();\n}\n",
        "\nconst f = () => K.run && K.run();\n",
        "\nconst f = () => 'run' in K && K.run();\n",
        "\nconst f = () => K.run?.();\n",
        "\nconst f = () => K.run;\n",
        "\nconst f = () => new K.run();\n",
        "\nconst f = () => a.K.run();\n",
        "\nconst f = () => new K().run();\n",
        "\n// @ts-expect-error\nK.run();\n",
    ] {
        assert_silent(&to_instance(added));
    }
}

#[test]
fn an_import_that_may_be_of_another_file_is_silent() {
    // `./k` fits two files.
    let mut files = to_static(CALL);
    let other = "export const a = 1;\n";
    files.push(file("k.tsx", other, other, other));
    assert_silent(&files);
    // The class is not exported by its name.
    for head in ["class K {", "export default class K {"] {
        assert_silent(&replaced(to_static(CALL), "export class K {", head));
    }
}

#[test]
fn a_file_that_does_not_parse_is_silent() {
    assert_none(&to_static(&format!("{CALL}\nfunction (((\n")));
    assert_none(&with(to_static(CALL), "\nfunction (((\n"));
}

#[test]
fn what_the_merge_did_not_break_is_silent() {
    for (before, after, added) in [(INSTANCE, STATIC, CALL), (STATIC, INSTANCE, STATIC_CALL)] {
        let using = format!("{IMPORT}{added}");
        // Only one side changes anything: the changing side, or the using side.
        assert_silent(&[home(before, after), file("b.ts", "", &using, "")]);
        assert_silent(&[
            file("k.ts", &class(before), &class(before), &class(after)),
            file("b.ts", "", "", &using),
        ]);
        // Broken before the merge: the call is in base already.
        assert_silent(&[home(before, after), file("b.ts", &using, &using, &using)]);
        // The changing side broke an old call itself, in a file both change.
        let old = |name: &str| format!("{}{PADS}", using.replace("const f", name));
        let both = |name: &str| format!("{}{added}", old(name));
        assert_silent(&[
            home(before, after),
            file("b.ts", &old("const g"), &old("const g"), &both("const g")),
        ]);
        // Both sides add the same call.
        assert_silent(&[home(before, after), file("b.ts", "", &using, &using)]);
        // The using side made the same change.
        let both = file("k.ts", &class(before), &class(after), &class(after));
        assert_silent(&[both, user(&using)]);
    }
    // The other side only adds a type to an old call.
    let typed = format!("{IMPORT}{CALL}");
    let untyped = typed.replace("(k: K)", "(k)");
    assert_silent(&[
        home(INSTANCE, STATIC),
        file("b.ts", &untyped, &untyped, &typed),
    ]);
    // The new call already fits the new kind.
    assert_silent(&to_static("\nexport const f = (k: K) => K.run();\n"));
    assert_silent(&to_instance(CALL));
}

/// The changing side still has the call in the old place, so it was broken
/// before the merge.
#[test]
fn a_call_moved_to_another_file_is_silent() {
    for (before, after, call) in [(INSTANCE, STATIC, CALL), (STATIC, INSTANCE, STATIC_CALL)] {
        let old = format!("{IMPORT}{call}");
        let moved = |base: &str, left: &str, new: &str| {
            let a = file("a.ts", base, base, left);
            // The old file before the new one, and after it.
            assert_silent(&[home(before, after), a.clone(), user(new)]);
            assert_silent(&[user(new), home(before, after), a]);
        };
        // The file is renamed (or deleted), as it was or with an edit.
        moved(&old, "", &old);
        moved(&old, "", &format!("{old}\nexport const other = 1;\n"));
        // The rest of the file stays: without a mention of either name, with
        // one of the class, and with one of both.
        for rest in ["", "import { K } from \"./k\";\n", "// K run\n"] {
            let rest = format!("{rest}{PADS}");
            moved(&format!("{old}{PADS}"), &rest, &old);
        }
        // A new call beside a moved one: the class was broken all the same.
        moved(&old, "", &format!("{old}{}", call.replace("const f", "const g")));
        // To another directory.
        let sub = old.replace("./k", "../k");
        let files = [
            home(before, after),
            file("a.ts", &old, &old, ""),
            file("sub/b.ts", "", "", &sub),
        ];
        assert_silent(&files);
        // Out of the file of the class.
        let class_and = |m: &str, rest: &str| format!("{}{PADS}{rest}", class(m));
        let k = file(
            "k.ts",
            &class_and(before, call),
            &class_and(after, call),
            &class_and(before, ""),
        );
        assert_silent(&[k, user(&old)]);
    }
}

/// The old call can't be judged, but moving it adds no call.
#[test]
fn a_moved_call_that_gained_a_type_is_silent() {
    let new = format!("{IMPORT}{CALL}");
    for old in [
        "\nconst k = new K();\nk.run();\n",
        "\nconst f = (k: K) => isV(k) && k.run();\n",
        "\n// @ts-ignore\nconst f = (k: K) => k.run();\n",
    ] {
        let old = format!("{IMPORT}{old}");
        let a = file("a.ts", &old, &old, "");
        assert_silent(&[home(INSTANCE, STATIC), a, user(&new)]);
        // A call more than was there is new.
        let a = file("a.ts", &old, &old, "");
        let two = format!("{new}{}", CALL.replace("const f", "const g"));
        let files = [home(INSTANCE, STATIC), a, user(&two)];
        let added = "2 calls of it, such as `k.run()`";
        assert_broken(&files, "b.ts", "static", added);
    }
}

#[test]
fn a_call_added_while_another_file_changes_is_reported() {
    for (before, after, call) in [(INSTANCE, STATIC, CALL), (STATIC, INSTANCE, STATIC_CALL)] {
        let new = format!("{IMPORT}{call}");
        for (old, left) in [
            // Names both, but never calls the method.
            ("// run\nexport const a = new K();\n", ""),
            // Keeps what it had.
            ("export const a = [new K(), w.run()];\n", "export const a = [w.run()];\n"),
        ] {
            let old = format!("{IMPORT}{old}");
            let files = [
                home(before, after),
                file("a.ts", &old, &old, left),
                user(&new),
            ];
            if before == INSTANCE {
                assert_call(&files);
            } else {
                assert_static_call(&files);
            }
        }
    }
}

#[test]
fn a_call_the_merge_dropped_is_silent() {
    let (before, after) = (class(INSTANCE), class(STATIC));
    let using = format!("{IMPORT}{CALL}");
    let files = [
        FileVersions {
            path: "k.ts",
            base: &before,
            ours: &after,
            theirs: &before,
            merged: &after,
        },
        FileVersions {
            path: "b.ts",
            base: IMPORT,
            ours: IMPORT,
            theirs: &using,
            merged: "import { K } from './k';\n\nexport const run = (k: K) => k;\n",
        },
    ];
    let found = check_merge(&files);
    assert!(found.is_empty(), "{found:?}");
}
