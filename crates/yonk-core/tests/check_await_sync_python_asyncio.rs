//! Bead yonk-1lp83.398: one side turns a Python `async def` into a plain
//! function, the other gives a call of it to `asyncio.run`,
//! `asyncio.create_task` or `asyncio.gather`, which need an awaitable. Every
//! case checks git's own merged text, with the side that drops `async` on
//! either side.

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
/// The head of `b.py`.
const HEAD: &str = "import asyncio\nimport a\nfrom a import load\n";
/// `git merge-file -p`, which must merge cleanly.
fn git_merge(base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "yonk-await-sync-asyncio-{}-{}",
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

/// `a.py` with `load` made sync.
fn home() -> File {
    declares("a.py", ASYNC, SYNC, "")
}

/// `a.py` whose `load` has the statement `body`, and loses its `async`.
fn home_with(body: &str) -> File {
    let def = format!("def load(x=0, d=None):\n    {body}\n");
    declares("a.py", &format!("async {def}"), &def, "")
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

/// `b.py` with `head`, to which the calling side adds `added`, and `a.py`.
fn with(head: &str, added: &str) -> [File; 2] {
    [home(), user("b.py", head, added)]
}

/// A plain function with the statement `body`.
fn plain(body: &str) -> String {
    format!("\n\ndef use(d, g, x):\n    {body}\n")
}

/// An `async` function with the statement `body`.
fn coroutine(body: &str) -> String {
    format!("\n\nasync def use(d, g, x):\n    {body}\n")
}

/// The line of the first `needle` in the merge of `file`, from 1.
fn line_of(file: &File, needle: &str) -> usize {
    let merged = file.sides(MergeSide::Ours).2;
    let at = merged.lines().position(|line| line.contains(needle));
    at.unwrap_or_else(|| panic!("no {needle} in:\n{merged}")) + 1
}

/// One finding in `b.py`: the call of `load` that has `needle` on its line is
/// given to `form`.
fn assert_given(what: &str, files: &[File; 2], form: &str, needle: &str) {
    let line = line_of(&files[1], needle);
    let added = format!("`{form}(load())` on line {line}");
    let made = "`load` a plain function";
    assert_message(what, files, "b.py", "load", made, &added);
}

const RUN: &str = "return asyncio.run(load())";
const TASK: &str = "return await asyncio.create_task(load())";
const GATHER: &str = "return await asyncio.gather(load(), g())";

/// Each form, where it works.
fn uses() -> [String; 3] {
    [plain(RUN), coroutine(TASK), coroutine(GATHER)]
}

#[test]
fn the_smallest_cases_are_reported_once() {
    let before = "import asyncio\nfrom a import load\n\n\ndef g():\n    return 1\n\n\ng()\n";
    for (form, body, line) in [
        ("run", "return asyncio.run(load())", 6),
        (
            "create_task",
            "async def m():\n        await asyncio.create_task(load())\n    asyncio.run(m())",
            7,
        ),
        (
            "gather",
            "async def m():\n        await asyncio.gather(load(), load())\n    asyncio.run(m())",
            7,
        ),
    ] {
        let new = before.replace("return 1", body);
        let files = [
            file("a.py", ASYNC, SYNC, ASYNC),
            file("u.py", before, before, &new),
        ];
        let added = format!("`asyncio.{form}(load())` on line {line}");
        let made = "`load` a plain function";
        assert_message(form, &files, "u.py", "load", made, &added);
    }
}

#[test]
fn every_way_to_give_the_call_is_reported() {
    for (form, added) in [
        ("asyncio.run", plain("asyncio.run(a.load())")),
        ("asyncio.run", plain("asyncio.run((load()))")),
        ("asyncio.run", plain("g(asyncio.run(load(), debug=True))")),
        ("asyncio.run", plain("asyncio.run(load(),  # why\n    )")),
        ("asyncio.run", "\n\nasyncio.run(load())\n".to_string()),
        (
            "asyncio.run",
            "\n\nif __name__ == '__main__':\n    asyncio.run(load())\n".to_string(),
        ),
        ("asyncio.create_task", coroutine("asyncio.create_task(a.load())")),
        ("asyncio.create_task", coroutine("t = asyncio.create_task(load(), name='t')")),
        ("asyncio.create_task", plain("return asyncio.create_task(load())")),
        ("asyncio.gather", coroutine("await asyncio.gather(g(), load())")),
        ("asyncio.gather", coroutine("await asyncio.gather(*x, load(), return_exceptions=True)")),
        ("asyncio.gather", plain("return asyncio.gather(load())")),
    ] {
        assert_given(&added, &with(HEAD, &added), form, "load()");
    }
    for (head, call) in [
        ("import asyncio\nimport a as m\n", "m.load()"),
        ("import asyncio, a\n", "a.load()"),
        ("import asyncio\nfrom a import load as l\n", "l()"),
        ("import asyncio\nfrom a import load\n", "load()"),
    ] {
        for (form, body) in [("run", RUN), ("create_task", TASK), ("gather", GATHER)] {
            let body = body.replace("load()", call);
            let added = if form == "run" { plain(&body) } else { coroutine(&body) };
            assert_given(&added, &with(head, &added), &format!("asyncio.{form}"), call);
        }
    }
}

#[test]
fn a_method_is_reported() {
    let class = |def: &str| format!("class K:\n    {def}(self):\n        return 1\n");
    let (before, after) = (class("async def load"), class("def load"));
    let made = "`K.load` a plain method";
    let files = [
        declares("a.py", &before, &after, ""),
        user(
            "b.py",
            "import asyncio\nfrom a import K\n",
            &plain("k = K()\n    return asyncio.run(k.load())"),
        ),
    ];
    let line = line_of(&files[1], "k.load()");
    let added = format!("`asyncio.run` of `load()` on a `K` on line {line}");
    assert_message("an instance", &files, "b.py", "load", made, &added);

    let head = "import asyncio\n\n\n";
    let (before, after) = (format!("{head}{before}"), format!("{head}{after}"));
    let main = "\n    def pad(self):\n        one()\n        two()\n        three()\n";
    let new = "\n    def main(self):\n        asyncio.run(self.load())\n";
    let files = [file(
        "a.py",
        &format!("{before}{main}"),
        &format!("{after}{main}"),
        &format!("{before}{main}{new}"),
    )];
    let line = line_of(&files[0], "self.load()");
    let added = format!("`asyncio.run` of `load()` on a `K` on line {line}");
    assert_message("self", &files, "a.py", "load", made, &added);
}

#[test]
fn uses_of_a_file_are_one_finding() {
    let body = "await load()\n    await asyncio.gather(load(), load())\n    await load()";
    let files = with(HEAD, &coroutine(body));
    let line = line_of(&files[1], "await load()");
    let added = format!(
        "`await load()` and `asyncio.gather(load())` on lines {line}, {} and {}",
        line + 1,
        line + 2
    );
    let made = "`load` a plain function";
    assert_message("two forms", &files, "b.py", "load", made, &added);
}

#[test]
fn an_await_is_reported_whatever_asyncio_means() {
    for (head, body) in [
        ("from a import load\n", "await load()"),
        (
            HEAD,
            "try:\n        await load()\n    except ValueError:\n        pass",
        ),
        (
            "import fake as asyncio\nfrom a import load\n",
            "asyncio.create_task(load())\n    await load()",
        ),
    ] {
        let files = with(head, &coroutine(body));
        let line = line_of(&files[1], "await load()");
        let added = format!("`await load()` on line {line}");
        let made = "`load` a plain function";
        assert_message(body, &files, "b.py", "load", made, &added);
    }
}

#[test]
fn asyncio_that_may_not_be_the_module_is_silent() {
    for used in uses() {
        for head in [
            "import os\n",
            "import x as asyncio\n",
            "from x import asyncio\n",
            "import asyncio.tasks\n",
            "try:\n    import asyncio\nexcept ImportError:\n    pass\n",
            "if FAST:\n    import asyncio\n",
            "import asyncio\nimport fast as asyncio\n",
            "import asyncio\nasyncio = fake\n",
            "import asyncio\n\n\ndef other(asyncio):\n    pass\n",
            "import asyncio\n\n\ndef other():\n    global asyncio\n    asyncio = 1\n",
            "import asyncio\nfrom c import *\n",
            "import asyncio\nasyncio.run = asyncio.create_task = asyncio.gather = fake\n",
            "import asyncio\n(asyncio.run, x) = fake\n",
            "import asyncio\npatch('asyncio.run')\n",
            "import asyncio\nsetattr(asyncio, 'run', fake)\n",
        ] {
            let what = format!("{head}{used}");
            let head = format!("from a import load\n{head}");
            assert_silent(&what, &with(&head, &used));
        }
        for (path, text) in [
            ("asyncio.py", "x = 1\n"),
            ("src/asyncio/__init__.py", "x = 1\n"),
            ("c.py", "patch('asyncio.run')\n"),
            ("c.py", "import asyncio\nasyncio.run = fake\n"),
        ] {
            let [a, b] = with(HEAD, &used);
            assert_silent(text, &[a, b, user(path, "import os\n", text)]);
        }
        // A file that can't be read, which only the text can tell about.
        for (text, count) in [("patch('asyncio.run')\n", 0), ("patch('os.run')\n", 1)] {
            let [a, b] = with(HEAD, &used);
            let files = [a, b, user("c.py", "def f(:\n", text)];
            for side in SIDES {
                let found = check_files(&files, side);
                assert_eq!(found.len(), count, "{text}: {found:?}");
            }
        }
    }
    let local = plain("import asyncio\n    asyncio.run(load())");
    assert_silent("in the function", &with("from a import load\n", &local));
}

#[test]
fn a_function_that_may_give_an_awaitable_is_silent() {
    for used in uses() {
        for body in [
            "return g()",
            "return x",
            "if x:\n        return g()\n    return 1",
            "...",
            "raise NotImplementedError",
        ] {
            assert_silent(body, &[home_with(body), user("b.py", HEAD, &used)]);
        }
    }
}

#[test]
fn a_use_that_may_expect_it_is_silent() {
    let run = "asyncio.run(load())";
    for (def, call) in [
        (plain as fn(&str) -> String, run),
        (coroutine, "await asyncio.create_task(load())"),
        (coroutine, "await asyncio.gather(load())"),
    ] {
        for body in [
            format!("try:\n        {call}\n    except TypeError:\n        pass"),
            format!("with raises(TypeError):\n        {call}"),
            format!("if asyncio.iscoroutine(g):\n        {call}"),
        ] {
            assert_silent(&body, &with(HEAD, &def(&body)));
        }
        // Only `run` raises this one.
        let body = format!("try:\n        {call}\n    except ValueError:\n        pass");
        let files = with(HEAD, &def(&body));
        if call == run {
            assert_silent(&body, &files);
        } else {
            for side in SIDES {
                assert_eq!(check_files(&files, side).len(), 1, "{body}");
            }
        }
    }
    let body = format!("with raises(ValueError):\n        {run}");
    assert_silent(&body, &with(HEAD, &plain(&body)));
}

#[test]
fn a_use_that_is_not_new_in_the_merge_is_silent() {
    for used in uses() {
        let import = format!("{HEAD}{PADS}");
        let old = format!("{import}{used}");
        for (what, b) in [
            ("only the sync side", file("b.py", &import, &old, &import)),
            ("both sides", file("b.py", &import, &old, &old)),
            ("in base", file("b.py", &old, &old, &old)),
            (
                "in base, edited file",
                file("b.py", &old, &old, &format!("import os\n{old}")),
            ),
            (
                "moved",
                file("b.py", &old, &old, &format!("{HEAD}{used}{PADS}")),
            ),
        ] {
            assert_silent(what, &[home(), b]);
        }
        let files = [
            home(),
            file("b.py", &old, &old, &import),
            file("c.py", "", "", &format!("{HEAD}{used}")),
        ];
        assert_silent("moved to another file", &files);
        let kept = declares("a.py", ASYNC, ASYNC, "\n\nother()\n");
        assert_silent("still async", &[kept, user("b.py", HEAD, &used)]);
    }
}

#[test]
fn a_broken_use_that_is_only_written_in_another_way_is_silent() {
    let wait = coroutine("await load()");
    let later = plain("t = load()\n    return t");
    for (before, after) in [
        (&later, &plain(RUN)),
        (&plain(RUN), &later),
        (&wait, &plain(RUN)),
        (&plain(RUN), &wait),
        (&wait, &coroutine(TASK)),
        (&coroutine(GATHER), &wait),
    ] {
        let text = |added: &str| format!("{HEAD}{PADS}{added}");
        let (old, new) = (text(before), text(after));
        let what = format!("{before}{after}");
        assert_silent(&what, &[home(), file("b.py", &old, &old, &new)]);
    }
}

#[test]
fn a_use_that_never_worked_there_is_silent() {
    for added in [
        coroutine("asyncio.run(load())"),
        "\n\nasyncio.create_task(load())\n".to_string(),
        "\n\nasyncio.gather(load())\n".to_string(),
        plain("asyncio.run(x, load())"),
        plain("asyncio.run(load(), x)"),
        coroutine("asyncio.create_task(load(), *x)"),
        // Unclear when, or whether, these run.
        plain("return lambda: asyncio.run(load())"),
        "\n\nclass C:\n    x = asyncio.run(load())\n".to_string(),
        "\n\ndef use(x=asyncio.run(load())):\n    pass\n".to_string(),
    ] {
        assert_silent(&added, &with(HEAD, &added));
    }
    let rows = |def: &str| format!("{def} load():\n    yield 1\n");
    let a = declares("a.py", &rows("async def"), &rows("def"), "");
    assert_silent("a generator", &[a, user("b.py", HEAD, &plain(RUN))]);
}

#[test]
fn a_call_given_to_something_else_is_silent() {
    for body in [
        "asyncio.sleep(load())",
        "g.run(load())",
        "g.asyncio.run(load())",
        "run(load())",
        "asyncio.run(g(load()))",
        "asyncio.run(load().x)",
        "asyncio.run(load)",
        "asyncio.run(main=load())",
        "asyncio.gather(*[load()])",
        "asyncio.gather(*(load() for i in d))",
        // So that the texts alone don't settle it.
        "asyncio.run(g())\n    asyncio.sleep(load())",
    ] {
        assert_silent(body, &with(HEAD, &plain(body)));
    }
}

#[test]
fn odd_input_gives_no_panic() {
    let body = "größe = asyncio.run(a.load())\n    return größe['é']";
    let [a, b] = with("import asyncio\nimport a\n", &plain(body));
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
