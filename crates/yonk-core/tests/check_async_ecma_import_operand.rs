//! Bead yonk-1lp83.159: one side makes a TypeScript or JavaScript function
//! `async`, the other adds `run() + 1` after `import { run } from './a'`, or
//! `const h = a.run()` through `import * as a from './a'`. Git merges both
//! cleanly and the result uses a promise as a value. Every case checks git's
//! own merged text, with the async side on either side.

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
const NAMED: &str = "import { run } from './a';\n";
const SPACE: &str = "import * as a from './a';\n";

/// `git merge-file -p`, which must merge cleanly.
fn git_merge(base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "yonk-async-ecma-operand-{}-{}",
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

/// [`home`] and a `src/u.ts` that starts with `head`, to which the calling
/// side adds `added`.
fn with_user(head: &str, added: &str) -> [File; 2] {
    [home(), user("src/u.ts", head, added)]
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

/// `body` in a function of a file that imports by name.
fn named(body: &str) -> [File; 2] {
    with_user(NAMED, &caller(body))
}

/// The same, through a namespace.
fn spaced(body: &str) -> [File; 2] {
    with_user(SPACE, &caller(body))
}

/// `src/u.ts` with a text of its own in every version.
fn versions(base: &str, making: &str, calling: &str) -> File {
    File {
        path: "src/u.ts",
        base: base.into(),
        making: making.into(),
        calling: calling.into(),
    }
}

/// The bead's cases, word for word.
#[test]
fn the_smallest_cases_are_reported() {
    let before = "export function run(): number {\n  return 1;\n}\n";
    let after = "export async function run(): Promise<number> {\n  return 1;\n}\n";
    let u = "export const u = 0;\n";
    for (what, calling) in [
        (
            "ts-async-direct-import",
            "import { run } from './a';\nexport const u = run() + 1;\n",
        ),
        (
            "ts-async-ns-variable",
            "import * as a from './a';\nexport function u() {\n  const h = a.run();\n  \
             return h + 1;\n}\n",
        ),
    ] {
        let file = |path, base: &str, making: &str, calling: &str| File {
            path,
            base: base.into(),
            making: making.into(),
            calling: calling.into(),
        };
        let files = [
            file("a.ts", before, after, before),
            file("u.ts", u, u, calling),
        ];
        assert_broken(what, &files, "u.ts", "run");
        for (side, made, added) in [
            (MergeSide::Ours, "ours", "theirs"),
            (MergeSide::Theirs, "theirs", "ours"),
        ] {
            assert_eq!(
                check_files(&files, side)[0].message,
                format!(
                    "`run` was made async by {made}, but {added} added 1 call that uses its \
                     result without `await`"
                ),
                "{what}"
            );
        }
    }
}

#[test]
fn an_operand_of_an_imported_function_is_reported() {
    for body in [
        "return run() + 1;",
        "return 1 - run();",
        "return (run()) * 2;",
        "return run() > 1;",
        "return run() === 1;",
        "return run() !== x;",
    ] {
        assert_broken(body, &named(body), "src/u.ts", "run");
    }
    let alias = with_user(
        "import { run as go } from './a';\n",
        &caller("return go() + 1;"),
    );
    assert_broken("alias", &alias, "src/u.ts", "run");
}

#[test]
fn a_variable_through_a_namespace_is_reported() {
    for uses in [
        "return h + 1;",
        "return h.length;",
        "return `${h}`;",
        "if (h) one();",
        "one(h > x);\n  return h + 1;",
    ] {
        let body = format!("const h = a.run();\n  {uses}");
        assert_broken(&body, &spaced(&body), "src/u.ts", "run");
    }
}

#[test]
fn what_the_function_returned_before_counts() {
    let promised = "export function run(): Promise<number> {\n  return load();\n}\n";
    let unknown = "export function run() {\n  return hash();\n}\n";
    let files = |before: &str, head: &str, body: &str| {
        let after = before.replace("export function", "export async function");
        [
            declares("src/a.ts", before, &after, ""),
            user("src/u.ts", head, &caller(body)),
        ]
    };
    let variable = "const h = a.run();\n  return h + 1;";
    assert_silent("promise", &files(promised, NAMED, "return run() + 1;"));
    assert_silent("promise in a variable", &files(promised, SPACE, variable));
    for (head, strong, weak) in [
        (NAMED, "return run() + 1;", "return run() === x;"),
        (SPACE, variable, "const h = a.run();\n  if (h) one();"),
    ] {
        assert_broken(strong, &files(unknown, head, strong), "src/u.ts", "run");
        assert_silent(weak, &files(unknown, head, weak));
    }
}

#[test]
fn a_use_that_may_be_of_a_promise_is_silent() {
    for body in [
        "await run();",
        "return (await run()) + 1;",
        "return run().then(one);",
        "return run();",
        "one(run());",
        "return run?.() + 1;",
        "return (run() as any) + 1;",
        "return run() && 1;",
        "return run`x` + 1;",
        "return run + 1;",
        "const h = run();\n  return await h;",
        "const h = run();\n  return h;",
        "const h = run();\n  one(h);",
        "const h = run();\n  h.then(one);",
        "const h = run();\n  one(h);\n  return h + 1;",
    ] {
        assert_silent(body, &named(body));
        let body = body.replace("run", "a.run");
        assert_silent(&body, &spaced(&body));
    }
}

#[test]
fn a_name_that_may_mean_something_else_is_silent() {
    let variable = caller("const h = a.run();\n  return h + 1;");
    let operand = caller("return run() + 1;");
    for (head, bad, name) in [(NAMED, &operand, "run"), (SPACE, &variable, "a")] {
        for extra in [
            "function p(NAME) {}\n",
            "function p({ NAME }) {}\n",
            "const p = NAME => 1;\n",
            "function p() {\n  const NAME = 1;\n}\n",
            "try {\n  one();\n} catch (NAME) {}\n",
            "NAME = x;\n",
        ] {
            let extra = extra.replace("NAME", name);
            assert_silent(&extra, &with_user(head, &format!("{bad}\n{extra}")));
        }
    }
    let replaced = format!("{variable}\na.run = x;\n");
    assert_silent("a.run = x", &with_user(SPACE, &replaced));
    for (head, added) in [
        (NAMED, "\nfunction g(run) {\n  return run() + 1;\n}\n"),
        (
            SPACE,
            "\nfunction g(a) {\n  const h = a.run();\n  return h + 1;\n}\n",
        ),
    ] {
        assert_silent("shadowed at the call", &with_user(head, added));
    }
}

#[test]
fn a_module_that_may_be_another_file_is_silent() {
    let variable = caller("const h = a.run();\n  return h + 1;");
    let operand = caller("return run() + 1;");
    for (head, default, bad) in [
        (NAMED, "import run from './a';\n", &operand),
        (SPACE, "import a from './a';\n", &variable),
    ] {
        assert_silent(default, &with_user(default, bad));
        for mock in [
            "vi.mock('./a');\n",
            "jest.doMock('./a', () => ({}));\n",
            "mock.module('./a', () => ({}));\n",
        ] {
            assert_silent(mock, &with_user(&format!("{head}{mock}"), bad));
        }
        let barrel = head.replace("./a", "./index");
        assert_silent("unseen barrel", &with_user(&barrel, bad));
        let index = user("src/index.ts", "export * from './a';\n", "\ntwo();\n");
        let files = [home(), index, user("src/u.ts", &barrel, bad)];
        assert_silent("barrel", &files);
        let index = user("src/a/index.ts", SYNC, "\ntwo();\n");
        let files = [home(), index, user("src/u.ts", head, bad)];
        assert_silent("two homes", &files);
    }
}

#[test]
fn a_break_the_merge_did_not_cause_is_silent() {
    for (head, body) in [
        (NAMED, "return run() + 1;"),
        (SPACE, "const h = a.run();\n  return h + 1;"),
    ] {
        let good = format!("{head}{PADS}");
        let bad = good.clone() + &caller(body);
        let edited = format!("{bad}\ntwo();\n");
        for (what, file) in [
            ("in base", versions(&bad, &bad, &edited)),
            ("on both sides", versions(&good, &bad, &bad)),
            ("on the async side only", versions(&good, &bad, &good)),
        ] {
            assert_silent(what, &[home(), file]);
        }
        for (what, base, making, calling) in [
            ("async on both sides", SYNC, ASYNC, ASYNC),
            ("async in base", ASYNC, ASYNC, ASYNC),
            ("one side made both changes", SYNC, SYNC, ASYNC),
            ("sync everywhere", SYNC, SYNC, SYNC),
        ] {
            let a = File {
                path: "src/a.ts",
                base: base.into(),
                making: making.into(),
                calling: calling.into(),
            };
            assert_silent(what, &[a, versions(&good, &good, &bad)]);
        }
    }
}

/// The old call was as broken; only its spelling changed.
#[test]
fn an_old_call_that_is_spelled_anew_is_silent() {
    let both = format!("{NAMED}{SPACE}{PADS}");
    for (old, new) in [
        ("return a.run() + 1;", "return run() + 1;"),
        ("const h = run();\n  return h + 1;", "return run() + 1;"),
        (
            "return a.run() + 1;",
            "const h = a.run();\n  return h + 1;",
        ),
        ("return run() + 1;", "const h = a.run();\n  return h + 1;"),
    ] {
        let (old, new) = (both.clone() + &caller(old), both.clone() + &caller(new));
        assert_silent(&new, &[home(), versions(&old, &old, &new)]);
    }
    for (head, body) in [
        (NAMED, "return run() + 1;"),
        (SPACE, "const h = a.run();\n  return h + 1;"),
    ] {
        let new = format!("{head}{PADS}{}", caller(body));
        let old = new.replace("./a", "./index");
        assert_silent("was a barrel", &[home(), versions(&old, &old, &new)]);
    }
    // The import changes with the call.
    let old = format!("{SPACE}{PADS}{}", caller("return a.run() + 1;"));
    let new = format!("{NAMED}{PADS}{}", caller("return run() + 1;"));
    assert_silent("other import", &[home(), versions(&old, &old, &new)]);
}

/// The other side only changes where `run` comes from: `./b` has a sync `run`
/// of its own.
#[test]
fn an_import_that_moves_to_the_async_function() {
    let moved = |head: &str, old: &str, new: &str| {
        let old = format!("{}{PADS}{}", head.replace("./a", "./b"), caller(old));
        let new = format!("{head}{PADS}{}", caller(new));
        let b = user("src/b.ts", SYNC, "\ntwo();\n");
        [home(), b, versions(&old, &old, &new)]
    };
    let variable = "const h = run();\n  return h + 1;";
    let operand = "return run() + 1;";
    for (old, new) in [
        (variable, variable),
        ("if (run()) one();", "if (run()) one();"),
        (operand, variable),
    ] {
        let files = moved(NAMED, old, new);
        assert_broken(new, &files, "src/u.ts", "run");
        assert_count(new, &files, 1);
    }
    // Documented limits.
    assert_silent(operand, &moved(NAMED, operand, operand));
    for body in ["return a.run() + 1;", "const h = a.run();\n  return h + 1;"] {
        assert_silent(body, &moved(SPACE, body, body));
    }
    // Both imports are of the declaring file, so the call was as broken.
    let old = format!("{SPACE}{PADS}{}", caller(&variable.replace("run", "a.run")));
    let new = format!("{NAMED}{PADS}{}", caller(variable));
    assert_silent("same file", &[home(), versions(&old, &old, &new)]);
}

#[test]
fn a_new_call_beside_or_instead_of_an_old_one_is_counted() {
    // Another object's `run` was no call of the function.
    let old = format!("{NAMED}{PADS}{}", caller("return svc.run() + 1;"));
    let new = old.replace("svc.run()", "run()");
    let files = [home(), versions(&old, &old, &new)];
    assert_count("instead of another method", &files, 1);

    // The async side awaits the call it knows.
    let old = format!("{NAMED}{}{PADS}", caller("return run() + 1;"));
    let awaited = old.replace("run() + 1", "(await run()) + 1");
    let added = format!("{old}\nexport const v = run() + 2;\n");
    let files = [home(), versions(&old, &awaited, &added)];
    assert_count("beside an awaited call", &files, 1);

    let both = format!("{NAMED}{SPACE}");
    let body = caller("const h = a.run();\n  return h + 1;") + "\nconst v = run() + 1;\n";
    assert_count("both imports", &with_user(&both, &body), 2);
}

/// A documented limit.
#[test]
fn an_operand_in_the_declaring_file_is_silent() {
    let added = caller("return run() + 1;");
    assert_silent("home", &[declares("src/a.ts", SYNC, ASYNC, &added)]);
}

#[test]
fn a_file_with_a_syntax_error_is_silent() {
    for (head, added) in [
        (NAMED, "\nconst u = run() + ;\n"),
        (NAMED, "\nconst u = run( + 1"),
        (NAMED, "\nconst u = run() + 1;\nfunction ( {\n"),
        (SPACE, "\nconst h = a.run();\none(h + );\n"),
    ] {
        for side in SIDES {
            let found = check_files(&with_user(head, added), side);
            assert!(found.is_empty(), "{added}: {found:?}");
        }
    }
}
