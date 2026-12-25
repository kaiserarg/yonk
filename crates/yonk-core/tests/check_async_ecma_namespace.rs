//! Bead yonk-1lp83.112: one side makes a TypeScript or JavaScript function
//! `async`, the other adds `a.run() + 1` through `import * as a from './a'`.
//! Git merges both cleanly and the result adds to a promise. Every case checks
//! git's own merged text, with the async side on either side.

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

const SYNC: &str = "export function run() {\n  return 1;\n}\n";
const ASYNC: &str = "export async function run() {\n  return 1;\n}\n";
const IMPORT: &str = "import * as a from './a';\n";
const BAD: &str = "\nexport function g() {\n  return a.run() + 1;\n}\n";

/// `git merge-file -p`, which must merge cleanly.
fn git_merge(base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "yonk-async-ecma-ns-{}-{}",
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

/// `src/a.ts` with the function of [`SYNC`] made async.
fn home() -> File {
    declares("src/a.ts", SYNC, ASYNC, "")
}

/// [`home`] and a `src/u.ts` that imports it whole, to which the calling side
/// adds `added`.
fn with_user(added: &str) -> [File; 2] {
    [home(), user("src/u.ts", IMPORT, added)]
}

/// A function that runs `body`.
fn caller(body: &str) -> String {
    format!("\nexport async function caller(x: number) {{\n  {body}\n}}\n")
}

/// The one finding's message, in both orders.
fn assert_count(what: &str, files: &[File], count: usize) {
    for side in SIDES {
        let found = check_files(files, side);
        assert_eq!(found.len(), 1, "{what} ({side:?}): {found:?}");
        let want = format!("added {count} call");
        assert!(found[0].message.contains(&want), "{what}: {found:?}");
    }
}

/// The bead's case, word for word.
#[test]
fn an_operand_through_a_namespace_is_reported() {
    let files = [
        File {
            path: "a.ts",
            base: SYNC.into(),
            making: ASYNC.into(),
            calling: SYNC.into(),
        },
        File {
            path: "u.ts",
            base: "export const u = 0;\n".into(),
            making: "export const u = 0;\n".into(),
            calling: "import * as a from './a';\nexport function g() {\n  return a.run() + 1;\n}\n"
                .into(),
        },
    ];
    assert_broken("ts-ns-async", &files, "u.ts", "run");
    for (side, made, added) in [
        (MergeSide::Ours, "ours", "theirs"),
        (MergeSide::Theirs, "theirs", "ours"),
    ] {
        assert_eq!(
            check_files(&files, side)[0].message,
            format!(
                "`run` was made async by {made}, but {added} added 1 call that uses its result \
                 without `await`"
            )
        );
    }
}

#[test]
fn every_direct_use_of_the_value_is_reported() {
    for body in [
        "return a.run() + 1;",
        "return 1 - a.run();",
        "return (a.run()) * 2;",
        "return a.run() > 1;",
        "return a.run() === 1;",
        "return a.run() !== x;",
        "if (a.run()) one();",
        "while (a.run()) one();",
        "return a.run() ? 1 : 2;",
        "return !a.run();",
        // Other members and types of the module may be read.
        "const t: a.T = a.other;\n  return a.run() + a.size;",
    ] {
        assert_broken(body, &with_user(&caller(body)), "src/u.ts", "run");
    }
}

#[test]
fn every_way_to_import_the_module_is_followed() {
    for (home, importer, import) in [
        ("src/a.ts", "src/u.ts", "import d, * as a from './a';"),
        ("src/a.ts", "src/u.ts", "import * as a from './a.js';"),
        ("src/a.ts", "src/u.tsx", "import * as a from './a';"),
        ("src/a.js", "src/u.js", "import * as a from './a';"),
        ("dir/index.ts", "u.ts", "import * as a from './dir';"),
        ("a.ts", "x/y/u.ts", "import * as a from '../../a';"),
        (
            "packages/pkg/src/a.ts",
            "test/u.ts",
            "import * as a from 'pkg/dist/a';",
        ),
    ] {
        let files = [
            declares(home, SYNC, ASYNC, ""),
            user(importer, &format!("{import}\n"), BAD),
        ];
        assert_broken(import, &files, importer, "run");
    }
    let clause = |text: &str| format!("export {{ run }};\n{}", text.replace("export ", ""));
    let files = [
        declares("src/a.ts", &clause(SYNC), &clause(ASYNC), ""),
        user("src/u.ts", IMPORT, BAD),
    ];
    assert_broken("export clause", &files, "src/u.ts", "run");
}

#[test]
fn calls_in_one_file_are_counted_in_one_finding() {
    let two = caller("one(a.run() + 1);\n  return a.run() > x;");
    assert_count("two", &with_user(&two), 2);
    let both = format!("import {{ run }} from './a';\n{IMPORT}");
    let mixed = caller("if (run()) one();\n  return a.run() + 1;");
    let files = [home(), user("src/u.ts", &both, &mixed)];
    assert_count("named and namespace", &files, 2);
    // What can't be judged by name says nothing about the namespace, and the
    // other way round.
    let mixed = caller("if (run()) one();\n  return a.run() + 1;") + "function p(run) {}\n";
    let files = [home(), user("src/u.ts", &both, &mixed)];
    assert_count("named unknown", &files, 1);
    let mixed = caller("if (run()) one();\n  return a.run() + 1;") + "function p(a) {}\n";
    let files = [home(), user("src/u.ts", &both, &mixed)];
    assert_count("namespace unknown", &files, 1);
    let spaces = "import * as a from './a';\nimport * as b from './a';\n";
    let added = caller("return a.run() + b.run();");
    let files = [home(), user("src/u.ts", spaces, &added)];
    assert_count("two namespaces", &files, 2);
}

#[test]
fn a_use_that_may_be_of_a_promise_is_silent() {
    for body in [
        "await a.run();",
        "return (await a.run()) + 1;",
        "return a.run();",
        "a.run().then(one);",
        "one(a.run());",
        "return [a.run()];",
        "return a.run?.() + 1;",
        "return a?.run() + 1;",
        "return (a.run() as any) + 1;",
        "return a.run() && 1;",
        "return a.run() ?? 1;",
        "return a.run() instanceof Promise;",
        "return a.other() + 1;",
        "return b.run() + 1;",
        "return a.b.run() + 1;",
        "return a.run + 1;",
        "return new a.run() + 1;",
        "return a.run`x` + 1;",
        // Not followed.
        "const h = a.run();\n  return h + 1;",
        "return a.run().x;",
        "return `${a.run()}`;",
        "return a['run']() + 1;",
    ] {
        assert_silent(body, &with_user(&caller(body)));
    }
}

#[test]
fn a_namespace_name_that_may_mean_something_else_is_silent() {
    for extra in [
        "function p(a) {}\n",
        "function p({ a }) {}\n",
        "function p({ b: a }) {}\n",
        "const p = a => 1;\n",
        "function p() {\n  const a = 1;\n}\n",
        "function p() {\n  function a() {}\n}\n",
        "function p() {\n  class a {}\n}\n",
        "for (const a of []) one();\n",
        "try {\n  one();\n} catch (a) {}\n",
        "type a = number;\n",
        // Reassigned, or its function replaced.
        "a = x;\n",
        "a.run = x;\n",
        "(a.run as any) = x;\n",
        "delete a.run;\n",
        "[a.run] = x;\n",
        // Passed on whole.
        "one(a);\n",
        "one({ a });\n",
        "one({ ...a });\n",
        "const p = a;\n",
        "const { run } = a;\n",
        "export { a };\n",
        "export default a;\n",
        "one(a[k]);\n",
        "vi.spyOn(a, 'run');\n",
    ] {
        assert_silent(extra, &with_user(&format!("{BAD}\n{extra}")));
    }
    let shadowed = "\nfunction g(a: Other) {\n  return a.run() + 1;\n}\n";
    assert_silent("shadowed at the call", &with_user(shadowed));
}

#[test]
fn a_module_that_may_be_another_file_is_silent() {
    for head in [
        "",
        "import * as a from 'a';\n",
        "import * as a from '@/a';\n",
        "import * as a from './other';\n",
        "import * as a from '../a';\n",
        "import a from './a';\n",
        "import type * as a from './a';\n",
        "const a = require('./a');\n",
        "import * as a from './a';\nvi.mock('./a');\n",
        "import * as a from './a';\njest.doMock('./a', () => ({}));\n",
        "import * as a from './a';\nmock.module('./a', () => ({}));\n",
    ] {
        assert_silent(head, &[home(), user("src/u.ts", head, BAD)]);
    }
    let index = user("src/a/index.ts", SYNC, "\ntwo();\n");
    let files = [home(), index, user("src/u.ts", IMPORT, BAD)];
    assert_silent("two homes", &files);
    // A barrel, changed by the merge or not.
    let barrel = "import * as a from './index';\n";
    let index = user("src/index.ts", "export * from './a';\n", "\ntwo();\n");
    let files = [home(), index, user("src/u.ts", barrel, BAD)];
    assert_silent("barrel", &files);
    assert_silent("unseen barrel", &[home(), user("src/u.ts", barrel, BAD)]);
    let (before, after) = (SYNC.replace("export ", ""), ASYNC.replace("export ", ""));
    for (before, after) in [
        (before.clone(), after.clone()),
        (
            format!("export {{ run as go }};\n{before}"),
            format!("export {{ run as go }};\n{after}"),
        ),
        (
            SYNC.replace("export", "export default"),
            ASYNC.replace("export", "export default"),
        ),
    ] {
        let files = [
            declares("src/a.ts", &before, &after, ""),
            user("src/u.ts", IMPORT, BAD),
        ];
        assert_silent(&before, &files);
    }
}

#[test]
fn what_the_function_returned_before_counts() {
    let files = |before: &str, after: &str, body: &str| {
        [
            declares("src/a.ts", before, after, ""),
            user("src/u.ts", IMPORT, &caller(body)),
        ]
    };
    let promised = "export function run(): Promise<number> {\n  return load();\n}\n";
    let after = promised.replace("export function", "export async function");
    assert_silent(
        "a promise before",
        &files(promised, &after, "return a.run() + 1;"),
    );
    let unknown = "export function run() {\n  return hash();\n}\n";
    let after = unknown.replace("export function", "export async function");
    for body in ["if (a.run()) one();", "return a.run() === x;"] {
        assert_silent(body, &files(unknown, &after, body));
    }
    let strong = files(unknown, &after, "return a.run() + 1;");
    assert_broken("unknown before", &strong, "src/u.ts", "run");
}

#[test]
fn a_break_the_merge_did_not_cause_is_silent() {
    let bad = format!("{IMPORT}{PADS}{BAD}");
    let good = format!("{IMPORT}{PADS}");
    let u = |base: &str, making: &str, calling: &str| File {
        path: "src/u.ts",
        base: base.into(),
        making: making.into(),
        calling: calling.into(),
    };
    let edited = format!("{bad}\ntwo();\n");
    for (what, file) in [
        ("in base", u(&bad, &bad, &edited)),
        ("on both sides", u(&good, &bad, &bad)),
        ("on the async side only", u(&good, &bad, &good)),
    ] {
        assert_silent(what, &[home(), file]);
    }
    let a = |base: &str, making: &str, calling: &str| File {
        path: "src/a.ts",
        base: base.into(),
        making: making.into(),
        calling: calling.into(),
    };
    for (what, file) in [
        ("async on both sides", a(SYNC, ASYNC, ASYNC)),
        ("async in base", a(ASYNC, ASYNC, ASYNC)),
        ("async on the calling side", a(SYNC, SYNC, ASYNC)),
        ("sync everywhere", a(SYNC, SYNC, SYNC)),
    ] {
        assert_silent(what, &[file, u(&good, &good, &bad)]);
    }
    // The old call was as broken; only its spelling changed.
    let both = format!("import {{ run }} from './a';\n{IMPORT}{PADS}");
    for (old, new) in [
        ("if (run()) one();", "if (a.run()) one();"),
        ("return run() + 1;", "return a.run() + 1;"),
        (
            "const h = a.run();\n  return h + 1;",
            "return a.run() + 1;",
        ),
    ] {
        let (old, new) = (both.clone() + &caller(old), both.clone() + &caller(new));
        assert_silent(&new, &[home(), u(&old, &old, &new)]);
    }
    let renamed = "import { run as go } from './a';\n";
    let old = format!("{renamed}{IMPORT}{}", caller("return go() + 1;"));
    let new = old.replace("go() + 1", "a.run() + 1");
    assert_silent("alias", &[home(), u(&old, &old, &new)]);
}

#[test]
fn a_file_with_a_syntax_error_is_silent() {
    for added in [
        format!("{BAD}\nfunction ( {{\n"),
        "\nconst u = a.run() + ;\n".to_string(),
        "\nconst u = a.run( + 1".to_string(),
    ] {
        for side in SIDES {
            let found = check_files(&with_user(&added), side);
            assert!(found.is_empty(), "{added}: {found:?}");
        }
    }
}
