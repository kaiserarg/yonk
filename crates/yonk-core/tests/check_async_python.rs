//! Beads yonk-957t5 and yonk-1lp83.58: one side makes a Python function or
//! method `async def`, the other adds a call that uses its result, right there
//! or through a variable, without `await`. Git merges both cleanly
//! and the result uses a coroutine as a value. Every case checks git's own
//! merged text, with the async side on either side.

use std::fs;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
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
const IMPORT: &str = "from a import load\n";

/// `git merge-file -p`, which must merge cleanly.
fn git_merge(base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "yonk-async-python-{}-{}",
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
    let use_ = "from a import load\n\n\ndef use():\n    return load() + 1\n";
    let files = [
        file("a.py", SYNC, ASYNC, SYNC),
        file("b.py", "", "", use_), // New on the calling side.
    ];
    assert_broken("smallest", &files, "b.py");
}

#[test]
fn every_use_a_coroutine_does_not_support_is_reported() {
    for body in [
        "return load() + 1",
        "return 1 + load()",
        "return load() - 1",
        "return load() * 2",
        "return load() / 2",
        "return load() // 2",
        "return load() % 2",
        "return load() ** 2",
        "x += load()",
        "x //= load()",
        "return -load()",
        "return +load()",
        "return load().name",
        "return load().name()",
        "return await load().name()",
        "return load()[0]",
        "load()[0] = 1",
        "for i in load():\n        g(i)",
        "return [i for i in load()]",
        "return {i: 1 for i in load() if i}",
        "load()",
        "load()  # now",
        "(load())",
        "return ((load())) + 1",
        "return g(load() + 1)",
        "try:\n        return load() + 1\n    except ValueError:\n        return 0",
    ] {
        assert_broken(body, &using(body), "b.py");
    }
}

#[test]
fn every_way_to_reach_the_function_is_reported() {
    let added = caller("return load() + 1");
    let same = declares("a.py", SYNC, ASYNC, &added);
    assert_broken("same file", &[same], "a.py");

    let comment = |def: &str| format!("# Loads it.\n\n# def old():\n{def}");
    let same = declares("a.py", &comment(SYNC), &comment(ASYNC), &added);
    assert_broken("comment above", &[same], "a.py");

    for (at, path, import) in [
        ("pkg/a.py", "pkg/b.py", "from .a import load\n"),
        ("pkg/a.py", "pkg/sub/b.py", "from ..a import load\n"),
        ("pkg/a.py", "b.py", "from pkg.a import load\n"),
        ("src/pkg/a.py", "tests/b.py", "from pkg.a import load\n"),
        ("pkg/__init__.py", "b.py", "from pkg import load\n"),
        ("a.py", "b.py", "from a import (\n    load,\n    other,\n)\n"),
    ] {
        let files = [declares(at, SYNC, ASYNC, ""), user(path, import, &added)];
        assert_broken(import, &files, path);
    }

    let late = "\n\ndef use():\n    from a import load\n\n    return load() + 1\n";
    let files = [home(), user("b.py", "import os\n", late)];
    assert_broken("import in a function", &files, "b.py");
}

#[test]
fn two_calls_in_a_file_are_one_finding() {
    let files = using("return load() + load().x");
    let calls = "2 calls that use their result";
    assert_finding("two calls", &files, "b.py", "load", calls);
}

#[test]
fn each_calling_file_gets_its_own_finding() {
    let added = caller("return load() + 1");
    let files = [
        home(),
        user("b.py", IMPORT, &added),
        user("c.py", IMPORT, &added),
    ];
    for side in SIDES {
        let found = check_files(&files, side);
        let paths: Vec<_> = found.iter().filter_map(|f| f.path.as_deref()).collect();
        assert_eq!(paths, ["b.py", "c.py"], "{found:?}");
    }
}

#[test]
fn a_coroutine_that_is_run_or_handed_on_is_silent() {
    for body in [
        "return asyncio.run(load())",
        "asyncio.run(load())",
        "t = asyncio.create_task(load())",
        "asyncio.create_task(load())",
        "return await asyncio.gather(load(), load())",
        "return load()",
        "return g(load())",
        "return g(x=load())",
        "return await load()",
        "await load()",
        "return (await load()).x",
        "return (await load()) + 1",
        "return await (load())",
    ] {
        assert_silent(body, &using(body));
    }
}

#[test]
fn a_use_that_may_work_on_a_coroutine_is_silent() {
    for body in [
        "x = load()",
        "x = load()\n    return await x",
        "load().close()",
        "load().send(None)",
        "return load().cr_frame",
        "return load().__await__()",
        "return d[load()]",
        "async for i in load():\n        g(i)",
        "return [i async for i in load()]",
        "return load() | x",
        "return load() >> x",
        "return load() @ x",
        "x |= load()",
        "return load() == x",
        "return not load()",
        "return [load()]",
        "return [load() for i in x]",
        "yield load()",
        "yield from load()",
        "return g(*load())",
        "return lambda: load()",
        "return f'{load()}'",
        "if load():\n        g()",
        "with load() as y:\n        g(y)",
        "try:\n        return load() + 1\n    except TypeError:\n        return 0",
        "try:\n        return load().x\n    except (KeyError, AttributeError):\n        return 0",
        "with pytest.raises(TypeError):\n        load() + 1",
    ] {
        assert_silent(body, &using(body));
    }
}

#[test]
fn a_function_that_is_not_certainly_a_plain_coroutine_is_silent() {
    let twice = "\n\ndef load():\n    return 2\n";
    for (what, before, after) in [
        (
            "decorated",
            format!("@sync\n{SYNC}"),
            format!("@sync\n{ASYNC}"),
        ),
        (
            "decorated by the async side",
            SYNC.to_string(),
            format!("@sync\n{ASYNC}"),
        ),
        (
            "async generator",
            "def load():\n    yield 1\n".to_string(),
            "async def load():\n    yield 1\n".to_string(),
        ),
        (
            "defined twice",
            format!("{SYNC}{twice}"),
            format!("{ASYNC}{twice}"),
        ),
        (
            "under an if",
            "if x:\n    def load():\n        return 1\n".to_string(),
            "if x:\n    async def load():\n        return 1\n".to_string(),
        ),
        (
            "wrapped",
            format!("{SYNC}\n\nload = wrap(load)\n"),
            format!("{ASYNC}\n\nload = wrap(load)\n"),
        ),
        (
            "wrapped by the async side",
            SYNC.to_string(),
            format!("{ASYNC}\n\nload = wrap(load)\n"),
        ),
        (
            "replaced through globals",
            SYNC.to_string(),
            format!("{ASYNC}\n\nglobals()['load'] = wrap(load)\n"),
        ),
        (
            "a method",
            "class K:\n    def load(self):\n        return 1\n".to_string(),
            "class K:\n    async def load(self):\n        return 1\n".to_string(),
        ),
    ] {
        let added = caller("return load() + 1");
        let files = [
            declares("a.py", &before, &after, ""),
            user("b.py", IMPORT, &added),
        ];
        assert_silent(what, &files);
        assert_silent(what, &[declares("a.py", &before, &after, &added)]);
    }

    // The calling side wraps it.
    let wraps = "\n\nload = wrap(load)\n";
    let files = [
        declares("a.py", SYNC, ASYNC, wraps),
        user("b.py", IMPORT, &caller("return load() + 1")),
    ];
    assert_silent("wrapped by the calling side", &files);
}

#[test]
fn a_function_that_already_returned_an_awaitable_is_silent() {
    let import = "from c import fetch\n\n\n";
    let chain = |a: &str, w: &str| {
        format!("{import}{a}def get():\n    return {w}fetch()\n\n\n{a}def load():\n    return {w}get()\n")
    };
    for (what, before, after) in [
        (
            "imported",
            format!("{import}def load():\n    return fetch()\n"),
            format!("{import}async def load():\n    return await fetch()\n"),
        ),
        (
            "awaited into a variable",
            format!("{import}def load():\n    return (fetch())\n"),
            format!("{import}async def load():\n    x = await fetch(1)\n    return x\n"),
        ),
        (
            "async in the same file",
            "async def fetch():\n    return 1\n\n\ndef load():\n    return fetch()\n".into(),
            "async def fetch():\n    return 1\n\n\nasync def load():\n    return await fetch()\n"
                .into(),
        ),
        (
            "sync in the same file, but awaited",
            format!("{import}def get():\n    return fetch()\n\n\ndef load():\n    return get()\n"),
            format!(
                "{import}def get():\n    return fetch()\n\n\nasync def load():\n    return await get()\n"
            ),
        ),
        ("through another", chain("", ""), chain("async ", "await ")),
        (
            "annotated",
            "def load() -> Awaitable[int]:\n    return x\n".into(),
            "async def load() -> int:\n    return await x\n".into(),
        ),
        (
            "annotated with a string",
            "def load() -> 'asyncio.Future[int]':\n    return x\n".into(),
            "async def load() -> int:\n    return await x\n".into(),
        ),
    ] {
        let files = [
            declares("a.py", &before, &after, ""),
            user("b.py", IMPORT, &caller("load()")),
        ];
        assert_silent(what, &files);
    }
}

#[test]
fn a_function_that_returned_a_plain_value_is_reported() {
    let both = |a: &str, w: &str| {
        format!("{a}def fetch():\n    return 1\n\n\n{a}def load():\n    return {w}fetch()\n")
    };
    for (what, before, after) in [
        ("made async too", both("", ""), both("async ", "await ")),
        (
            "annotated",
            "def load() -> int:\n    return fetch()\n".to_string(),
            "async def load() -> int:\n    return await fetch()\n".to_string(),
        ),
        (
            "ran the coroutine",
            "def load():\n    return asyncio.run(fetch())\n".to_string(),
            "async def load():\n    return await fetch()\n".to_string(),
        ),
        (
            "inlined a sync function",
            both("", ""),
            "def fetch():\n    return 1\n\n\nasync def load():\n    return 1\n".to_string(),
        ),
        (
            "inlined and deleted a sync function",
            both("", ""),
            "async def load():\n    return 1\n".to_string(),
        ),
    ] {
        let files = [
            declares("a.py", &before, &after, ""),
            user("b.py", IMPORT, &caller("load()")),
        ];
        assert_broken(what, &files, "b.py");
    }
}

#[test]
fn an_import_that_may_not_bind_the_called_name_is_silent() {
    let call = caller("return load() + 1");
    for (what, head) in [
        (
            "in another function",
            "def other():\n    from a import load\n\n    return g(load())\n",
        ),
        (
            "under a try",
            "try:\n    from a import load\nexcept ImportError:\n    pass\n",
        ),
        ("under an if", "if FAST:\n    from a import load\n"),
        ("in a class", "class K:\n    from a import load\n"),
    ] {
        assert_silent(what, &[home(), user("b.py", head, &call)]);
    }
    let default = "\n\ndef use(x=load() + 1):\n    from a import load\n\n    return x\n";
    let files = [home(), user("b.py", "import os\n", default)];
    assert_silent("a default of the importing function", &files);
}

#[test]
fn an_absolute_import_that_may_mean_two_files_is_silent() {
    let call = caller("return load() + 1");
    let files = |import: &str| {
        [
            home(),
            user("pkg/a.py", SYNC, "\n\nother()\n"),
            user("pkg/b.py", import, &call),
        ]
    };
    assert_silent("root or sibling", &files(IMPORT));
    assert_broken("relative", &files("from ..a import load\n"), "pkg/b.py");

    // The name of a file next to the caller, which only a script can import.
    let sibling = declares("pkg/a.py", SYNC, ASYNC, "");
    assert_silent("sibling", &[sibling, user("pkg/b.py", IMPORT, &call)]);

    // A call that moves out of such a file was perhaps broken before.
    let old = format!("{IMPORT}{PADS}{call}");
    let files = [
        declares("pkg/a.py", SYNC, ASYNC, ""),
        file("pkg/b.py", &old, &old, &format!("{IMPORT}{PADS}")),
        file("pkg/c.py", "", "", &format!("from .a import load\n{call}")),
    ];
    assert_silent("moved from a script", &files);
}

#[test]
fn a_name_that_may_mean_something_else_is_silent() {
    let call = caller("return load() + 1");
    for (what, head, added) in [
        ("no import", "import os\n", call.clone()),
        ("another module", "from c import load\n", call.clone()),
        ("star import", "from a import *\n", call.clone()),
        (
            "star import beside it",
            "from a import load\nfrom c import *\n",
            call.clone(),
        ),
        (
            "two imports",
            "from a import load\nfrom c import load\n",
            call.clone(),
        ),
        (
            "alias",
            "from a import load as fetch\n",
            caller("return fetch() + 1"),
        ),
        (
            "another name's alias",
            "from a import other as load\n",
            call.clone(),
        ),
        ("module", "import a\n", caller("return a.load() + 1")),
        (
            "parameter",
            IMPORT,
            "\n\ndef use(load):\n    return load() + 1\n".to_string(),
        ),
        (
            "local",
            IMPORT,
            caller("load = g\n    return load() + 1"),
        ),
        (
            "loop variable",
            IMPORT,
            caller("for load in d:\n        g(load() + 1)"),
        ),
        (
            "nested def",
            IMPORT,
            caller("def load():\n        return 1\n\n    return load() + 1"),
        ),
        (
            "wrapped in the calling file",
            "from a import load\n\nload = wrap(load)\n",
            call.clone(),
        ),
        (
            "attribute replaced",
            "import a\nfrom a import load\n\na.load = fake\n",
            call.clone(),
        ),
        (
            "patch",
            "from unittest.mock import patch\nfrom a import load\n",
            call.clone(),
        ),
        (
            "module namespace",
            "import a\nfrom a import load\n\na.__dict__['load'] = fake\n",
            call.clone(),
        ),
        (
            "vars",
            "import a\nfrom a import load\n\nvars(a)['load'] = fake\n",
            call.clone(),
        ),
        ("exec", "from a import load\n\nexec(CODE)\n", call.clone()),
        (
            "setattr",
            IMPORT,
            caller("g.setattr('a.load', x)\n    return load() + 1"),
        ),
    ] {
        assert_silent(what, &[home(), user("b.py", head, &added)]);
    }

    let files = [
        home(),
        user("a/__init__.py", "import os\n", ""),
        user("b.py", IMPORT, &call),
    ];
    assert_silent("a.py and a/__init__.py", &files);
}

#[test]
fn a_merge_that_breaks_nothing_new_is_silent() {
    let (one, two) = (caller("return load() + 1"), "\n\nother()\n");
    let with = |head: &str, tail: &str| format!("{head}{PADS}{tail}");
    let import = with(IMPORT, "");
    let calls = with(IMPORT, &one);
    let more = format!("import os\n{calls}");
    for (what, b) in [
        ("only the async side calls", file("b.py", &import, &calls, &import)),
        ("both sides call", file("b.py", &import, &calls, &calls)),
        ("an old call", file("b.py", &calls, &calls, &calls)),
        ("an old call, edited file", file("b.py", &calls, &calls, &more)),
        (
            "the calling side awaits",
            user("b.py", IMPORT, &caller("return await load() + 1")),
        ),
    ] {
        assert_silent(what, &[home(), b]);
    }
    for (what, a) in [
        ("async before", declares("a.py", ASYNC, ASYNC, two)),
        ("sync after", declares("a.py", ASYNC, SYNC, two)),
        ("never async", declares("a.py", SYNC, SYNC, two)),
        ("both made it async", file("a.py", SYNC, ASYNC, ASYNC)),
    ] {
        assert_silent(what, &[a, user("b.py", IMPORT, &one)]);
    }
    let both = file("a.py", SYNC, &with(ASYNC, &one), SYNC);
    assert_silent("one side did both", &[both]);
}

/// `a.py`, a `b.py` that starts with `head` and loses its call on the calling
/// side, and a new `c.py` with the statement `body` there.
fn moving(head: &str, body: &str) -> [File; 3] {
    let old = format!("{head}{PADS}{}", caller("return load() + 1"));
    let new = format!("{IMPORT}{}", caller(body));
    [
        home(),
        file("b.py", &old, &old, &format!("{head}{PADS}")),
        file("c.py", "", "", &new),
    ]
}

#[test]
fn a_call_that_only_moved_to_another_file_is_silent() {
    assert_silent("moved", &moving(IMPORT, "return load() + 1"));

    // One of the two calls in `c.py` is new.
    let two = "return load() + load().x";
    let calls = "2 calls that use their result";
    assert_finding("moved and new", &moving(IMPORT, two), "c.py", "load", calls);

    // Unknown how many calls `b.py` had.
    let patch = format!("from unittest.mock import patch\n{IMPORT}");
    assert_silent("moved from an unsure file", &moving(&patch, two));
}

#[test]
fn odd_input_gives_no_finding_and_no_panic() {
    let f = declares("a.py", SYNC, ASYNC, &caller("return load() + 1"));
    let marks = "<<<<<<< ours\none()\n=======\ntwo()\n>>>>>>> theirs\n";
    for side in SIDES {
        let (ours, theirs, merged) = f.sides(side);
        let run = |base: &str, ours: &str, theirs: &str, merged: &str| {
            check(Language::Python, base, ours, theirs, merged)
        };
        assert_eq!(run(&f.base, ours, theirs, &merged).len(), 1);
        for found in [
            run(&f.base, ours, theirs, &format!("{merged}{marks}")),
            run(&format!("{}(((", f.base), ours, theirs, &merged),
            run(&f.base, &format!("{ours}((("), theirs, &merged),
            run(&f.base, ours, &format!("{theirs}((("), &merged),
            run("", ours, theirs, &merged),
            run(&f.base, ours, theirs, ""),
            run("", "", "", ""),
        ] {
            assert!(
                found.iter().all(|f| f.kind != FindingKind::ArityMismatch),
                "{found:?}"
            );
        }
        for f in [
            method("return self.load(3)[0]"),
            declares("a.py", SYNC, ASYNC, &caller("größe = load()\n    return größe[0]")),
        ] {
            let (ours, theirs, merged) = f.sides(side);
            assert_eq!(run(&f.base, ours, theirs, &merged).len(), 1);
            for cut in (0..merged.len()).filter(|&at| merged.is_char_boundary(at)) {
                run(&f.base, ours, theirs, &merged[..cut]);
            }
            for found in [
                run(&f.base, ours, theirs, &format!("{merged}{marks}")),
                run(&f.base, ours, &format!("{theirs}((("), &merged),
                run("", ours, theirs, &merged),
                run(&f.base, ours, theirs, ""),
            ] {
                assert!(
                    found.iter().all(|f| f.kind != FindingKind::ArityMismatch),
                    "{found:?}"
                );
            }
        }
        let broken = format!("{}\ndef (((\n", caller("return load() + 1"));
        let found = check_files(&[home(), user("b.py", IMPORT, &broken)], side);
        assert!(found.is_empty(), "{found:?}");
    }
}

#[test]
fn names_that_are_not_ascii_are_read() {
    let name = |text: &str| text.replace("load", "größe");
    let files = [
        declares("a.py", &name(SYNC), &name(ASYNC), ""),
        user(
            "b.py",
            &name(IMPORT),
            &caller("höhe = 'é'\n    return größe() + 1"),
        ),
    ];
    let calls = "a call that uses its result";
    assert_finding("umlauts", &files, "b.py", "größe", calls);
}

const LOAD: &str = "def load(self, x):\n        return [x]\n";

/// A method whose caller is added at the end of its class, which starts with
/// `head`, has `load` and then `members`. `tail` is on both sides.
fn class_with(head: &str, load: &str, members: &str, added: &str, tail: &str) -> File {
    let text = |load: &str, added: &str| {
        format!(
            "{head}\n    {load}\n    def pad(self):\n        one()\n        two()\n        \
             three()\n{members}{added}{tail}"
        )
    };
    let made = load.replacen("def load", "async def load", 1);
    file("a.py", &text(load, ""), &text(&made, ""), &text(load, added))
}

/// A method with the statement `body`.
fn last(body: &str) -> String {
    format!("\n    def last(self, d, g):\n        {body}\n")
}

/// `class S` with `load`, and a new method with the statement `body`.
fn method(body: &str) -> File {
    class_with("class S:", LOAD, "", &last(body), "")
}

fn assert_method_broken(what: &str, files: &[File]) {
    for side in SIDES {
        let found = check_files(files, side);
        assert_eq!(found.len(), 1, "{what} ({side:?}): {found:?}");
        let f = &found[0];
        assert_eq!(f.kind, FindingKind::ArityMismatch, "{what}");
        assert_eq!(f.symbol, "load", "{what}");
        assert_eq!(f.side, Some(side), "{what}");
        assert_eq!(f.path.as_deref(), Some("a.py"), "{what}");
        let expected = message("S.load", side, "a call that uses its result");
        assert_eq!(f.message, expected, "{what}");
    }
}

#[test]
fn the_smallest_result_used_through_a_variable_is_reported() {
    let load = "def load(x):\n    return [x]\n";
    let use_ = "from a import load\n\n\ndef g():\n    r = load(1)\n    return r[0]\n";
    let files = [
        file("a.py", load, &format!("async {load}"), load),
        file("u.py", "U = 0\n", "U = 0\n", use_),
    ];
    assert_broken("bead case", &files, "u.py");
}

#[test]
fn the_smallest_method_called_through_self_is_reported() {
    let class = |a: &str, last: &str| {
        format!(
            "class S:\n    {a}def load(self, x):\n        return [x]\n\n    \
             def first(self):\n        return 1\n\n    \
             def last(self):\n        return {last}\n"
        )
    };
    let files = [file(
        "a.py",
        &class("", "2"),
        &class("async ", "2"),
        &class("", "self.load(3)[0]"),
    )];
    assert_method_broken("bead case", &files);
}

#[test]
fn every_first_use_of_a_variable_that_breaks_is_reported() {
    for body in [
        "r = load()\n    return r[0]",
        "r = load(); return r[0]",
        "r = (load())\n    return (r)[0]",
        "r = load()\n    return r.x",
        "r = load()\n    return r + 1",
        "r = load()\n    r[0] = 1",
        "r = load()\n    r[0] = r[1]",
        "r = load()\n    for i in r:\n        g(i)",
        "r = load()\n    return [i for i in r]",
        "r = load()\n    g(x)\n    if x:\n        g(r[0])\n    return r",
        "if x:\n        r = load()\n        g(r.x)",
        "r = load()\n    g(r[0], r=1, k=d.r)\n    return r",
        "r = load()\n    try:\n        return r[0]\n    except KeyError:\n        return 0",
    ] {
        assert_broken(body, &using(body), "b.py");
    }
}

#[test]
fn a_variable_that_may_hold_something_else_is_silent() {
    for body in [
        // Awaited, returned, passed on or assigned again before the use.
        "r = load()\n    r = await r\n    return r[0]",
        "r = load()\n    s = await r\n    return s[0] + r[0]",
        "r = await load()\n    return r[0]",
        "r = load()\n    if x:\n        return r\n    return r[0]",
        "r = load()\n    g(r)\n    return r[0]",
        "r = load()\n    g(k=r)\n    return r[0]",
        "r = load()\n    s = r\n    return r[0]",
        "r = load()\n    r = [1]\n    return r[0]",
        "r = load()\n    r, s = x\n    return r[0]",
        "r = load()\n    r += x\n    return r[0]",
        "r = load()\n    if inspect.isawaitable(r):\n        g()\n    return r[0]",
        // Bound in another way.
        "r = load()\n    if (r := g()):\n        return r[0]",
        "r = load()\n    with x as r:\n        return r[0]",
        "r = load()\n    del r\n    return r[0]",
        "r = load()\n    import r\n    return r.x",
        "r = load()\n    for r in x:\n        g(r[0])",
        "r = load()\n    return [r[0] for r in d]",
        "r = load()\n    match x:\n        case r:\n            return r[0]",
        "r = load()\n    def h():\n        nonlocal r\n        r = [1]\n    h()\n    return r[0]",
        "global r\n    r = load()\n    g()\n    return r[0]",
        "d = load()\n    return d[0]",
        "r: list = load()\n    return r[0]",
        "r = s = load()\n    return r[0]",
        "r, s = load(), 1\n    return r[0]",
        // Perhaps not run after the assignment, or not with it.
        "r = load()\n    def h():\n        return r[0]\n    return h",
        "r = load()\n    return lambda: r[0]",
        "if x:\n        r = load()\n    return r[0]",
        "while x:\n        g(r[0])\n        r = load()",
        "r = load()\n    return r[0] if isinstance(r, list) else await r",
        "r = load()\n    d[r[0]] = await r",
        "r = load()\n    return [r[0] for i in d if g(r)]",
        // Nothing breaks.
        "r = load()\n    r",
        "r = load()\n    r.close()",
        "r = load()\n    return d[r]",
        "r = load()\n    async for i in r:\n        g(i)",
        "r = load()\n    try:\n        return r[0]\n    except TypeError:\n        return r",
        "try:\n        r = load()\n        return r[0]\n    except TypeError:\n        return 0",
    ] {
        assert_silent(body, &using(body));
    }
    for (what, added) in [
        ("module variable", "\n\nr = load()\nprint(r[0])\n"),
        ("class variable", "\n\nclass K:\n    r = load()\n    s = r[0]\n"),
    ] {
        assert_silent(what, &[home(), user("b.py", IMPORT, added)]);
    }
}

#[test]
fn every_call_of_a_method_through_self_that_breaks_is_reported() {
    for body in [
        "return self.load(3)[0]",
        "return self.load(3) + 1",
        "return [i for i in self.load(3)]",
        "self.load(3)",
        "r = self.load(3)\n        return r[0]",
        "type(self).x = self.load(3)[0]",
        "type(self).x = 1\n        return self.load(3)[0]",
        "g(type(self).load)\n        return self.load(3)[0]",
        "self.x = 1\n        for i in self.load(self.x):\n            g(self, i)",
    ] {
        assert_method_broken(body, &[method(body)]);
    }
    // Whether `self` is bound again is looked up for each method.
    let two = format!(
        "{}{}",
        last("self = g\n        return self.load(3)[0]"),
        last("return self.load(3)[0]").replace("last", "third")
    );
    assert_method_broken("one of two", &[class_with("class S:", LOAD, "", &two, "")]);
    let added = last("return self.load(3)[0]");
    for head in ["class S():", "class S(object):", "# Loads.\nclass S:\n    'Doc.'"] {
        assert_method_broken(head, &[class_with(head, LOAD, "", &added, "")]);
    }
    let tail = "\n\nclass T(S):\n    def other(self):\n        return S().load(1)\n";
    let files = [
        class_with("class S:", LOAD, "", &added, tail),
        user("b.py", "from a import S\n", "\n\ndef use():\n    return S().load(2)\n"),
    ];
    assert_method_broken("a subclass that doesn't define it", &files);
}

#[test]
fn a_method_that_may_be_another_one_is_silent() {
    let added = last("return self.load(3)[0]");
    let plain = |tail: &str| class_with("class S:", LOAD, "", &added, tail);
    let own = "    def load(self, x):\n        return [x]\n";
    let on_type = |body: &str| {
        let fake = format!("\n    def fake(self, f):\n        {body}\n");
        class_with("class S:", LOAD, &fake, &added, "")
    };
    for (what, f) in [
        ("subclass", plain(&format!("\n\nclass T(S):\n{own}"))),
        (
            "indirect subclass",
            plain(&format!("\n\nclass T(S):\n    pass\n\n\nclass U(T):\n{own}")),
        ),
        (
            "attribute of a subclass",
            plain("\n\nclass T(S):\n    load = fake\n"),
        ),
        (
            "base",
            class_with(&format!("class B:\n{own}\n\nclass S(B):"), LOAD, "", &added, ""),
        ),
        ("unknown base", class_with("class S(B):", LOAD, "", &added, "")),
        (
            "metaclass",
            class_with("class S(metaclass=M):", LOAD, "", &added, ""),
        ),
        (
            "decorated method",
            class_with("class S:\n    @sync", LOAD, "", &added, ""),
        ),
        ("decorated class", class_with("@sync\nclass S:", LOAD, "", &added, "")),
        (
            "instance attribute",
            class_with(
                "class S:",
                LOAD,
                "\n    def fake(self, f):\n        self.load = f\n",
                &added,
                "",
            ),
        ),
        (
            "wrapped in the class",
            class_with("class S:", LOAD, "\n    load = wrap(load)\n", &added, ""),
        ),
        (
            "conditional method",
            class_with(
                "class S:",
                LOAD,
                "\n    if FAST:\n        def load(self, x):\n            return [x]\n",
                &added,
                "",
            ),
        ),
        ("replaced on the class", plain("\n\nS.load = fake\n")),
        ("replaced on a type", plain("\n\ntype(s).load = fake\n")),
        (
            "replaced on a type, annotated",
            plain("\n\ntype(s).load: int = fake\n"),
        ),
        ("replaced on `type(self)`", on_type("type(self).load = f")),
        (
            "replaced on `type(self)`, annotated",
            on_type("type(self).load: int = f"),
        ),
        (
            "replaced on `type(self)` under an `if`",
            on_type("if f:\n            type(self).load = lambda self, x: [x]"),
        ),
        ("type alias of the class name", plain("\n\ntype S = int\n")),
        ("setattr", plain("\n\nsetattr(S, NAME, fake)\n")),
        ("class bound again", plain("\n\nS = wrap(S)\n")),
        ("class imported", plain("\n\nfrom c import S\n")),
        ("star import", plain("\n\nfrom c import *\n")),
        (
            "__getattribute__",
            class_with(
                "class S:",
                LOAD,
                "\n    def __getattribute__(self, name):\n        return fake\n",
                &added,
                "",
            ),
        ),
        (
            "async generator",
            class_with(
                "class S:",
                "def load(self, x):\n        yield x\n",
                "",
                &added,
                "",
            ),
        ),
        (
            "nested class",
            class_with(
                "class S:\n    class load:\n        pass\n",
                LOAD,
                "",
                &added,
                "",
            ),
        ),
    ] {
        assert_silent(what, &[f]);
    }
    for (what, text) in [
        ("subclass elsewhere", format!("from a import S\n\n\nclass T(S):\n{own}")),
        ("replaced elsewhere", "from a import S\n\nS.load = fake\n".into()),
        (
            "replaced on a type elsewhere",
            "from a import s\n\ntype(s).load = fake\n".into(),
        ),
        (
            "replaced on a type elsewhere, annotated",
            "from a import s\n\ntype(s).load: int = fake\n".into(),
        ),
        (
            "patched elsewhere",
            "from unittest.mock import patch\n\npatch('a.S.load')\n".into(),
        ),
    ] {
        // Whichever side has it.
        for f in [
            user("b.py", &text, "\n\nother()\n"),
            file("b.py", "", "", &text),
            file("b.py", "", &text, ""),
        ] {
            assert_silent(what, &[method("return self.load(3)[0]"), f]);
        }
    }
}

#[test]
fn a_method_call_that_is_not_certainly_on_the_class_is_silent() {
    for body in [
        "return g.load(3)[0]",
        "return S.load(self, 3)[0]",
        "return self.x.load(3)[0]",
        "return super().load(3)[0]",
        "return self.load(3)",
        "return g(self.load(3))",
        "return self.load(3).close()",
        "return self.load[0]",
        "self = g\n        return self.load(3)[0]",
        "for self in d:\n            self.load(3)[0]",
        "with g as self:\n            return self.load(3)[0]",
        "def h(self):\n            return self.load(3)[0]\n        return h",
        "return lambda: self.load(3)[0]",
        "try:\n            return self.load(3)[0]\n        except TypeError:\n            return 0",
        "r = self.load(3)\n        g(r)\n        return r[0]",
    ] {
        assert_silent(body, &[method(body)]);
    }
    let body = "\n        return self.load(3)[0]\n";
    for def in [
        "\n    @staticmethod\n    def last(self):",
        "\n    @wrap\n    def last(self):",
        "\n    def last(this, self):",
        "\n    def last(*self):",
        "\n    def last(self=None):",
        "\n\ndef last(self):",
        "\n\nclass T:\n    def last(self):",
        "\n    class T:\n        def last(self):\n    ",
    ] {
        let body = if def.ends_with(' ') { "        return self.load(3)[0]\n" } else { body };
        let added = format!("{def}{body}");
        assert_silent(def, &[class_with("class S:", LOAD, "", &added, "")]);
    }
}

#[test]
fn a_value_that_was_already_awaitable_is_silent() {
    // The body of `load` before and after, for a function `load(c)`.
    for (before, after) in [
        ("return c.get()", "return await c.get()"),
        ("return c.client.get(1)", "r = await c.client.get(1)\n    return r"),
        ("return c.task", "return await c.task"),
        ("return c", "return await c"),
        ("r = fetch()\n    return r", "return await fetch()"),
        ("r = fetch()\n    return r", "r = fetch()\n    return await r"),
        ("t = c.task\n    return t", "return await c.task"),
        ("return c.task or fetch()", "return await fetch()"),
        ("return asyncio.create_task(go(c))", "return await go(c)"),
        ("return ensure_future(go(c))", "return await go(c)"),
        ("t = c.loop.create_task(go(c))\n    return t", "return await go(c)"),
        ("return fetch() if c else None", "return (await fetch()) if c else None"),
    ] {
        let function = format!("def load(c):\n    {before}\n");
        let made = format!("async def load(c):\n    {after}\n");
        for body in ["load(x)", "r = load(x)\n    return r[0]"] {
            let files = [
                declares("a.py", &function, &made, ""),
                user("b.py", IMPORT, &caller(body)),
            ];
            assert_silent(before, &files);
        }

        let indent = |body: &str| body.replace("\n    ", "\n        ").replace("c.", "self.");
        let text = |a: &str, body: &str, added: &str| {
            format!(
                "class S:\n    {a}def load(self, c):\n        {}\n\n    \
                 def pad(self):\n        one()\n        two()\n        three()\n{added}",
                indent(body)
            )
        };
        let f = file(
            "a.py",
            &text("", before, ""),
            &text("async ", after, ""),
            &text("", before, &last("return self.load(3)[0]")),
        );
        assert_silent(before, &[f]);
    }

    let load = "def load(self, x) -> Awaitable[int]:\n        return x\n";
    let added = last("return self.load(3)[0]");
    let f = class_with("class S:", load, "", &added, "");
    assert_silent("annotated method", &[f]);
}

#[test]
fn a_method_that_returned_a_plain_value_is_reported() {
    let added = last("return self.load(3)[0]");
    let text = |a: &str, w: &str, added: &str| {
        format!(
            "class S:\n    {a}def get(self):\n        return [1]\n\n    \
             {a}def load(self, x):\n        return {w}self.get()\n\n    \
             def pad(self):\n        one()\n        two()\n        three()\n{added}"
        )
    };
    let f = file(
        "a.py",
        &text("", "", ""),
        &text("async ", "await ", ""),
        &text("", "", &added),
    );
    assert_method_broken("made async too", &[f]);

    let fetch = "    def fetch(self):\n        return [1]\n\n";
    for (what, kept) in [("inlined", fetch), ("inlined and deleted", "")] {
        let f = file(
            "a.py",
            &fetching(fetch, "", "return self.fetch()", ""),
            &fetching(kept, "async ", "return [1]", ""),
            &fetching(fetch, "", "return self.fetch()", &added),
        );
        assert_method_broken(what, &[f]);
    }
}

/// `class S` that starts with the method `fetch`, and has a `load` with the
/// statement `body` and then `added`.
fn fetching(fetch: &str, a: &str, body: &str, added: &str) -> String {
    format!(
        "class S:\n{fetch}    {a}def load(self, x):\n        {body}\n\n    \
         def pad(self):\n        one()\n        two()\n        three()\n{added}"
    )
}

#[test]
fn a_function_that_returned_an_existing_coroutine_is_silent() {
    const FETCH: &str = "async def fetch():\n    return [1]\n\n\n";
    const GET: &str = "def get():\n    return fetch()\n\n\n";
    const INLINED: &str = "return [1]";
    const WAITS: &str = "return await asyncio.wait_for(fetch(), 5)";
    let same = |head: &str| (head.to_string(), head.to_string());
    let with_get = same(&format!("{FETCH}{GET}"));
    let get_made_async = (
        with_get.0.clone(),
        format!("{FETCH}async def get():\n    return [1]\n\n\n"),
    );
    let decorated = same(&format!("@retry\n{FETCH}"));
    let imported = same("from c import fetch\n\n\n");
    let nested = "async def go():\n        return [1]\n    return go()";
    let through = "r = fetch()\n    return r";
    // What is above `load` before and after, then its body before and after.
    for ((above, above_after), before, after) in [
        (same(FETCH), "return fetch()", WAITS),
        (same(FETCH), "return fetch()", INLINED),
        (same(FETCH), through, WAITS),
        (same(FETCH), through, INLINED),
        (with_get.clone(), "return get()", "return await asyncio.wait_for(get(), 5)"),
        (with_get.clone(), "return get()", WAITS),
        (with_get, "return get()", INLINED),
        (get_made_async, "return get()", "return await get()"),
        (decorated, "return fetch()", INLINED),
        (same(""), nested, INLINED),
        (imported, "return fetch()", INLINED),
        (
            same(""),
            "return client.get(1)",
            "return await asyncio.wait_for(client.get(1), 5)",
        ),
    ] {
        for body in ["return load()[0]", "r = load()\n    return r[0]"] {
            let mut files = vec![
                declares(
                    "a.py",
                    &format!("{above}def load():\n    {before}\n"),
                    &format!("{above_after}async def load():\n    {after}\n"),
                    "",
                ),
                user("b.py", IMPORT, &caller(body)),
            ];
            if above.contains("from c") {
                files.push(file("c.py", FETCH, FETCH, FETCH));
            }
            assert_silent(&format!("{above}{before} -> {after}: {body}"), &files);
        }
    }
}

#[test]
fn a_method_that_returned_an_existing_coroutine_is_silent() {
    let fetch = "    async def fetch(self):\n        return [1]\n\n";
    for before in ["return self.fetch()", "r = self.fetch()\n        return r"] {
        for after in ["return await asyncio.wait_for(self.fetch(), 5)", "return [1]"] {
            for body in [
                "return self.load(3)[0]",
                "r = self.load(3)\n        return r[0]",
            ] {
                let f = file(
                    "a.py",
                    &fetching(fetch, "", before, ""),
                    &fetching(fetch, "async ", after, ""),
                    &fetching(fetch, "", before, &last(body)),
                );
                assert_silent(&format!("{before} -> {after}: {body}"), &[f]);
            }
        }
    }
}

#[test]
fn a_method_or_variable_that_was_broken_before_is_silent() {
    let with = |body: &str| format!("{IMPORT}{PADS}{}", caller(body));
    let (used, passed) = (
        with("r = load()\n    return r[0]"),
        with("r = load()\n    g(r)\n    return r[0]"),
    );
    let import = format!("{IMPORT}{PADS}");
    for (what, b) in [
        ("only the async side", file("b.py", &import, &used, &import)),
        ("both sides", file("b.py", &import, &used, &used)),
        ("in base", file("b.py", &used, &used, &used)),
        (
            "in base, edited file",
            file("b.py", &used, &used, &format!("import os\n{used}")),
        ),
        ("only `g(r)` removed", file("b.py", &passed, &passed, &used)),
        (
            "now through a variable",
            file("b.py", &with("return load()[0]"), &with("return load()[0]"), &used),
        ),
        (
            "only the annotation removed",
            file(
                "b.py",
                &with("r: list = load()\n    return r[0]"),
                &with("r: list = load()\n    return r[0]"),
                &used,
            ),
        ),
    ] {
        assert_silent(what, &[home(), b]);
    }

    let class = |a: &str, added: &str| {
        format!(
            "class S:\n    {a}def load(self, x):\n        return [x]\n\n    \
             def pad(self):\n        one()\n        two()\n        three()\n{added}"
        )
    };
    let call = last("return self.load(3)[0]");
    let wrapped = call.replace("    def", "    @wrap\n    def");
    let edited = format!("{call}\n    def more(self):\n        return 1\n");
    for (what, base, making, calling) in [
        ("one side did both", "", &call[..], ""),
        ("both sides call", "", &call, &call),
        ("in base", &call, &call, &call),
        ("in base, edited file", &call, &call, &edited),
        ("only the decorator removed", &wrapped, &wrapped, &call),
    ] {
        let f = file(
            "a.py",
            &class("", base),
            &class("async ", making),
            &class("", calling),
        );
        assert_silent(what, &[f]);
    }

    // The caller moves in from a subclass in another file.
    let old = format!("from a import S\n\n\nclass T(S):\n    x = 1\n{call}");
    let new = old.replace(&call, "");
    let files = [method("return self.load(3)[0]"), file("b.py", &old, &old, &new)];
    assert_silent("moved from a subclass", &files);
}
