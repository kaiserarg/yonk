//! Bead yonk-1lp83.373: one side makes a Python function `async def`, the other
//! adds a statement that unpacks its result without `await`, as `x, y = load()`
//! does, which raises `TypeError` for a coroutine. Every case checks git's own
//! merged text, with the async side on either side.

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

const SYNC: &str = "def load():\n    return 1, 2\n";
const ASYNC: &str = "async def load():\n    return 1, 2\n";
const IMPORT: &str = "from a import load\n";
const UNPACK: &str = "x, y = load()";

/// `git merge-file -p`, which must merge cleanly.
fn git_merge(base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "yonk-async-python-unpack-{}-{}",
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

/// `a.py`, and a `b.py` that imports `load` and gets a function with `body`.
fn using(body: &str) -> [File; 2] {
    [home(), user("b.py", IMPORT, &caller(body))]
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

#[test]
fn the_smallest_case_is_reported_once() {
    let use_ = "from a import load\n\n\ndef f():\n    x, y = load()\n    return x\n";
    let files = [
        file("a.py", SYNC, ASYNC, SYNC),
        file("u.py", "Z = 0\n", "Z = 0\n", use_),
    ];
    assert_broken("py-async-unpack", &files, "u.py");
}

#[test]
fn every_way_to_unpack_the_result_is_reported() {
    for body in [
        UNPACK,
        "x, = load()",
        "(x, y) = load()",
        "(x,) = load()",
        "((x, y)) = load()",
        "[x] = load()",
        "x, *y = load()",
        "x, (y, z) = load()",
        "x, y = (load())",
        "x, y = r = load()",
        "r = x, y = load()",
        "r = load()\n    x, y = r",
        "r = load()\n    x, y = (r)",
        "try:\n        x, y = load()\n    except ValueError:\n        return 0",
    ] {
        assert_broken(body, &using(body), "b.py");
    }
}

#[test]
fn every_way_to_reach_the_function_is_reported() {
    for (import, body) in [
        ("import a\n", "x, y = a.load()"),
        ("import a as m\n", "x, y = m.load()"),
        ("from a import load as get\n", "x, y = get()"),
    ] {
        let files = [home(), user("b.py", import, &caller(body))];
        assert_broken(import, &files, "b.py");
    }
    let files = [home(), user("b.py", IMPORT, "\n\nx, y = load()\n")];
    assert_broken("a statement of the module", &files, "b.py");
    let same = declares("a.py", SYNC, ASYNC, &caller(UNPACK));
    assert_broken("same file", &[same], "a.py");

    let class = |def: &str| format!("class K:\n    {def} load(self):\n        return 1, 2\n");
    let method = "\n    def use(self):\n        x, y = self.load()\n        return x\n";
    let own = file(
        "a.py",
        &class("def"),
        &class("async def"),
        &format!("{}{method}", class("def")),
    );
    let calls = "a call that uses its result";
    for side in SIDES {
        let found = check_files(std::slice::from_ref(&own), side);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].kind, FindingKind::ArityMismatch);
        assert_eq!(found[0].symbol, "load");
        assert_eq!(found[0].message, message("K.load", side, calls));
    }
}

/// The "made async" rows of `check_results_python.rs` and
/// `check_results_python_indirect.rs`: the number of values changes too.
#[test]
fn a_function_that_also_returns_more_values_is_one_finding() {
    let more = ASYNC.replace("1, 2", "1, 2, 3");
    for body in [UNPACK, "r = load()\n    x, y = r"] {
        let files = [
            declares("a.py", SYNC, &more, ""),
            user("b.py", IMPORT, &caller(body)),
        ];
        assert_broken(body, &files, "b.py");
    }
}

#[test]
fn a_for_over_a_literal_is_reported() {
    for value in ["1, 2", "(1, 2)", "[1, 2]"] {
        let def = |word: &str| format!("{word} load():\n    return {value}\n");
        for body in [
            "for i in load():\n        g(i)",
            "return [i for i in load()]",
        ] {
            let files = [
                declares("a.py", &def("def"), &def("async def"), ""),
                user("b.py", IMPORT, &caller(body)),
            ];
            assert_broken(&format!("{value}: {body}"), &files, "b.py");
        }
    }
}

#[test]
fn a_use_that_does_not_certainly_unpack_a_coroutine_is_silent() {
    for body in [
        "task = load()",
        "task = load()\n    x, y = await task",
        "x, y = await load()",
        "(x) = load()",
        "((x)) = load()",
        "x, y = load(), 1",
        "x, y = (load(), 1)",
        "x, y = g(load())",
        "x, y = load() or d",
        "x, y = load() if g else d",
        "r = load()\n    g(r)\n    x, y = r",
        "r = load()\n    x, y = r, 1",
        "try:\n        x, y = load()\n    except TypeError:\n        return 0",
    ] {
        assert_silent(body, &using(body));
    }
}

#[test]
fn a_function_that_is_not_certainly_a_new_coroutine_is_silent() {
    let fetch = "from c import fetch\n\n\n";
    let typed = "from typing import Awaitable\n\n\n";
    for (what, before, after) in [
        (
            "decorated",
            format!("@sync\n{SYNC}"),
            format!("@sync\n{ASYNC}"),
        ),
        (
            "returned an awaitable",
            format!("{fetch}def load():\n    return fetch()\n"),
            format!("{fetch}async def load():\n    return await fetch()\n"),
        ),
        (
            "annotated as awaitable",
            format!("{typed}def load() -> Awaitable[tuple]:\n    return get()\n"),
            format!("{typed}async def load() -> tuple:\n    return 1, 2\n"),
        ),
        ("async in base", ASYNC.into(), ASYNC.replace("1, 2", "3, 4")),
        (
            "a generator",
            "def load():\n    yield 1\n".into(),
            "async def load():\n    yield 1\n".into(),
        ),
    ] {
        let files = [
            declares("a.py", &before, &after, ""),
            user("b.py", IMPORT, &caller(UNPACK)),
        ];
        assert_silent(what, &files);
    }
    let files = [
        file("a.py", SYNC, ASYNC, ASYNC),
        user("b.py", IMPORT, &caller(UNPACK)),
    ];
    assert_silent("made async by both sides", &files);
}

#[test]
fn an_unpacking_that_was_already_broken_is_silent() {
    let plain = format!("{IMPORT}{PADS}");
    let used = format!("{plain}{}", caller(UNPACK));
    let edited = used.replace("import load\n", "import load\n\nZ = 1\n");
    for (what, b) in [
        ("in base", file("b.py", &used, &used, &used)),
        (
            "in base, edited elsewhere",
            file("b.py", &used, &used, &edited),
        ),
        (
            "only on the async side",
            file("b.py", &plain, &used, &plain),
        ),
        ("on both sides", file("b.py", &plain, &used, &used)),
    ] {
        assert_silent(what, &[home(), b]);
    }
    let moved = [
        home(),
        file("b.py", &used, &used, &plain),
        file("c.py", "", "", &used),
    ];
    assert_silent("moved to another file", &moved);

    for old in [
        "x, y = load() or d",
        "x, y = load() if g else d",
        "x, y = (load() or d)",
        "x, y = r = load()",
        "r = load()\n    x, y = r",
    ] {
        let before = format!("{plain}{}", caller(old));
        assert_silent(old, &[home(), file("b.py", &before, &before, &used)]);
    }
}

#[test]
fn odd_input_does_not_panic() {
    let name = |text: &str| text.replace("load", "größe");
    let files = [
        declares("a.py", &name(SYNC), &name(ASYNC), ""),
        user("b.py", &name(IMPORT), &caller("é, ü = größe()")),
    ];
    let calls = "a call that uses its result";
    assert_finding("umlauts", &files, "b.py", "größe", calls);

    let added = caller("é, (ü) = r = größe()  # é");
    let f = declares("a.py", &name(SYNC), &name(ASYNC), &added);
    for side in SIDES {
        let (ours, theirs, merged) = f.sides(side);
        let run = |base: &str, ours: &str, theirs: &str, merged: &str| {
            check_merge(&[FileVersions {
                path: "a.py",
                base,
                ours,
                theirs,
                merged,
            }])
            .iter()
            .filter(|f| f.kind == FindingKind::ArityMismatch)
            .count()
        };
        assert_eq!(run(&f.base, ours, theirs, &merged), 1);
        for cut in (0..merged.len()).filter(|&at| merged.is_char_boundary(at)) {
            run(&f.base, ours, theirs, &merged[..cut]);
        }
        let broken = |text: &str| format!("{text}(((");
        for found in [
            run("", ours, theirs, &merged),
            run(&f.base, "", theirs, &merged),
            run(&f.base, ours, "", &merged),
            run(&f.base, ours, theirs, ""),
            run("", "", "", ""),
            run(&broken(&f.base), ours, theirs, &merged),
            run(&f.base, &broken(ours), theirs, &merged),
            run(&f.base, ours, &broken(theirs), &merged),
            run(&f.base, ours, theirs, &broken(&merged)),
        ] {
            assert_eq!(found, 0);
        }
    }
}
