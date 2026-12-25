//! Beads yonk-dxf04 and yonk-1lp83.60: one side turns a TypeScript class
//! property or getter into a method, or a method into a getter, and the other
//! adds a use that fits only the old kind. Git merges both cleanly. Every case checks git's own merged text, with
//! the changing side on either side.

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

const FIELD: &str = "  size = 1;\n";
const METHOD: &str = "  size(): number {\n    return 1;\n  }\n";
const GETTER: &str = "  get size(): number {\n    return 1;\n  }\n";
const SETTER: &str = "  set size(v: number) {\n    log(v);\n  }\n";
const IMPORT: &str = "import { U } from \"./u\";\n";
const CALL: &str = "\nexport const f = (u: U) => u.size() + 1;\n";
const READ: &str = "\nexport const f = (u: U) => u.size + 1;\n";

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
        "yonk-member-kind-ecma-{}-{}",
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

fn class(member: &str) -> String {
    format!("export class U {{\n{member}}}\n")
}

/// `u.ts`, whose class member `before` becomes `after` on one side.
fn home(before: &str, after: &str) -> File {
    file("u.ts", &class(before), &class(after), &class(before))
}

/// `b.ts`, which only the using side adds.
fn user(text: &str) -> File {
    file("b.ts", "", "", text)
}

fn to_getter(added: &str) -> Vec<File> {
    vec![home(METHOD, GETTER), user(&format!("{IMPORT}{added}"))]
}

fn to_method(added: &str) -> Vec<File> {
    vec![home(FIELD, METHOD), user(&format!("{IMPORT}{added}"))]
}

fn getter_to_method(added: &str) -> Vec<File> {
    vec![home(GETTER, METHOD), user(&format!("{IMPORT}{added}"))]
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

/// Exactly one finding, for `U.size` in the file at `path`, in both orders.
/// `change` and `added` are what its message says of each side.
fn assert_broken(files: &[File], path: &str, change: &str, added: &str) {
    for side in SIDES {
        let what = &files.last().unwrap().using;
        let found = check_files(files, side);
        assert_eq!(found.len(), 1, "({side:?}) {found:?}\n{what}");
        let f = &found[0];
        assert_eq!(f.kind, FindingKind::ArityMismatch, "{what}");
        assert_eq!(f.symbol, "U.size", "{what}");
        assert_eq!(f.side, Some(side), "{what}");
        assert_eq!(f.path.as_deref(), Some(path), "{what}");
        let (x, y) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = format!("{x} made `U.size` a {change}, but {y} added {added}");
        assert_eq!(f.message, want, "{what}");
    }
}

fn assert_call(files: &[File]) {
    assert_broken(files, "b.ts", "getter", "a call `u.size()`");
}

fn assert_read(files: &[File]) {
    assert_broken(
        files,
        "b.ts",
        "method",
        "a use of it as a property, `u.size`",
    );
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

#[test]
fn the_smallest_cases_are_reported() {
    assert_read(&to_method(READ));
    assert_call(&to_getter(CALL));
}

#[test]
fn every_way_to_write_the_receiver_is_reported() {
    for added in [
        "\nexport function f(u: U) {\n  return u.size();\n}\n",
        "\nexport function f(a: string, u?: U) {\n  if (u) {\n    log(a, u.size());\n  }\n}\n",
        "\nconst u: U = make();\nlog(u.size());\n",
        "\nexport const u: U = make();\nlog(u.size());\n",
        "\nfunction f() {\n  let u: U = make();\n  return [1].map((a) => a + u.size());\n}\n",
        "\nclass V {\n  f(u: U) {\n    return (u.size)();\n  }\n}\n",
        "\nexport const f = (u: U) => u.size!();\n",
        "\nexport const f = (u: U, v = { u }) => g(u, u.other, !u) || u.size();\n",
    ] {
        assert_call(&to_getter(added));
    }
    // Other ways to import the class.
    for import in [
        "import { U as V } from './u';\n\nexport const f = (u: V) => u.size();\n",
        "import type { U } from './u';\n\nexport const f = (u: U) => u.size();\n",
        "import { type U } from './u.js';\n\nexport const f = (u: U) => u.size();\n",
        "import { U } from './u';\nimport { U as W } from './w';\n\nexport const f = (u: U, w: W) => u.size();\n",
    ] {
        assert_call(&[home(METHOD, GETTER), user(import)]);
    }
}

#[test]
fn every_use_that_needs_a_value_is_reported() {
    for used in [
        "u.size + 1",
        "1 - u.size",
        "u.size * 2",
        "u.size / 2",
        "u.size % 2",
        "u.size ** 2",
        "u.size < n",
        "n > u.size",
        "u.size <= n",
        "u.size >= n",
        "u.size === 1",
        "1 !== u.size",
        "u.size == 1",
        "u.size != 'a'",
        "(u.size) + 1",
        "u.size! + 1",
        "`a ${u.size}`",
    ] {
        assert_read(&to_method(&format!(
            "\nexport const f = (u: U, n: number) => {used};\n"
        )));
    }
}

#[test]
fn other_forms_of_the_member_are_reported() {
    for (before, after) in [
        ("  size: number = make();\n", METHOD),
        ("  public readonly size: string | null;\n", METHOD),
        ("  size = 'a';\n", "  async size() {\n    return 1;\n  }\n"),
    ] {
        assert_read(&[home(before, after), user(&format!("{IMPORT}{READ}"))]);
    }
    let setter = format!("{GETTER}{SETTER}");
    for (before, after) in [
        (METHOD, setter.as_str()),
        ("  size() {\n    return 1;\n  }\n", GETTER),
        (METHOD, "  public get size(): 1 | 2 {\n    return 1;\n  }\n"),
    ] {
        assert_call(&[home(before, after), user(&format!("{IMPORT}{CALL}"))]);
    }
}

#[test]
fn a_use_in_a_tsx_file_is_reported() {
    let tsx = |jsx: &str| {
        let text = format!("{IMPORT}\nexport const F = (u: U) => {jsx};\n");
        file("b.tsx", "", "", &text)
    };
    let files = [home(METHOD, GETTER), tsx("<p>{u.size()}</p>")];
    assert_broken(&files, "b.tsx", "getter", "a call `u.size()`");
    let files = [home(FIELD, METHOD), tsx("<p>{u.size + 1}</p>")];
    let added = "a use of it as a property, `u.size`";
    assert_broken(&files, "b.tsx", "method", added);
    // The component may want the method itself.
    assert_silent(&[home(FIELD, METHOD), tsx("<P size={u.size} />")]);
}

/// `u.ts` with the class, where the using side appends `added`.
fn home_adds(before: &str, after: &str, added: &str) -> File {
    file(
        "u.ts",
        &format!("{}{PADS}", class(before)),
        &format!("{}{PADS}", class(after)),
        &format!("{}{PADS}{added}", class(before)),
    )
}

#[test]
fn a_use_in_the_file_of_the_class_is_reported() {
    let files = [home_adds(METHOD, GETTER, CALL)];
    assert_broken(&files, "u.ts", "getter", "a call `u.size()`");
    let files = [home_adds(FIELD, METHOD, READ)];
    let added = "a use of it as a property, `u.size`";
    assert_broken(&files, "u.ts", "method", added);
}

#[test]
fn several_uses_in_a_file_are_one_finding() {
    let files = to_getter("\nexport const f = (u: U) => u.size() + u.size();\n");
    let added = "2 calls of it, such as `u.size()`";
    assert_broken(&files, "b.ts", "getter", added);
    let files = to_method("\nexport const f = (u: U) => u.size + u.size;\n");
    let added = "2 uses of it as a property, such as `u.size`";
    assert_broken(&files, "b.ts", "method", added);
}

#[test]
fn a_use_added_beside_an_old_one_names_the_new_receiver() {
    let old = |call: &str| format!("{IMPORT}\nexport const g = (v: U) => v.{call};\n{PADS}");
    let files = [
        home(METHOD, GETTER),
        file(
            "b.ts",
            &old("size()"),
            &old("size"),
            &format!("{}{CALL}", old("size()")),
        ),
    ];
    assert_call(&files);
}

/// The same member name on other types, which stay as they are.
#[test]
fn a_member_of_another_type_is_not_reported() {
    let others = [
        "\nclass W {\n  size() {\n    return 1;\n  }\n}\n\nexport const g = (w: W) => w.size();\n",
        "\ninterface W {\n  size(): number;\n}\n\nexport const g = (w: W) => w.size();\n",
    ];
    for other in others {
        assert_silent(&to_getter(other));
        assert_call(&to_getter(&format!("{other}{CALL}")));
    }
    let others = [
        "\nclass W {\n  size = 1;\n}\n\nexport const g = (w: W) => w.size + 1;\n",
        "\ninterface W {\n  size: number;\n}\n\nexport const g = (w: W) => w.size + 1;\n",
    ];
    for other in others {
        assert_silent(&to_method(other));
        assert_read(&to_method(&format!("{other}{READ}")));
    }
    // Declared in the file of the class, or in a third one.
    let w = "\nexport class W {\n  size() {\n    return 1;\n  }\n}\n";
    let mut in_home = home(METHOD, GETTER);
    for text in [&mut in_home.base, &mut in_home.making, &mut in_home.using] {
        text.push_str(w);
    }
    let import = "import { U, W } from './u';\n\nexport const g = (w: W, u: U) => w.size();\n";
    assert_silent(&[in_home, user(import)]);
    let import = "import { U } from './u';\nimport { W } from './w';\n\nexport const g = (w: W, u: U) => w.size();\n";
    assert_silent(&[
        home(METHOD, GETTER),
        file("w.ts", "", "", w),
        user(import),
    ]);
}

#[test]
fn a_receiver_without_a_written_type_is_not_reported() {
    for added in [
        "\nexport const f = (u) => u.size() + new U();\n",
        "\nconst u = new U();\nlog(u.size());\n",
        "\nconst u = make<U>();\nlog(u.size());\n",
        "\nmake().size();\n",
        "\nclass V extends U {\n  f() {\n    return this.size();\n  }\n}\n",
    ] {
        assert_silent(&to_getter(added));
    }
    for added in [
        "\nexport const f = (u) => u.size + 1;\nnew U();\n",
        "\nconst u = make<U>();\nlog(u.size + 1);\n",
    ] {
        assert_silent(&to_method(added));
    }
}

#[test]
fn a_method_passed_as_a_value_is_not_reported() {
    for used in [
        "run(u.size);",
        "const h = u.size;",
        "return u.size;",
        "return [u.size];",
        "return { size: u.size };",
        "return u.size || g;",
        "return u.size === g;",
        "return u.size.name;",
        "return tag`${u.size}`;",
        "return u.size as unknown;",
        "return u?.size === 1;",
        "u.size = g;",
        "if (u.size) g();",
    ] {
        let added = format!("\nexport function f(u: U, g: any) {{\n  {used}\n}}\n");
        assert_silent(&to_method(&added));
    }
    for used in ["run(u.size);", "return u.size;", "return u.size.call(u);"] {
        let added = format!("\nexport function f(u: U) {{\n  {used}\n}}\n");
        assert_silent(&to_getter(&added));
    }
}

#[test]
fn a_receiver_that_may_be_something_else_is_silent() {
    for added in [
        // Another `u` inside the scope of the first.
        "\nconst f = (u: U) => xs.map((u) => u.size());\n",
        "\nconst f = (u: U) => xs.map(u => u.size());\n",
        "\nconst f = (u: U) => xs.map(({ u }) => u.size());\n",
        "\nconst f = (u: U) => xs.map(([u]) => u.size());\n",
        "\nfunction f(u: U) {\n  {\n    const u = make();\n    u.size();\n  }\n}\n",
        "\nfunction f(u: U) {\n  for (const u of xs) u.size();\n}\n",
        "\nfunction f(u: U) {\n  try {\n    g();\n  } catch (u) {\n    u.size();\n  }\n}\n",
        "\nfunction f(u: U) {\n  function u() {}\n  u.size();\n}\n",
        "\nfunction f(u: U) {\n  class u {}\n  u.size();\n}\n",
        "\nfunction f(u: U) {\n  u = make();\n  u.size();\n}\n",
        // Not exactly the class.
        "\nconst f = (u: U | V) => u.size();\n",
        "\nconst f = (u: U & V) => u.size();\n",
        "\nconst f = (u: Partial<U>) => u.size();\n",
        "\nconst f = (u: U[]) => u.size();\n",
        "\nconst f = (u: typeof U) => u.size();\n",
        "\nconst f = (...u: U) => u.size();\n",
        "\nvar u: U = make();\nu.size();\n",
        // The name of the class is another type somewhere.
        "\nfunction f<U>(u: U) {\n  u.size();\n}\n",
        "\nconst f = (u: U) => u.size();\ntype G<U> = U[];\n",
        "\nfunction f() {\n  class U {}\n  const u: U = make();\n  u.size();\n}\n",
        "\nfunction f() {\n  type U = V;\n  const u: U = make();\n  u.size();\n}\n",
        // Calls that are none, or optional.
        "\nconst f = (u: U) => u.size?.();\n",
        "\nconst f = (u: U) => u?.size();\n",
        "\nconst f = (u: U) => new u.size();\n",
        "\nconst f = (u: U) => u.size`a`;\n",
        "\nconst f = (u: U) => u.v.size();\n",
        "\nconst f = (u: U) => u['size']();\n",
    ] {
        assert_silent(&to_getter(added));
    }
}

#[test]
fn a_member_that_cannot_be_judged_is_silent() {
    let overloads = format!("  size(a: string): number;\n  size(): number;\n{METHOD}");
    let twin = |member: &str| format!("  static size = 'a';\n{member}");
    let call = user(&format!("{IMPORT}{CALL}"));
    for (before, after) in [
        // The getter may return a function.
        (METHOD.into(), "  get size() {\n    return g;\n  }\n".into()),
        (METHOD.into(), GETTER.replace("number", "any")),
        (METHOD.into(), GETTER.replace("number", "() => number")),
        (METHOD.into(), GETTER.replace("number", "Size")),
        (METHOD.into(), GETTER.replace("number", "number | Size")),
        (METHOD.replace("size", "static size"), GETTER.replace("get", "static get")),
        (METHOD.replace("size", "private size"), GETTER.replace("get", "private get")),
        (METHOD.replace("size", "protected size"), GETTER.replace("get", "protected get")),
        (METHOD.replace("size", "@dec size"), GETTER.replace("get", "@dec get")),
        (METHOD.replace("size", "'size'"), GETTER.replace("size", "'size'")),
        (METHOD.replace("size", "['size']"), GETTER.replace("size", "['size']")),
        (METHOD.replace("size", "#size"), GETTER.replace("size", "#size")),
        (overloads, GETTER.into()),
        (twin(METHOD), twin(GETTER)),
        // The call fits the method the getter became. A getter that became a
        // field is never judged.
        (GETTER.into(), METHOD.into()),
        (GETTER.into(), FIELD.into()),
    ] {
        assert_silent(&[home(&before, &after), call.clone()]);
    }
    let read = user(&format!("{IMPORT}{READ}"));
    for before in [
        "  size = () => 1;\n",
        "  size = make();\n",
        "  size: () => number;\n",
        "  size: any = 1;\n",
        "  size: Size = 1;\n",
        "  size;\n",
        "  static size = 1;\n",
        "  private size = 1;\n",
    ] {
        assert_silent(&[home(before, METHOD), read.clone()]);
    }
}

/// `files`, each version of the first with `text` appended.
fn with(mut files: Vec<File>, text: &str) -> Vec<File> {
    let f = &mut files[0];
    for version in [&mut f.base, &mut f.making, &mut f.using] {
        version.push_str(text);
    }
    files
}

#[test]
fn a_class_that_is_not_the_only_one_of_its_name_is_silent() {
    for text in [
        "\nexport interface U {\n  other: string;\n}\n",
        "\nexport namespace U {\n  export const a = 1;\n}\n",
        "\nfunction g<U>(a: U) {}\n",
        "\ndeclare global {\n  interface V {\n    u: U;\n  }\n}\n",
        "\ndeclare module './u' {\n  interface U {\n    a: 1;\n  }\n}\n",
    ] {
        assert_silent(&with(to_getter(CALL), text));
    }
    // Beside harmless mentions it is still reported.
    assert_call(&with(
        to_getter(CALL),
        "\nexport const all: U[] = [new U()];\nexport type V = Partial<U>;\n",
    ));
    // Another file of the merge augments it.
    let mut files = to_getter(CALL);
    let text = "import './u';\ndeclare module './u' {\n  interface U {\n    a: 1;\n  }\n}\n";
    files.push(file("c.ts", text, text, text));
    assert_silent(&files);
    // An interface or an object type is no class.
    for head in ["export interface U {", "export type U = {"] {
        let text = |member: &str| format!("{head}\n  {member};\n}}\n");
        let (before, after) = (text("size: number"), text("size(): number"));
        let home = file("u.ts", &before, &after, &before);
        assert_silent(&[home, user(&format!("{IMPORT}{READ}"))]);
    }
}

#[test]
fn an_import_that_may_be_of_another_file_is_silent() {
    for import in [
        "import { U } from '@/u';\n",
        "import { U } from 'u';\n",
        "import { U } from './index';\n",
        "import { U } from './other/u';\n",
        "import U from './u';\n",
        "import { V as U } from './u';\n",
        "",
    ] {
        assert_silent(&[home(METHOD, GETTER), user(&format!("{import}{CALL}"))]);
    }
    let namespace = "import * as m from './u';\n\nexport const f = (u: m.U) => u.size();\n";
    assert_silent(&[home(METHOD, GETTER), user(namespace)]);
    // `./u` fits two files.
    let mut files = to_getter(CALL);
    let other = "export const a = 1;\n";
    files.push(file("u.tsx", other, other, other));
    assert_silent(&files);
    // The class is not exported by its name.
    for head in ["class U {", "export default class U {"] {
        let mut files = to_getter(CALL);
        let f = &mut files[0];
        for text in [&mut f.base, &mut f.making, &mut f.using] {
            *text = text.replace("export class U {", head);
        }
        assert_silent(&files);
    }
}

#[test]
fn a_file_that_does_not_parse_is_silent() {
    assert_none(&to_getter(&format!("{CALL}\nfunction (((\n")));
    assert_none(&with(to_getter(CALL), "\nfunction (((\n"));
}

#[test]
fn what_the_merge_did_not_break_is_silent() {
    let using = format!("{IMPORT}{CALL}");
    let fits = format!("{IMPORT}{}", CALL.replace("size()", "size"));
    // Only one side changes anything: the changing side, or the using side.
    assert_silent(&[
        file("u.ts", &class(METHOD), &class(GETTER), &class(METHOD)),
        file("b.ts", "", &using, ""),
    ]);
    assert_silent(&[
        file("u.ts", &class(METHOD), &class(METHOD), &class(GETTER)),
        file("b.ts", "", "", &using),
    ]);
    // Broken before the merge: the use is in base already.
    assert_silent(&[
        home(METHOD, GETTER),
        file("b.ts", &using, &using, &using),
    ]);
    // Both sides add the same use.
    assert_silent(&[home(METHOD, GETTER), file("b.ts", "", &using, &using)]);
    // The using side already had the new kind.
    let both = file("u.ts", &class(METHOD), &class(GETTER), &class(GETTER));
    assert_silent(&[both, user(&using)]);
    // The changing side fixed the only use, the other side added none.
    assert_silent(&[
        home(METHOD, GETTER),
        file("b.ts", &using, &fits, &using),
    ]);
    // The other side only adds a type to an old use.
    let untyped = using.replace("(u: U)", "(u)");
    assert_silent(&[
        home(METHOD, GETTER),
        file("b.ts", &untyped, &untyped, &using),
    ]);
    // The new use already fits the new kind.
    assert_silent(&[home(METHOD, GETTER), user(&fits)]);
}

/// The case of bead yonk-1lp83.60, as it is written there.
#[test]
fn a_getter_that_became_a_method_is_reported() {
    let getter = "export class S {\n  get size(): number {\n    return 1;\n  }\n}\n";
    let method = "export class S {\n  size(): number {\n    return 1;\n  }\n}\n";
    let old = "export const u = 0;\n";
    let new =
        "import { S } from './a';\nexport function g(s: S): number {\n  return s.size + 1;\n}\n";
    let files = [
        file("a.ts", getter, method, getter),
        file("u.ts", old, old, new),
    ];
    for (side, x, y) in [
        (MergeSide::Ours, "ours", "theirs"),
        (MergeSide::Theirs, "theirs", "ours"),
    ] {
        let found = check_files(&files, side);
        assert_eq!(found.len(), 1, "({side:?}) {found:?}");
        let f = &found[0];
        assert_eq!(f.kind, FindingKind::ArityMismatch);
        assert_eq!(f.symbol, "S.size");
        assert_eq!(f.path.as_deref(), Some("u.ts"));
        assert_eq!(f.side, Some(side));
        assert_eq!(
            f.message,
            format!(
                "{x} made `S.size` a method, but {y} added a use of it as a property, `s.size`"
            )
        );
    }
}

#[test]
fn other_forms_of_a_getter_that_became_a_method_are_reported() {
    for used in ["u.size + 1", "1 - u.size", "u.size === 1", "`a ${u.size}`"] {
        assert_read(&getter_to_method(&format!(
            "\nexport const f = (u: U) => {used};\n"
        )));
    }
    let read = user(&format!("{IMPORT}{READ}"));
    let nullable = GETTER
        .replace("get", "public get")
        .replace("number", "string | null");
    // The setter goes with the getter.
    let pair = format!("{GETTER}{SETTER}");
    for before in [nullable, pair] {
        assert_read(&[home(&before, METHOD), read.clone()]);
    }
    let files = [home_adds(GETTER, METHOD, READ)];
    let added = "a use of it as a property, `u.size`";
    assert_broken(&files, "u.ts", "method", added);
}

#[test]
fn an_old_getter_that_may_return_a_function_is_silent() {
    let read = user(&format!("{IMPORT}{READ}"));
    let untyped = GETTER.replace(": number", "");
    assert_silent(&[home(&untyped, METHOD), read.clone()]);
    for ty in ["any", "() => number", "Size", "number | Size"] {
        let before = GETTER.replace("number", ty);
        assert_silent(&[home(&before, METHOD), read.clone()]);
    }
}

#[test]
fn a_getter_whose_type_the_using_side_changed_is_silent() {
    // Git would conflict here, so the merged text is written out: the method
    // won. That both sides edited the member is another check's finding.
    let (getter, method) = (class(GETTER), class(METHOD));
    let any = getter.replace("number", "any");
    let used = format!("{IMPORT}{READ}");
    let check = |using: &str, side| {
        let (ours, theirs, b_ours, b_theirs) = match side {
            MergeSide::Ours => (method.as_str(), using, "", used.as_str()),
            MergeSide::Theirs => (using, method.as_str(), used.as_str(), ""),
        };
        let mut found = check_merge(&[
            FileVersions {
                path: "u.ts",
                base: &getter,
                ours,
                theirs,
                merged: &method,
            },
            FileVersions {
                path: "b.ts",
                base: "",
                ours: b_ours,
                theirs: b_theirs,
                merged: &used,
            },
        ]);
        found.retain(|f| f.kind == FindingKind::ArityMismatch);
        found
    };
    for side in SIDES {
        // Any other edit of the getter leaves it a number.
        let found = check(&getter.replace("return 1", "return 2"), side);
        assert_eq!(found.len(), 1, "({side:?}) {found:?}");
        let found = check(&any, side);
        assert!(found.is_empty(), "({side:?}) {found:?}");
    }
}

#[test]
fn a_getter_used_where_a_function_may_be_wanted_is_silent() {
    for used in [
        "run(u.size);",
        "return u.size;",
        "const h = u.size;",
        "return u.size === g;",
        "if (u.size) g();",
        // This fits the method.
        "return u.size();",
    ] {
        let added = format!("\nexport function f(u: U, g: any) {{\n  {used}\n}}\n");
        assert_silent(&getter_to_method(&added));
    }
}

#[test]
fn a_getter_that_cannot_be_judged_is_silent() {
    let read = user(&format!("{IMPORT}{READ}"));
    let twin = |member: &str| format!("  static size = 'a';\n{member}");
    let marked = |mark: &str| {
        (
            GETTER.replace("get", &format!("{mark} get")),
            METHOD.replace("size", &format!("{mark} size")),
        )
    };
    for (before, after) in [
        // The setter stays.
        (format!("{GETTER}{SETTER}"), format!("{METHOD}{SETTER}")),
        (twin(GETTER), twin(METHOD)),
        (
            format!("{GETTER}{}", GETTER.replace("get", "static get")),
            format!("{METHOD}{}", GETTER.replace("get", "static get")),
        ),
        marked("static"),
        marked("private"),
        marked("protected"),
        marked("@dec"),
    ] {
        assert_silent(&[home(&before, &after), read.clone()]);
    }
    // The class is declared twice.
    for text in [
        "\nexport class U {\n  other = 1;\n}\n",
        "\nexport interface U {\n  other: string;\n}\n",
    ] {
        assert_silent(&with(getter_to_method(READ), text));
    }
}

#[test]
fn a_getter_use_the_merge_did_not_break_is_silent() {
    let using = format!("{IMPORT}{READ}");
    let fits = format!("{IMPORT}{CALL}");
    let (getter, method) = (class(GETTER), class(METHOD));
    // One side makes both changes.
    assert_silent(&[
        file("u.ts", &getter, &method, &getter),
        file("b.ts", "", &using, ""),
    ]);
    assert_silent(&[file("u.ts", &getter, &getter, &method), user(&using)]);
    // The use is in base already, or both sides add it.
    assert_silent(&[home(GETTER, METHOD), file("b.ts", &using, &using, &using)]);
    assert_silent(&[home(GETTER, METHOD), file("b.ts", "", &using, &using)]);
    // Both sides make the method.
    assert_silent(&[file("u.ts", &getter, &method, &method), user(&using)]);
    // The changing side fixed the only use, the other side added none.
    assert_silent(&[home(GETTER, METHOD), file("b.ts", &using, &fits, &using)]);
    // The other side only adds a type to an old use.
    let untyped = using.replace("(u: U)", "(u)");
    assert_silent(&[
        home(GETTER, METHOD),
        file("b.ts", &untyped, &untyped, &using),
    ]);
}
