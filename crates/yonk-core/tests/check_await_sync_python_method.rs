//! Bead yonk-1lp83.278: one side turns the Python method `async def load` into
//! a plain one, the other adds `await k.load()` after `k = K()`. Every case
//! checks git's own merged text, with the side that drops `async` on either
//! side.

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

const IMPORT: &str = "from a import K\n";
/// The use that is reported, on lines 14 and 15 of a [`user`] with one line.
const USE: &str = "k = K()\n    return await k.load()";

/// `git merge-file -p`, which must merge cleanly.
fn git_merge(base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "yonk-await-sync-python-method-{}-{}",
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

/// The class `K` whose `load` starts with `def` and has the statement `body`.
fn class_with(def: &str, body: &str) -> String {
    format!("class K:\n    {def} load(self, x=0, d=None):\n        {body}\n")
}

/// `a.py` whose `K.load` has the statement `body`, and loses its `async`.
fn home_with(body: &str) -> File {
    let (before, after) = (class_with("async def", body), class_with("def", body));
    declares("a.py", &before, &after, "")
}

/// `a.py` with the `text`, where `async def load` becomes `def load`.
fn home_text(text: &str) -> File {
    let after = text.replace("async def load", "def load");
    assert_ne!(text, after);
    declares("a.py", text, &after, "")
}

fn home() -> File {
    home_with("return 1")
}

/// An `async` function with the statement `body`.
fn caller(body: &str) -> String {
    format!("\n\nasync def use(d, g, x):\n    {body}\n")
}

/// `a.py`, and a `b.py` that starts with `head` and gets `added`.
fn with(head: &str, added: &str) -> [File; 2] {
    [home(), user("b.py", head, added)]
}

/// `b.py` with its padding: the import, then a function with `body`.
fn importing(body: &str) -> String {
    format!("{IMPORT}{PADS}{}", caller(body))
}

/// Exactly one finding, for `K.load` in the file at `path`, in both orders.
fn assert_awaited(what: &str, files: &[File], path: &str, lines: &str) {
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
        assert_eq!(f.symbol, "load", "{what}");
        assert_eq!(f.side, Some(side), "{what}");
        assert_eq!(f.path.as_deref(), Some(path), "{what}");
        let expected = format!(
            "{x} made `K.load` a plain method, but {y} added `await` of `load()` on a `K` \
             on {lines}, where it raises"
        );
        assert_eq!(f.message, expected, "{what}");
    }
}

#[test]
fn py_await_method_is_reported_once() {
    let before = "class K:\n    async def load(self):\n        return 1\n";
    let after = "class K:\n    def load(self):\n        return 1\n";
    let b = "async def z():\n    return 0\n";
    let used = "from a import K\n\nasync def z():\n    k = K()\n    return await k.load()\n";
    let main = "import asyncio, b\nasyncio.run(b.z())\n";
    let files = [
        file("a.py", before, after, before),
        file("b.py", b, b, used),
        file("main.py", main, main, main),
    ];
    assert_awaited("py-await-method", &files, "b.py", "line 5");
}

#[test]
fn every_certain_receiver_is_reported() {
    assert_awaited("plain", &with(IMPORT, &caller(USE)), "b.py", "line 15");
    let object = home_text("class K(object):\n    async def load(self):\n        return 1\n");
    let files = [object, user("b.py", IMPORT, &caller(USE))];
    assert_awaited("object", &files, "b.py", "line 15");
    let (before, after) = (
        class_with("async def", "return 1"),
        class_with("def", "return 1"),
    );
    let same = [declares("a.py", &before, &after, &caller(USE))];
    assert_awaited("the same file", &same, "a.py", "line 17");
    let local = caller(&format!("from a import K\n    {USE}"));
    let files = with("import os\n", &local);
    assert_awaited("imported in the function", &files, "b.py", "line 16");
    for body in [
        "k = K()\n    if x:\n        r = (await k.load(1, d=2))['k']",
        "k = K(x, 1)\n    g(k)\n    g(await k.load())",
        "k = K()\n    g(k.other)\n    await (k.load())",
    ] {
        assert_awaited(body, &with(IMPORT, &caller(body)), "b.py", "line 16");
    }
    let twice = caller("k = K()\n    await k.load()\n    return await k.load()");
    assert_awaited("two uses", &with(IMPORT, &twice), "b.py", "lines 15 and 16");
    // Another function has its own `k`.
    let other = format!("{}{}", caller(USE), "\n\ndef other(k):\n    k = 1\n");
    assert_awaited("another k", &with(IMPORT, &other), "b.py", "line 15");
}

#[test]
fn one_more_use_is_reported() {
    // The side that dropped `async` broke the one in base itself.
    let base = importing(USE);
    let new = format!("{base}\n\nasync def new():\n    q = K()\n    await q.load()\n");
    let b = file("b.py", &base, &base, &new);
    assert_awaited("one more", &[home(), b], "b.py", "line 20");
}

#[test]
fn a_method_that_may_return_an_awaitable_is_silent() {
    let used = || user("b.py", IMPORT, &caller(USE));
    for body in [
        "return g()",
        "return self.other()",
        "return x",
        "return self.x",
        "return self",
        "return Thing()",
        "if x:\n            return g()\n        return 1",
        // A stub, or it may not return.
        "...",
        "raise NotImplementedError",
        // Generators, and a syntax error without `async`.
        "yield 1",
        "await g()",
    ] {
        assert_silent(body, &[home_with(body), used()]);
    }
    let thing = "class Thing:\n    def __await__(self):\n        yield\n\n\n";
    let text = format!("{thing}{}", class_with("async def", "return Thing()"));
    assert_silent("__await__", &[home_text(&text), used()]);
    let text = "class K:\n    @d\n    async def load(self):\n        return 1\n";
    assert_silent("decorated", &[home_text(text), used()]);
}

#[test]
fn a_receiver_that_may_be_something_else_is_silent() {
    for body in [
        "k = K()\n    k = g(k)\n    await k.load()",
        "k = K()\n    k = K()\n    await k.load()",
        "if x:\n        k = K()\n    else:\n        k = g()\n    await k.load()",
        "k = g()\n    await k.load()",
        "k = g(K())\n    await k.load()",
        "k = K\n    await k.load()",
        "k = K() if x else g\n    await k.load()",
        "k = K()\n    for k in d:\n        await k.load()",
        "k = K()\n    with d as k:\n        await k.load()",
        "with K() as k:\n        await k.load()",
        "k = K()\n    g(k := x)\n    await k.load()",
        "k = K()\n    def f():\n        nonlocal k\n        k = x\n    f()\n    await k.load()",
        "global k\n    k = K()\n    await k.load()",
        "await k.load()\n    k = K()",
        "k = K()\n    return [await k.load() for k in d]",
        "k = K()\n    await k.x.load()",
        "K = g()\n    k = K()\n    await k.load()",
        // Known misses.
        "k: K = K()\n    await k.load()",
        "await K().load()",
    ] {
        assert_silent(body, &with(IMPORT, &caller(body)));
    }
    for added in [
        "\n\nasync def use(k):\n    k = K()\n    await k.load()\n",
        "\n\nasync def use(k: K = K()):\n    await k.load()\n",
        "\n\nk = K()\n\n\nasync def use():\n    await k.load()\n",
    ] {
        assert_silent(added, &with(IMPORT, added));
    }
    for head in [
        "from a import K as Q, K\n",
        "from c import K\n",
        "from a import Q as K\n",
        "from a import K\nfrom c import *\n",
        "from a import K\nfrom c import K\n",
        "try:\n    from a import K\nexcept ImportError:\n    K = None\n",
        "try:\n    from a import K\nexcept ImportError:\n    pass\n",
        "from a import K\n\nK = wrap(K)\n",
        "from a import K\n\n\ndef other(K):\n    pass\n",
    ] {
        assert_silent(head, &with(head, &caller(USE)));
    }
}

#[test]
fn a_class_that_may_differ_is_silent() {
    let class = class_with("async def", "return 1");
    for text in [
        class.replace("class K:", "class K(Base):"),
        class.replace("class K:", "class K(metaclass=M):"),
        class.replace("class K:", "@d\nclass K:"),
        format!("{class}\n\nK = wrap(K)\n"),
        format!("{class}\n\nif FAST:\n    class K:\n        pass\n"),
        format!("{class}\n\nif FAST:\n    from c import K\n"),
        format!("{class}\n    def __new__(cls):\n        return g()\n"),
        format!("{class}\n    def __getattribute__(self, name):\n        return g\n"),
        format!("{class}\n    def __init__(self):\n        self.load = g\n"),
        format!("{class}\n    load = wrap(load)\n"),
        format!("{class}\n\nK.load = g\n"),
        // A subclass that overrides the method.
        format!("{class}\n\nclass J(K):\n    async def load(self):\n        return 2\n"),
    ] {
        let after = text.replacen("async def load", "def load", 1);
        let a = declares("a.py", &text, &after, "");
        assert_silent(&text, &[a, user("b.py", IMPORT, &caller(USE))]);
    }
    let sub = "\n\nclass J(K):\n    async def load(self):\n        return 2\n";
    let used = || user("b.py", IMPORT, &caller(USE));
    assert_silent("subclass", &[home(), used(), user("c.py", IMPORT, sub)]);
    let both = format!("{sub}{}", caller(USE));
    assert_silent("subclass in the calling file", &with(IMPORT, &both));
}

#[test]
fn a_method_or_class_that_may_be_replaced_is_silent() {
    for body in [
        "k = K()\n    k.load = g\n    await k.load()",
        "k = K()\n    k.__class__ = g\n    await k.load()",
        "k = K()\n    setattr(k, 'load', g)\n    await k.load()",
        "k = K()\n    k.x = AsyncMock()\n    await k.load()",
        "K = Mock()\n    k = K()\n    await k.load()",
        "monkeypatch.g(K)\n    k = K()\n    await k.load()",
    ] {
        assert_silent(body, &with(IMPORT, &caller(body)));
    }
    let used = || user("b.py", IMPORT, &caller(USE));
    for other in [
        "\n\na.K = Fake\n",
        "\n\nx.load = g\n",
        "\n\nx.__class__ = Fake\n",
        "\n\nwith patch(\"a.K\"):\n    g()\n",
        "\n\nwith mock.g(\"a.K\"):\n    g()\n",
        "\n\ndef test(mocker):\n    mocker.g(a.K)\n",
        "\n\ndef test(monkeypatch):\n    monkeypatch.g(a, 'K', Fake)\n",
        "\n\nfake = create_autospec(a.K)\n",
    ] {
        let files = [home(), used(), user("c.py", "import a\n", other)];
        assert_silent(other, &files);
    }
    let fine = [home(), used(), user("c.py", "import a\n", "\n\ng(a.K)\n")];
    assert_awaited("only read", &fine, "b.py", "line 15");
}

#[test]
fn a_file_that_cannot_be_read_may_replace_the_class() {
    for side in SIDES {
        for (text, count) in [("patch('a.K')", 0), ("patch('a.J')", 1)] {
            let broken = user("c.py", "def f(:\n", &format!("\n{text}\n"));
            let files = [home(), user("b.py", IMPORT, &caller(USE)), broken];
            assert_eq!(check_files(&files, side).len(), count, "{text}");
        }
    }
}

#[test]
fn a_use_that_is_safe_is_silent() {
    for body in [
        "k = K()\n    try:\n        await k.load()\n    except TypeError:\n        pass",
        "k = K()\n    with raises(TypeError):\n        await k.load()",
        "k = K()\n    r = k.load()\n    if isawaitable(r):\n        await k.load()",
        "k = K()\n    return k.load()",
        "k = K()\n    await g(k.load())",
        "k = K()\n    await k.load",
        "k = K()\n    async for r in k.load():\n        g(r)",
    ] {
        assert_silent(body, &with(IMPORT, &caller(body)));
    }
}

#[test]
fn a_use_that_is_not_new_in_the_merge_is_silent() {
    let (import, uses) = (format!("{IMPORT}{PADS}"), importing(USE));
    let edited = format!("import os\n{uses}");
    let moved = format!("{IMPORT}{}{PADS}", caller(USE));
    for (what, b) in [
        ("only the sync side", file("b.py", &import, &uses, &import)),
        ("both sides", file("b.py", &import, &uses, &uses)),
        ("in base", file("b.py", &uses, &uses, &uses)),
        ("in base, edited file", file("b.py", &uses, &uses, &edited)),
        ("moved", file("b.py", &uses, &uses, &moved)),
    ] {
        assert_silent(what, &[home(), b]);
    }
    let files = [
        home(),
        file("b.py", &uses, &uses, &import),
        file("c.py", "", "", &format!("{IMPORT}{}", caller(USE))),
    ];
    assert_silent("moved to another file", &files);
    let (before, after) = (
        class_with("async def", "return 1"),
        class_with("def", "return 1"),
    );
    for (what, a) in [
        ("never async", declares("a.py", &after, &after, "\n\ng()\n")),
        ("still async", declares("a.py", &before, &before, "\n\ng()\n")),
        ("made async", declares("a.py", &after, &before, "")),
        ("both dropped it", file("a.py", &before, &after, &after)),
        ("the caller dropped it", file("a.py", &before, &before, &after)),
    ] {
        assert_silent(what, &[a, user("b.py", IMPORT, &caller(USE))]);
    }
}

#[test]
fn a_broken_use_that_is_only_written_in_another_way_is_silent() {
    for before in [
        "k = K()\n    asyncio.run(k.load())",
        "k = K()\n    t = k.load()\n    return await t",
        "k = K()\n    f = k.load\n    return await f()",
        "k = K()\n    try:\n        await k.load()\n    except TypeError:\n        pass",
        // Only the receiver became certain.
        "k = g(K())\n    return await k.load()",
        "k: K = K()\n    return await k.load()",
        "return await K().load()",
    ] {
        let (old, new) = (importing(before), importing(USE));
        assert_silent(before, &[home(), file("b.py", &old, &old, &new)]);
    }
}

#[test]
fn odd_input_gives_no_panic() {
    let body = "k = K('é')\n    größe = await k.load()\n    return größe['é']";
    let [a, b] = with(IMPORT, &caller(body));
    for side in SIDES {
        let (a_ours, a_theirs, a_merged) = a.sides(side);
        let (ours, theirs, merged) = b.sides(side);
        let run = |a_merged: &str, merged: &str| {
            check_merge(&[
                FileVersions {
                    path: a.path,
                    base: &a.base,
                    ours: a_ours,
                    theirs: a_theirs,
                    merged: a_merged,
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
        assert_eq!(run(&a_merged, &merged).len(), 1);
        for cut in (0..merged.len()).filter(|&at| merged.is_char_boundary(at)) {
            run(&a_merged, &merged[..cut]);
        }
        for cut in (0..a_merged.len()).filter(|&at| a_merged.is_char_boundary(at)) {
            run(&a_merged[..cut], &merged);
        }
    }
}
