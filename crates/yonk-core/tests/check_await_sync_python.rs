//! Bead yonk-1lp83.221: one side turns a Python `async def` into a plain
//! function, the other adds an `await` of a call to it (or an `async for`, for
//! a generator). Every case checks git's own merged text, with the side that
//! drops `async` on either side.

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

const ASYNC: &str = "async def load():\n    return 1\n";
const SYNC: &str = "def load():\n    return 1\n";
const MODULE: &str = "import a\n";
const DIRECT: &str = "from a import load\n";
const ALIAS: &str = "from a import load as l\n";

/// `git merge-file -p`, which must merge cleanly.
fn git_merge(base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "yonk-await-sync-python-{}-{}",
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

/// One file: base, the side that makes the function sync, the calling side.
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

impl File {
    /// ours, theirs and git's merge, with `side` the one that makes it sync.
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

/// The head of `b.py`, and how it calls `load` there, for each form.
const FORMS: [(&str, &str); 3] = [(MODULE, "a.load()"), (DIRECT, "load()"), (ALIAS, "l()")];

/// `a.py` with `load` made sync.
fn home() -> File {
    declares("a.py", ASYNC, SYNC, "")
}

/// `a.py` whose `load` has the statement `body`, and loses its `async`.
fn home_with(body: &str) -> File {
    let def = format!("def load(x=0, d=None):\n    {body}\n");
    declares("a.py", &format!("async {def}"), &def, "")
}

/// An `async` function with the statement `body`.
fn caller(body: &str) -> String {
    format!("\n\nasync def use(d, g, x):\n    {body}\n")
}

/// `a.py`, and a `b.py` that starts with `head` and gets `added`.
fn with(head: &str, added: &str) -> [File; 2] {
    [home(), user("b.py", head, added)]
}

/// `b.py` with its padding: `head`, then `tail`.
fn padded(head: &str, tail: &str) -> String {
    format!("{head}{PADS}{tail}")
}

/// Exactly one finding in the file at `path`, in both orders. `made` and
/// `added` say what the sides did.
fn assert_message(what: &str, files: &[File], path: &str, name: &str, made: &str, added: &str) {
    for side in SIDES {
        let (x, y) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let found = check_files(files, side);
        assert_eq!(found.len(), 1, "{what} ({side:?}): {found:?}");
        let f = &found[0];
        // Any kind but `BothEdited` makes `yonk check` exit 2.
        assert_eq!(f.kind, FindingKind::ArityMismatch, "{what}");
        assert_eq!(f.symbol, name, "{what}");
        assert_eq!(f.side, Some(side), "{what}");
        assert_eq!(f.path.as_deref(), Some(path), "{what}");
        let expected = format!("{x} made {made}, but {y} added {added}, where it raises");
        assert_eq!(f.message, expected, "{what}");
    }
}

fn assert_awaited(what: &str, files: &[File], path: &str, lines: &str) {
    let added = format!("`await load()` on {lines}");
    assert_message(what, files, path, "load", "`load` a plain function", &added);
}

/// `a.py` with the generator `before`, and a new `body` in `b.py`.
fn iterated(before: &str, after: &str, body: &str) -> [File; 2] {
    [
        declares("a.py", before, after, ""),
        user("b.py", "import a\nfrom a import rows\n", &caller(body)),
    ]
}

const ROWS: &str = "async def rows():\n    yield 1\n";
const ROWS_SYNC: &str = "def rows():\n    yield 1\n";

#[test]
fn the_smallest_case_is_reported_once() {
    let base = "import asyncio\nimport a\n";
    let new = "import asyncio\nimport a\n\n\nasync def u():\n    return await a.load()\n\n\n\
        asyncio.run(u())\n";
    let files = [file("a.py", ASYNC, SYNC, ASYNC), file("b.py", base, base, new)];
    assert_awaited("py-await-sync", &files, "b.py", "line 6");
}

#[test]
fn every_way_to_name_the_function_is_reported() {
    for (head, call) in FORMS.into_iter().chain([
        ("import a as m\n", "m.load()"),
        ("import os, a\n", "a.load()"),
        ("from a import other, load\n", "load(1, k=2)"),
    ]) {
        for body in [
            format!("return await {call}"),
            format!("await {call}"),
            format!("return await ({call})"),
            format!("r = (await {call})['k']"),
            format!("g(await {call})"),
            format!("return [await {call} for i in d]"),
        ] {
            let files = with(head, &caller(&body));
            assert_awaited(&format!("{head}{body}"), &files, "b.py", "line 14");
        }
    }
    let same = [declares("a.py", ASYNC, SYNC, &caller("return await load()"))];
    assert_awaited("the same file", &same, "a.py", "line 15");
    let local = caller("from a import load\n    return await load()");
    let files = with("import os\n", &local);
    assert_awaited("imported in the function", &files, "b.py", "line 15");
    let files = [
        declares("pkg/a.py", ASYNC, SYNC, ""),
        user("pkg/b.py", "from .a import load\n", &caller("await load()")),
    ];
    assert_awaited("a relative import", &files, "pkg/b.py", "line 14");
}

#[test]
fn every_plain_result_is_reported() {
    for body in [
        "return 1",
        "return -1.5",
        "return 'a'",
        "return f'{x}'",
        "return 'a' 'b'",
        "return None",
        "return True",
        "return (1)",
        "return x == 1",
        "return x is not None",
        "return x in d",
        "return []",
        "return [x]",
        "return (x, 1)",
        "return x, 1",
        "return {'k': x}",
        "return {x}",
        "return [i for i in d]",
        "return {i for i in d}",
        "return {i: 1 for i in d}",
        "return",
        "pass",
        "d.append(x)",
        "if x:\n        return 1\n    return 2",
        "if not x:\n        raise ValueError(x)",
        "\"\"\"Doc.\"\"\"\n    d.append(x)",
        // What a function inside returns is not returned here.
        "def f():\n        return g()\n    d.append(f)",
        "d.sort(key=lambda i: g(i))",
        // Nor is its `await` or `yield` one of this function.
        "async def f():\n        await g()\n    d.append(f)",
        "def f():\n        yield 1\n    d.append(f)",
    ] {
        let files = [home_with(body), user("b.py", MODULE, &caller("await a.load()"))];
        assert_awaited(body, &files, "b.py", "line 14");
    }
}

#[test]
fn uses_of_a_file_are_one_finding() {
    let files = with(
        MODULE,
        &caller("await a.load()\n    await a.load()\n    g(1)\n    return await a.load()"),
    );
    assert_awaited("three", &files, "b.py", "lines 14, 15 and 17");
    // One was there before, which the side that dropped `async` broke itself.
    let old = caller("return await a.load()");
    let new = "\n\nasync def new():\n    await a.load()\n";
    let base = padded(MODULE, &old);
    let b = file("b.py", &base, &base, &format!("{base}{new}"));
    assert_awaited("one more", &[home(), b], "b.py", "line 18");
}

#[test]
fn async_for_over_a_generator_is_reported() {
    for body in [
        "async for r in a.rows():\n        g(r)",
        "async for r in (rows()):\n        g(r)",
        "return [r async for r in rows()]",
        "return {r: 1 async for r in a.rows() if r}",
    ] {
        let files = iterated(ROWS, ROWS_SYNC, body);
        let made = "the generator `rows` sync";
        let added = "`async for` over `rows()` on line 15";
        assert_message(body, &files, "b.py", "rows", made, added);
    }
}

#[test]
fn a_function_that_may_return_an_awaitable_is_silent() {
    let used = || user("b.py", MODULE, &caller("return await a.load()"));
    for body in [
        // A call, a name, an attribute.
        "return g()",
        "return d.get()",
        "return x",
        "return d.x",
        "return (x)",
        "return d['k']",
        // In one of several.
        "if x:\n        return g()\n    return 1",
        "if x:\n        return 1\n    return d.x",
        "try:\n        return x\n    finally:\n        d.close()",
        // Unclear.
        "return x if d else 1",
        "return 1 if d else 2",
        "return x or 1",
        "return x + 1",
        "return -x",
        "return lambda: 1",
    ] {
        assert_silent(body, &[home_with(body), used()]);
    }
}

#[test]
fn a_function_that_may_not_return_is_silent() {
    for body in [
        "...",
        "\"\"\"Doc.\"\"\"",
        "\"\"\"Doc.\"\"\"\n    ...",
        "raise NotImplementedError",
        "d.append(x)\n    raise ValueError(x)",
        "while True:\n        g()",
        "sys.exit(1)",
        "pytest.fail('no')",
        "if x:\n        raise A\n    else:\n        raise B",
        "with d:\n        raise A",
        "try:\n        g()\n    except E:\n        raise A",
        "match x:\n        case 1:\n            raise A\n        case _:\n            raise B",
    ] {
        let files = [home_with(body), user("b.py", MODULE, &caller("await a.load()"))];
        assert_silent(body, &files);
    }
    for returns in ["NoReturn", "typing.Never"] {
        let def = format!("def load() -> {returns}:\n    stop()\n");
        let files = [
            declares("a.py", &format!("async {def}"), &def, ""),
            user("b.py", MODULE, &caller("await a.load()")),
        ];
        assert_silent(returns, &files);
    }
}

#[test]
fn a_decorated_function_is_silent() {
    let used = || user("b.py", MODULE, &caller("return await a.load()"));
    for (before, after) in [
        (format!("@d\n{ASYNC}"), format!("@d\n{SYNC}")),
        (ASYNC.to_string(), format!("@awaitable\n{SYNC}")),
        (format!("@d\n{ASYNC}"), SYNC.to_string()),
        (format!("@d.e(1)\n{ASYNC}"), format!("@d.e(1)\n{SYNC}")),
    ] {
        assert_silent(&after, &[declares("a.py", &before, &after, ""), used()]);
    }
}

#[test]
fn a_generator_is_silent_unless_the_use_is_async_for() {
    for body in [
        "await a.rows()",
        "return await rows()",
        "for r in rows():\n        g(r)",
        "return [r for r in rows()]",
        "g(rows())",
        "async for r in g(rows()):\n        g(r)",
    ] {
        assert_silent(body, &iterated(ROWS, ROWS_SYNC, body));
    }
    let list = "def rows():\n    return [1]\n";
    let plain = "async def rows():\n    return [1]\n";
    for body in ["async for r in rows():\n        g(r)", "await rows()"] {
        assert_silent("no generator any more", &iterated(ROWS, list, body));
        assert_silent("a generator now", &iterated(plain, ROWS_SYNC, body));
    }
    let used = "async for r in rows():\n        g(r)";
    assert_silent("never one", &iterated(plain, list, used));
}

#[test]
fn a_function_that_is_a_syntax_error_without_async_is_silent() {
    for body in [
        "await g()",
        "async with d:\n        pass",
        "async for i in d:\n        pass",
        "return [await i for i in d]",
    ] {
        let files = [home_with(body), user("b.py", MODULE, &caller("await a.load()"))];
        assert_silent(body, &files);
    }
}

#[test]
fn a_use_outside_an_async_function_is_silent() {
    for (head, call) in FORMS {
        for added in [
            format!("\n\ndef use():\n    return await {call}\n"),
            format!("\n\nasync def use():\n    return lambda: await {call}\n"),
            format!("\n\nasync def use():\n    class K:\n        r = await {call}\n"),
            format!("\n\nasync def use(r=await {call}):\n    pass\n"),
            format!("\n\nawait {call}\n"),
        ] {
            assert_silent(&added, &with(head, &added));
        }
    }
}

#[test]
fn a_result_that_is_not_awaited_there_is_silent() {
    for (head, call) in FORMS {
        for body in [
            format!("return {call}"),
            format!("asyncio.run({call})"),
            format!("await g({call})"),
            format!("await {call}.x"),
            format!("await {call}[0]"),
            format!("t = {call}\n    return await t"),
        ] {
            assert_silent(&body, &with(head, &caller(&body)));
        }
    }
}

#[test]
fn a_use_that_may_expect_it_is_silent() {
    for (head, call) in FORMS {
        for body in [
            format!("try:\n        await {call}\n    except TypeError:\n        pass"),
            format!("try:\n        await {call}\n    except (E, AttributeError):\n        pass"),
            format!("with raises(TypeError):\n        await {call}"),
            format!("if inspect.isawaitable(g):\n        await {call}"),
            format!("if iscoroutinefunction(g):\n        await {call}"),
        ] {
            assert_silent(&body, &with(head, &caller(&body)));
        }
        let elsewhere = format!(
            "try:\n        g()\n    except TypeError:\n        pass\n    await {call}"
        );
        let files = with(head, &caller(&elsewhere));
        assert_awaited("another try", &files, "b.py", "line 18");
    }
}

#[test]
fn a_name_that_may_mean_something_else_is_silent() {
    for (name, (head, call)) in ["a", "load", "l"].into_iter().zip(FORMS) {
        let used = caller(&format!("return await {call}"));
        for again in [
            format!("\n\n{name} = fake\n"),
            format!("\n\ndef other({name}):\n    pass\n"),
            format!("\n\ndef other():\n    global {name}\n    {name} = 1\n"),
            format!("\n\nfor {name} in d:\n    pass\n"),
            format!("\n\nwith d as {name}:\n    pass\n"),
            format!("\n\nclass {name}:\n    pass\n"),
            format!("\n\nfrom c import {name}\n"),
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
        for again in [
            "\n\nload = wrap(load)\n",
            "\n\nif FAST:\n    load = fast\n",
            "\n\nfrom c import *\n",
            "\n\nglobals()['load'] = fast\n",
        ] {
            let a = declares("a.py", &format!("{ASYNC}{again}"), &format!("{SYNC}{again}"), "");
            assert_silent(again, &[a, user("b.py", head, &used)]);
        }
        for other in ["import a\n\na.load = fake\n", "patch('a.load', fake)\n"] {
            let files = [home(), user("b.py", head, &used), user("c.py", "import os\n", other)];
            assert_silent(other, &files);
        }
        let other = user("a/__init__.py", "import os\n", "");
        assert_silent("two modules", &[home(), other, user("b.py", head, &used)]);
        let guarded = format!("try:\n    {head}except ImportError:\n    pass\n");
        assert_silent("import in a try", &with(&guarded, &used));
    }
    for (head, call) in [
        ("import c\n", "c.load()"),
        ("from c import load\n", "load()"),
        (MODULE, "x.load()"),
        (MODULE, "a.b.load()"),
    ] {
        let files = with(head, &caller(&format!("return await {call}")));
        assert_silent(call, &files);
    }
    let twice = |def: &str| format!("if FAST:\n    {}\n{def}", def.replace('\n', "\n    "));
    let a = declares("a.py", &twice(ASYNC), &twice(SYNC), "");
    let files = [a, user("b.py", MODULE, &caller("await a.load()"))];
    assert_silent("defined twice", &files);
}

#[test]
fn a_file_that_cannot_be_read_may_replace_the_function() {
    let used = || user("b.py", MODULE, &caller("await a.load()"));
    // Syntax errors: only the text can be searched.
    let broken = |text: &str| user("c.py", "def f(:\n", text);
    for side in SIDES {
        let files = [home(), used(), broken("\npatch('a.load', fake)\n")];
        let found = check_files(&files, side);
        assert!(found.is_empty(), "{found:?}");
        let files = [home(), used(), broken("\npatch('a.other', fake)\n")];
        assert_eq!(check_files(&files, side).len(), 1);
    }
}

#[test]
fn a_method_on_a_new_instance_is_reported() {
    let class = |def: &str| format!("class K:\n    {def}(self):\n        return 1\n");
    let a = declares("a.py", &class("async def load"), &class("def load"), "");
    let used = caller("k = K()\n    return await k.load()");
    let files = [a, user("b.py", "from a import K\n", &used)];
    let made = "`K.load` a plain method";
    let added = "`await` of `load()` on a `K` on line 15";
    assert_message("a method", &files, "b.py", "load", made, added);
}

#[test]
fn a_use_that_is_not_new_in_the_merge_is_silent() {
    for (head, call) in FORMS {
        let used = caller(&format!("return await {call}"));
        let (import, uses) = (padded(head, ""), padded(head, &used));
        let edited = format!("import os\n{uses}");
        for (what, b) in [
            ("only the sync side", file("b.py", &import, &uses, &import)),
            ("both sides", file("b.py", &import, &uses, &uses)),
            ("in base", file("b.py", &uses, &uses, &uses)),
            ("in base, edited file", file("b.py", &uses, &uses, &edited)),
        ] {
            assert_silent(what, &[home(), b]);
        }
        let moved = format!("{head}{used}{PADS}");
        assert_silent("moved", &[home(), file("b.py", &uses, &uses, &moved)]);
        let files = [
            home(),
            file("b.py", &uses, &uses, &import),
            file("c.py", "", "", &format!("{head}{used}")),
        ];
        assert_silent("moved to another file", &files);
        for (what, a) in [
            ("never async", declares("a.py", SYNC, SYNC, "\n\nother()\n")),
            ("still async", declares("a.py", ASYNC, ASYNC, "\n\nother()\n")),
            ("made async", declares("a.py", SYNC, ASYNC, "")),
            (
                "both sides dropped it",
                file("a.py", ASYNC, SYNC, SYNC),
            ),
            (
                "the calling side dropped it",
                file("a.py", ASYNC, ASYNC, SYNC),
            ),
        ] {
            assert_silent(what, &[a, user("b.py", head, &used)]);
        }
    }
}

#[test]
fn a_broken_use_that_is_only_written_in_another_way_is_silent() {
    for (head, call) in FORMS {
        for (before, after) in [
            ("asyncio.run(CALL)", "await CALL"),
            ("t = CALL\n    return await t", "return await CALL"),
            (
                "try:\n        await CALL\n    except TypeError:\n        pass",
                "await CALL",
            ),
        ] {
            let text = |body: &str| padded(head, &caller(&body.replace("CALL", call)));
            let (old, new) = (text(before), text(after));
            assert_silent(before, &[home(), file("b.py", &old, &old, &new)]);
        }
    }
    let both = "import a\nfrom a import load\n";
    let text = |body: &str| padded(both, &caller(body));
    let (old, new) = (text("await load()"), text("await a.load()"));
    assert_silent("by another name", &[home(), file("b.py", &old, &old, &new)]);
}

#[test]
fn odd_input_gives_no_panic() {
    let [a, b] = with(MODULE, &caller("größe = await a.load()\n    return größe['é']"));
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
    }
}
