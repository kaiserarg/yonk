//! Bead yonk-1lp83.366: one side makes a TypeScript or JavaScript function
//! `async`, the other adds `const { n } = load()`, `load().n`, `[...load()]` or
//! `for (const x of load())`. Git merges both cleanly and the result uses a
//! promise as if it were the value. Every case checks git's own merged text,
//! with the async side on either side.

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

const HOME: &str = "export function load() {\n  return { n: 1 };\n}\n";
const ASYNC_HOME: &str = "export async function load() {\n  return { n: 1 };\n}\n";
const IMPORT: &str = "import { load } from './a';\n";
const CLASS: &str = "export class K {\n  load(): string {\n    return 'a';\n  }\n}\n";
const ASYNC_CLASS: &str =
    "export class K {\n  async load(): Promise<string> {\n    return 'a';\n  }\n}\n";

/// `git merge-file -p`, which must merge cleanly.
fn git_merge(base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "yonk-async-ecma-destructure-{}-{}",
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

/// One file: base, the side that makes the function async, the calling side.
struct File {
    path: &'static str,
    base: String,
    making: String,
    calling: String,
}

/// The file with the function: `before` becomes `after` on one side, the other
/// appends `added`.
fn declares(path: &'static str, before: &str, after: &str, added: &str) -> File {
    File {
        path,
        base: format!("{before}{PADS}"),
        making: format!("{after}{PADS}"),
        calling: format!("{before}{PADS}{added}"),
    }
}

/// A file that starts with `head`, to which only the calling side adds `added`.
fn user(path: &'static str, head: &str, added: &str) -> File {
    declares(path, head, head, added)
}

impl File {
    /// ours, theirs and git's merge, with `side` the one that makes it async.
    fn sides(&self, side: MergeSide) -> (&str, &str, String) {
        let (ours, theirs) = match side {
            MergeSide::Ours => (&self.making, &self.calling),
            MergeSide::Theirs => (&self.calling, &self.making),
        };
        (ours, theirs, git_merge(&self.base, ours, theirs))
    }
}

fn check_files(files: &[File], side: MergeSide) -> Vec<Finding> {
    let sides: Vec<_> = files.iter().map(|f| f.sides(side)).collect();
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

/// Exactly one finding, for `name` in the file at `path`, in both orders.
fn assert_broken(what: &str, files: &[File], path: &str, name: &str) {
    for side in SIDES {
        let found = check_files(files, side);
        assert_eq!(found.len(), 1, "{what} ({side:?}): {found:?}");
        let f = &found[0];
        assert_eq!(f.kind, FindingKind::ArityMismatch, "{what}");
        assert_eq!(f.symbol, name, "{what}");
        assert_eq!(f.side, Some(side), "{what}");
        assert_eq!(f.path.as_deref(), Some(path), "{what}");
        assert!(f.message.contains("without `await`"), "{}", f.message);
    }
}

/// No finding in either order, and not because a file can't be read.
fn assert_silent(what: &str, files: &[File]) {
    for f in files {
        let lang = Language::from_path(Path::new(f.path)).unwrap();
        for text in [&f.base, &f.making, &f.calling] {
            assert!(parse_entities(lang, text).is_ok(), "{what}:\n{text}");
        }
    }
    for side in SIDES {
        let found = check_files(files, side);
        assert!(found.is_empty(), "{what} ({side:?}): {found:?}");
    }
}

/// A new function that runs `body`.
fn body(body: &str) -> String {
    format!("\nexport async function u(x: any) {{\n  {body}\n}}\n")
}

/// `load` made async in `a.ts`, and `added` to `u.ts`, which starts with
/// `import`.
fn used(import: &str, added: &str) -> [File; 2] {
    [
        declares("a.ts", HOME, ASYNC_HOME, ""),
        user("u.ts", import, added),
    ]
}

/// The same for the method `K.load`.
fn class_used(added: &str) -> [File; 2] {
    [
        declares("a.ts", CLASS, ASYNC_CLASS, ""),
        user("u.ts", "import { K } from './a';\n", added),
    ]
}

/// `a.ts` with its function made async, and `u.ts` in three versions.
fn versions(base: &str, making: &str, calling: &str) -> [File; 2] {
    [
        declares("a.ts", HOME, ASYNC_HOME, ""),
        File {
            path: "u.ts",
            base: base.into(),
            making: making.into(),
            calling: calling.into(),
        },
    ]
}

/// The four uses of `CALL`.
const USES: [&str; 4] = [
    "const { n } = CALL;\n  return n;",
    "return CALL.n;",
    "return [...CALL];",
    "for (const y of CALL) one(y);",
];

/// The bead's smallest cases, word for word.
#[test]
fn the_smallest_cases_are_reported() {
    let object = "{ n: 1 }";
    let list = "[1]";
    for (what, value, added) in [
        (
            "ts-async-destructure",
            object,
            "const { n } = load();\nexport const m = n + 1;\n",
        ),
        ("ts-async-prop", object, "export const v = load().n;\n"),
        ("ts-async-spread", list, "export const v = [...load()];\n"),
        (
            "ts-async-forof",
            list,
            "for (const x of load()) void x;\n",
        ),
    ] {
        let home = |modifier: &str| {
            format!("export {modifier}function load() {{ return {value}; }}\n")
        };
        let old = "export const z = 1;\n";
        let files = [
            File {
                path: "a.ts",
                base: home(""),
                making: home("async "),
                calling: home(""),
            },
            File {
                path: "b.ts",
                base: old.into(),
                making: old.into(),
                calling: format!("import {{ load }} from \"./a.js\";\n{added}{old}"),
            },
        ];
        assert_broken(what, &files, "b.ts", "load");
        for (side, by, other) in [
            (MergeSide::Ours, "ours", "theirs"),
            (MergeSide::Theirs, "theirs", "ours"),
        ] {
            assert_eq!(
                check_files(&files, side)[0].message,
                format!(
                    "`load` was made async by {by}, but {other} added 1 call that uses its \
                     result without `await`"
                ),
                "{what}"
            );
        }
    }
}

#[test]
fn every_form_of_the_uses_is_reported() {
    for text in [
        "return (load()).n;",
        "return load()!.n;",
        "return load()?.n;",
        "return load().map(x);",
        "return load().n.then(x);",
        "const { n: a } = load();",
        "const { 'n': a } = load();",
        "const { n: { a } } = load();",
        "const { n = 1 } = load();",
        "const { n, ...r } = load();",
        "const { /* c */ n } = (load());",
        "let { n } = load();",
        "var { n } = load();",
        "return [1, ...load()];",
        "for (const { n } of load()) one(n);",
        "for (x of load()) one(x);",
    ] {
        assert_broken(text, &used(IMPORT, &body(text)), "u.ts", "load");
    }
    let exported = "\nexport const { n } = load();\n";
    assert_broken("exported", &used(IMPORT, exported), "u.ts", "load");
}

#[test]
fn every_way_to_call_is_reported() {
    let default = |text: &str| text.replace("export ", "export default ");
    for text in USES {
        let of = |call: &str| body(&text.replace("CALL", call));
        let alias = used("import { load as go } from './a';\n", &of("go()"));
        assert_broken(text, &alias, "u.ts", "load");
        let space = used("import * as a from './a';\n", &of("a.load()"));
        assert_broken(text, &space, "u.ts", "load");
        let files = [
            declares("a.ts", &default(HOME), &default(ASYNC_HOME), ""),
            user("u.ts", "import go from './a';\n", &of("go()")),
        ];
        assert_broken(text, &files, "u.ts", "load");
        let new = class_used(&of("new K().load()"));
        assert_broken(text, &new, "u.ts", "K.load");
        let typed = class_used(&of("s.load()").replace("x: any", "s: K"));
        assert_broken(text, &typed, "u.ts", "K.load");
        let files = [
            declares("a.js", HOME, ASYNC_HOME, ""),
            user("u.js", IMPORT, &of("load()").replace("x: any", "x")),
        ];
        assert_broken(text, &files, "u.js", "load");
    }
}

/// Rows that the older tests of the module had as silent.
#[test]
fn uses_that_were_once_out_of_reach_are_reported() {
    let added = "\nconst { length } = load('a');\none(length);\n";
    assert_broken("a pattern", &used(IMPORT, added), "u.ts", "load");
    let added = body("return s.load().length;").replace("x: any", "s: K");
    assert_broken("a method", &class_used(&added), "u.ts", "K.load");
    let own = declares("a.ts", CLASS, ASYNC_CLASS, &added);
    assert_broken("a method, same file", &[own], "a.ts", "K.load");
    let space = used("import * as a from './a';\n", &body("return a.load().x;"));
    assert_broken("a namespace", &space, "u.ts", "load");
    let added = body("const h = load(1).name;\n  const { name: g } = load(1);");
    for side in SIDES {
        let found = check_files(&used(IMPORT, &added), side);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].message.contains("added 2 calls"), "{found:?}");
    }
}

#[test]
fn a_use_that_a_promise_allows_is_silent() {
    for text in [
        "return load().then(x);",
        "return load().catch(x);",
        "return load().finally(x);",
        "const { then } = load();",
        "const { n, then } = load();",
        "const { catch: a } = load();",
        "return Promise.all([load()]);",
        "return load();",
        "await load();",
        "return (await load()).n;",
        "const { n } = await load();",
        "return [...(await load())];",
        "for (const y of await load()) one(y);",
        "for await (const y of load()) one(y);",
    ] {
        assert_silent(text, &used(IMPORT, &body(text)));
    }
}

#[test]
fn an_unclear_use_is_silent() {
    for text in [
        "for (const k in load()) one(k);",
        "return { ...load() };",
        "const { ...r } = load();",
        "const {} = load();",
        "const { [x]: a } = load();",
        "const { n, [x]: a } = load();",
        "const { n }: any = load();",
        "return (load() as any).n;",
        "return load?.().n;",
        "load().n = 1;",
        "delete load().n;",
        // Not followed.
        "return load()[0];",
        "const [a] = load();",
        "return x(...load());",
        "let n;\n  ({ n } = load());",
    ] {
        assert_silent(text, &used(IMPORT, &body(text)));
    }
}

#[test]
fn a_function_that_returned_a_promise_already_is_silent() {
    for (before, after) in [
        (
            "export function load(): Promise<any> {\n  return one();\n}\n",
            "export async function load(): Promise<any> {\n  return one();\n}\n",
        ),
        (
            "export function load() {\n  return Promise.resolve([1]);\n}\n",
            "export async function load() {\n  return Promise.resolve([1]);\n}\n",
        ),
    ] {
        for text in USES {
            let files = [
                declares("a.ts", before, after, ""),
                user("u.ts", IMPORT, &body(&text.replace("CALL", "load()"))),
            ];
            assert_silent(text, &files);
        }
    }
}

#[test]
fn a_break_the_merge_did_not_cause_is_silent() {
    for text in USES {
        let plain = format!("{IMPORT}{PADS}");
        let broken = format!("{plain}{}", body(&text.replace("CALL", "load()")));
        let edit = |text: &str| format!("// An edit.\n{text}");
        assert_broken("control", &versions(&plain, &plain, &broken), "u.ts", "load");
        assert_silent("in base", &versions(&broken, &broken, &edit(&broken)));
        assert_silent("on both sides", &versions(&plain, &broken, &broken));
        assert_silent("the async side's", &versions(&plain, &broken, &edit(&plain)));
        for (what, home) in [("async in base", ASYNC_HOME), ("never async", HOME)] {
            let [_, file] = versions(&plain, &plain, &broken);
            assert_silent(what, &[declares("a.ts", home, home, ""), file]);
        }
    }
}

#[test]
fn an_old_use_in_another_spelling_is_silent() {
    let of = |import: &str, text: &str| format!("{import}{PADS}{}", body(text));
    let new = of(IMPORT, "return load().n;");
    for old in [
        of("import * as a from './a';\n", "return a.load().n;"),
        of("import { load as go } from './a';\n", "return go().n;"),
        of("import { load } from './barrel';\n", "return load().n;"),
        of(IMPORT, "const h = load();\n  return h.n;"),
        of(IMPORT, "const { n } = load();\n  return n;"),
    ] {
        assert_silent(&old, &versions(&old, &old, &new));
    }
}

#[test]
fn a_name_that_may_mean_something_else_is_silent() {
    for text in USES {
        let call = text.replace("CALL", "load()");
        let shadowed = body(&format!("const load = x;\n  {call}"));
        assert_silent("shadowed", &used(IMPORT, &shadowed));
        let mocked = format!("{IMPORT}vi.mock('./a');\n");
        assert_silent("mocked", &used(&mocked, &body(&call)));
        let other = used("import { load } from './b';\n", &body(&call));
        assert_silent("another module", &other);
        // A limit of the module, not a doubt.
        let own = declares("a.ts", HOME, ASYNC_HOME, &body(&call));
        assert_silent("the declaring file", &[own]);
    }
}
