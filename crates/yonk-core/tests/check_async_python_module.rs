//! Bead yonk-1lp83.161: one side makes a Python function `async def`, the
//! other adds a call through its module (`a.load()["k"]`) or by an alias
//! (`from a import load as l`) that uses its result without `await`. Every
//! case checks git's own merged text, with the async side on either side.

use std::fs;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::parse::parse_entities;
use yonk_core::Language;

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// Keeps the two sides' hunks apart.
const PADS: &str = "

def pad1():
    one()
    two()


def pad2():
    three()
";

const SYNC: &str = "def load():\n    return 1\n";
const ASYNC: &str = "async def load():\n    return 1\n";
const DIRECT: &str = "from a import load\n";
const MODULE: &str = "import a\n";
const ALIAS: &str = "from a import load as l\n";

/// `git merge-file -p`, which must merge cleanly.
fn git_merge(base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "yonk-async-python-module-{}-{}",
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

fn file(path: &'static str, base: &str, making: &str, calling: &str) -> File {
    File {
        path,
        base: base.to_string(),
        making: making.to_string(),
        calling: calling.to_string(),
    }
}

/// The file with the function: `before` becomes `after` on one side, the other
/// appends `added`.
fn declares(path: &'static str, before: &str, after: &str, added: &str) -> File {
    file(
        path,
        &format!("{before}{PADS}"),
        &format!("{after}{PADS}"),
        &format!("{before}{PADS}{added}"),
    )
}

/// A file that starts with `head`, to which only the calling side adds `added`.
fn user(path: &'static str, head: &str, added: &str) -> File {
    declares(path, head, head, added)
}

/// `a.py` with `load` made async.
fn home() -> File {
    declares("a.py", SYNC, ASYNC, "")
}

/// A function with the statement `body`.
fn caller(body: &str) -> String {
    format!("\n\nasync def use(d, g, x):\n    {body}\n")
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

fn message(name: &str, side: MergeSide, calls: &str) -> String {
    let (made, added) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    format!("{made} made `{name}` async, but {added} added {calls} without `await`")
}

/// Exactly one finding, for `name` in the file at `path`, in both orders.
fn assert_finding(what: &str, files: &[File], path: &str, name: &str, calls: &str) {
    for side in SIDES {
        let found = check_files(files, side);
        assert_eq!(found.len(), 1, "{what} ({side:?}): {found:?}");
        let f = &found[0];
        // Any kind but `BothEdited` makes `yonk check` exit 2.
        assert_eq!(f.kind, FindingKind::ArityMismatch, "{what}");
        assert_eq!(f.symbol, name, "{what}");
        assert_eq!(f.side, Some(side), "{what}");
        assert_eq!(f.path.as_deref(), Some(path), "{what}");
        assert_eq!(f.message, message(name, side, calls), "{what}");
    }
}

fn assert_broken(what: &str, files: &[File], path: &str) {
    assert_finding(what, files, path, "load", "a call that uses its result");
}

/// No finding in either order, and not because a file can't be read.
fn assert_silent(what: &str, files: &[File]) {
    for side in SIDES {
        for f in files {
            let merged = f.sides(side).2;
            for text in [&f.base, &f.making, &f.calling, &merged] {
                let parsed = parse_entities(Language::Python, text);
                assert!(parsed.is_ok(), "{what}:\n{text}");
            }
        }
        let found = check_files(files, side);
        assert!(found.is_empty(), "{what} ({side:?}): {found:?}");
    }
}

/// The head of `b.py`, and how it calls `load` there, for both forms.
const FORMS: [(&str, &str); 2] = [(MODULE, "a.load()"), (ALIAS, "l()")];

/// `a.py`, and a `b.py` that starts with `head` and gets `added`.
fn with(head: &str, added: &str) -> [File; 2] {
    [home(), user("b.py", head, added)]
}

/// `b.py` with its padding: `head`, then `tail`.
fn padded(head: &str, tail: &str) -> String {
    format!("{head}{PADS}{tail}")
}

#[test]
fn the_smallest_cases_are_reported_once() {
    let load = "def load():\n    return {\"k\": 1}\n";
    for main in [
        "import a\n\nx = a.load()[\"k\"]\n",
        "from a import load as l\n\nx = l()[\"k\"]\n",
    ] {
        let files = [
            file("a.py", load, &format!("async {load}"), load),
            file("main.py", "x = 1\n", "x = 1\n", main),
        ];
        assert_broken(main, &files, "main.py");
    }
}

#[test]
fn every_way_to_name_the_function_is_reported() {
    for (head, call) in [
        (MODULE, "a.load()"),
        ("import a as m\n", "m.load()"),
        ("import os, a\n", "a.load()"),
        ("import a\nfrom a import other\n", "a.load()"),
        ("import a\nimport b as c\n", "a.load()"),
        ("import a\n\n\ndef load():\n    return 2\n", "a.load()"),
        ("import a\nfrom c import load\n", "a.load()"),
        ("import a\nfrom a import load\n", "a.load()"),
        ("import a\nfrom a import load as l\n", "a.load()"),
        ("import a\nfrom a import load as l\n", "l()"),
        (ALIAS, "l()"),
        ("from a import other, load as l\n", "l()"),
        ("from a import load, load as l\n", "l()"),
        ("from a import load as l\n\ng(l)\ng(k=l)\ng(l=1, k=d.l)\n", "l()"),
        ("import a\n\ng(a)\ng(a.load)\ng(k=a.load, a=1)\n", "a.load()"),
    ] {
        for body in [
            format!("return {call}['k']"),
            format!("return {call} + 1"),
            format!("return [i for i in {call}]"),
            format!("r = {call}\n    return r['k']"),
            call.to_string(),
        ] {
            let what = format!("{head}{body}");
            assert_broken(&what, &with(head, &caller(&body)), "b.py");
        }
    }
}

#[test]
fn a_module_in_a_package_is_reported_through_a_relative_import() {
    for import in ["from .a import load as l\n", "from pkg.a import load as l\n"] {
        let files = [
            declares("pkg/a.py", SYNC, ASYNC, ""),
            user("pkg/b.py", import, &caller("return l()['k']")),
        ];
        assert_broken(import, &files, "pkg/b.py");
    }
    let files = [
        declares("a/__init__.py", SYNC, ASYNC, ""),
        user("b.py", MODULE, &caller("return a.load()['k']")),
    ];
    assert_broken("the package itself", &files, "b.py");
}

#[test]
fn calls_of_a_file_are_one_finding() {
    let calls = "2 calls that use their result";
    for (head, body) in [
        (MODULE, "return a.load() + a.load().x"),
        (ALIAS, "return l() + l().x"),
        ("import a\nfrom a import load as l\n", "return l() + a.load().x"),
        ("import a\nfrom a import load\n", "return load() + a.load().x"),
    ] {
        let files = with(head, &caller(body));
        assert_finding(body, &files, "b.py", "load", calls);
    }
}

#[test]
fn a_generator_is_reported_with_the_lines_of_its_uses() {
    let rows = "def rows():\n    yield 1\n";
    for (head, body, uses) in [
        (MODULE, "for r in a.rows():\n        g(r)", "a plain iteration over it (line 14)"),
        ("from a import rows as l\n", "return list(l())", "a plain iteration over it (line 14)"),
        (
            "import a\nfrom a import rows as l\n",
            "g(list(l()))\n    g(list(a.rows()))\n    g(list(l()))",
            "3 plain iterations over it (lines 15, 16, 17)",
        ),
    ] {
        let files = [
            declares("a.py", rows, &format!("async {rows}"), ""),
            user("b.py", head, &caller(body)),
        ];
        for (side, made, added) in [
            (MergeSide::Ours, "ours", "theirs"),
            (MergeSide::Theirs, "theirs", "ours"),
        ] {
            let found = check_files(&files, side);
            assert_eq!(found.len(), 1, "{body} ({side:?}): {found:?}");
            assert_eq!(found[0].path.as_deref(), Some("b.py"));
            let expected =
                format!("{made} made the generator `rows` async, but {added} added {uses}");
            assert_eq!(found[0].message, expected);
        }
    }
}

#[test]
fn a_name_that_is_bound_again_is_silent() {
    let forms = [
        ("a", MODULE, "a.load()"),
        ("m", "import a as m\n", "m.load()"),
        ("l", ALIAS, "l()"),
    ];
    for (name, head, call) in forms {
        let used = caller(&format!("return {call}['k']"));
        for again in [
            format!("\n\ndef other({name}):\n    pass\n"),
            format!("\n\ndef other({name}=1):\n    pass\n"),
            format!("\n\ndef other(*{name}):\n    pass\n"),
            format!("\n\ndef other({name}: int):\n    pass\n"),
            format!("\n\nother = lambda {name}: 1\n"),
            format!("\n\n{name} = fake\n"),
            format!("\n\n{name}: int = fake\n"),
            format!("\n\n{name}, b = fake\n"),
            format!("\n\n({name} := fake)\n"),
            format!("\n\ndel {name}\n"),
            format!("\n\nfor {name} in d:\n    pass\n"),
            format!("\n\nc = [1 for {name} in d]\n"),
            format!("\n\nwith d as {name}:\n    pass\n"),
            format!("\n\ntry:\n    pass\nexcept E as {name}:\n    pass\n"),
            format!("\n\nmatch d:\n    case {name}:\n        pass\n"),
            format!("\n\ndef {name}():\n    pass\n"),
            format!("\n\nclass {name}:\n    pass\n"),
            format!("\n\ndef other():\n    global {name}\n    {name} = 1\n"),
            format!("\n\ndef other():\n    global {name}\n"),
            format!("\n\nimport {name}\n"),
            format!("\n\nimport {name}.b\n"),
            format!("\n\nimport c as {name}\n"),
            format!("\n\nfrom c import {name}\n"),
            format!("\n\nfrom c import d as {name}\n"),
            format!("\n\ntry:\n    import c as {name}\nexcept ImportError:\n    pass\n"),
            "\n\nfrom c import *\n".to_string(),
            "\n\nd.load = fake\n".to_string(),
            "\n\nsetattr(d, 'load', fake)\n".to_string(),
        ] {
            let what = format!("{head}{again}");
            assert_silent(&what, &with(head, &format!("{again}{used}")));
            // Also if it was there before.
            assert_silent(&what, &with(&format!("{head}{again}"), &used));
        }
    }
    for (head, body) in [
        ("import a\n\na.load = fake\n", "return a.load()['k']"),
        ("import a\n\ndel a.load\n", "return a.load()['k']"),
        ("import a\n\nf = a.load\n", "return a.load()['k']"),
        ("from a import load as l\n\nf = l\n", "return l()['k']"),
        ("import a\nfrom a import load as l\n\na.load = fake\n", "return l()['k']"),
        ("from a import load as l, load as k\n", "return l()['k']"),
        (MODULE, "a = g\n    return a.load()['k']"),
        (ALIAS, "l = g\n    return l()['k']"),
        (MODULE, "load = a.load()\n    return load['k']"),
    ] {
        assert_silent(&format!("{head}{body}"), &with(head, &caller(body)));
    }
}

#[test]
fn an_import_that_is_no_statement_of_the_module_is_silent() {
    for (head, call) in FORMS {
        let import = head.trim_end();
        let used = caller(&format!("return {call}['k']"));
        for head in [
            format!("try:\n    {import}\nexcept ImportError:\n    pass\n"),
            format!("if FAST:\n    {import}\n"),
            format!("if TYPE_CHECKING:\n    {import}\n"),
            format!("def other():\n    {import}\n"),
            format!("class K:\n    {import}\n"),
        ] {
            assert_silent(&head, &with(&head, &used));
        }
        let local = caller(&format!("{import}\n    return {call}['k']"));
        assert_silent("in the calling function", &with("import os\n", &local));
    }
}

#[test]
fn a_module_that_may_be_another_one_is_silent() {
    for (head, call) in [
        ("import os\n", "a.load()"),
        ("import c as a\n", "a.load()"),
        ("import c\n", "c.load()"),
        ("from c import load as l\n", "l()"),
        ("from a import other as l\n", "l()"),
        ("from .. import a\n", "a.load()"),
        (MODULE, "x.load()"),
        (MODULE, "a.b.load()"),
        (MODULE, "a().load()"),
    ] {
        let files = with(head, &caller(&format!("return {call}['k']")));
        assert_silent(&format!("{head}{call}"), &files);
    }
    for (path, head, call) in [
        ("b.py", "import pkg.a as m\n", "m.load()"),
        ("b.py", "import pkg.a\n", "pkg.a.load()"),
        ("b.py", "from pkg import a\n", "a.load()"),
        ("pkg/b.py", "from . import a\n", "a.load()"),
        // Only a script finds the file next to it.
        ("pkg/b.py", MODULE, "a.load()"),
        ("pkg/b.py", ALIAS, "l()"),
    ] {
        let files = [
            declares("pkg/a.py", SYNC, ASYNC, ""),
            user(path, head, &caller(&format!("return {call}['k']"))),
        ];
        assert_silent(&format!("{path}: {head}"), &files);
    }
    for (head, call) in FORMS {
        let files = [
            home(),
            user("a/__init__.py", "import os\n", ""),
            user("b.py", head, &caller(&format!("return {call}['k']"))),
        ];
        assert_silent("a.py and a/__init__.py", &files);
    }
}

#[test]
fn a_coroutine_that_is_run_or_handed_on_is_silent() {
    for (head, call) in FORMS {
        for body in [
            "return asyncio.run(CALL)",
            "asyncio.run(CALL)",
            "asyncio.create_task(CALL)",
            "await CALL",
            "return (await CALL)['k']",
            "r = await CALL\n    return r['k']",
            "r = CALL\n    return (await r)['k']",
            "return CALL",
            "return g(CALL)",
            "return g(k=CALL)",
            "return [CALL]",
            "CALL.close()",
            "try:\n        return CALL['k']\n    except TypeError:\n        return 0",
        ] {
            let body = body.replace("CALL", call);
            assert_silent(&body, &with(head, &caller(&body)));
        }
    }
}

#[test]
fn a_function_that_may_have_returned_an_awaitable_is_silent() {
    let import = "from c import fetch\n\n\n";
    for (before, after) in [
        (
            format!("{import}def load():\n    return fetch()\n"),
            format!("{import}async def load():\n    return await fetch()\n"),
        ),
        (
            "def load() -> Awaitable[int]:\n    return x\n".to_string(),
            "async def load() -> int:\n    return await x\n".to_string(),
        ),
    ] {
        for (head, call) in FORMS {
            let files = [
                declares("a.py", &before, &after, ""),
                user("b.py", head, &caller(&format!("return {call}['k']"))),
            ];
            assert_silent(&before, &files);
        }
    }
}

#[test]
fn a_call_that_is_not_new_in_the_merge_is_silent() {
    for (head, call) in FORMS {
        let used = caller(&format!("return {call}['k']"));
        let (import, calls) = (padded(head, ""), padded(head, &used));
        let edited = format!("import os\n{calls}");
        for (what, b) in [
            ("only the async side", file("b.py", &import, &calls, &import)),
            ("both sides", file("b.py", &import, &calls, &calls)),
            ("in base", file("b.py", &calls, &calls, &calls)),
            ("in base, edited file", file("b.py", &calls, &calls, &edited)),
        ] {
            assert_silent(what, &[home(), b]);
        }
        let files = [
            home(),
            file("b.py", &calls, &calls, &import),
            file("c.py", "", "", &format!("{head}{used}")),
        ];
        assert_silent("moved to another file", &files);
        for (what, a) in [
            ("async before", declares("a.py", ASYNC, ASYNC, "\n\nother()\n")),
            ("never async", declares("a.py", SYNC, SYNC, "\n\nother()\n")),
        ] {
            assert_silent(what, &[a, user("b.py", head, &used)]);
        }
    }
}

#[test]
fn a_broken_call_that_is_only_written_in_another_way_is_silent() {
    let all = "import a\nfrom a import load\nfrom a import load as l\n";
    let own = "import a\n\n\ndef load():\n    return 1\n";
    // The head and call of `b.py` before, and after the calling side's edit.
    for (what, before, after) in [
        ("function to module", (DIRECT, "load()"), (MODULE, "a.load()")),
        ("function to alias", (DIRECT, "load()"), (ALIAS, "l()")),
        ("module to function", (MODULE, "a.load()"), (DIRECT, "load()")),
        ("alias to module", (ALIAS, "l()"), (MODULE, "a.load()")),
        ("module to alias", (MODULE, "a.load()"), (ALIAS, "l()")),
        ("all imported", (all, "load()"), (all, "a.load()")),
        ("another name", ("import a\nm = a\n", "m.load()"), (MODULE, "a.load()")),
        (
            "another name beside the function",
            ("import a\nfrom a import load\nm = a\n", "m.load()"),
            ("import a\nfrom a import load\n", "a.load()"),
        ),
        ("kept in a variable", ("import a\nf = a.load\n", "f()"), (MODULE, "a.load()")),
        (
            "kept in a variable beside the function",
            ("import a\nfrom a import load\nf = a.load\n", "f()"),
            ("import a\nfrom a import load\n", "a.load()"),
        ),
        ("own function deleted", (own, "a.load()"), (MODULE, "a.load()")),
        (
            "import moved out of a try",
            ("try:\n    import a\nexcept ImportError:\n    pass\n", "a.load()"),
            (MODULE, "a.load()"),
        ),
        (
            "alias moved out of a try",
            ("try:\n    from a import load as l\nexcept ImportError:\n    pass\n", "l()"),
            (ALIAS, "l()"),
        ),
    ] {
        let text = |(head, call): (&str, &str)| {
            padded(head, &caller(&format!("return {call}['k']")))
        };
        let (old, new) = (text(before), text(after));
        assert_silent(what, &[home(), file("b.py", &old, &old, &new)]);
    }
}

#[test]
fn odd_input_gives_no_panic() {
    let marks = "<<<<<<< ours\none()\n=======\ntwo()\n>>>>>>> theirs\n";
    for (head, call) in FORMS {
        let [a, b] = with(head, &caller(&format!("größe = {call}\n    return größe['é']")));
        for side in SIDES {
            let (a_ours, a_theirs, a_merged) = a.sides(side);
            let (ours, theirs, merged) = b.sides(side);
            let run = |merged: &str| {
                check_merge(&[
                    FileVersions {
                        path: a.path,
                        base: &a.base,
                        ours: a_ours,
                        theirs: a_theirs,
                        merged: &a_merged,
                    },
                    FileVersions {
                        path: b.path,
                        base: &b.base,
                        ours,
                        theirs,
                        merged,
                    },
                ])
            };
            assert_eq!(run(&merged).len(), 1);
            for cut in (0..merged.len()).filter(|&at| merged.is_char_boundary(at)) {
                run(&merged[..cut]);
            }
            let found = run(&format!("{merged}{marks}"));
            assert!(
                found.iter().all(|f| f.kind != FindingKind::ArityMismatch),
                "{found:?}"
            );
        }
    }
}
