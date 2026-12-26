//! Bead yonk-1lp83.338: one side turns the Python method `async def load` into
//! a plain one, the other adds `await self.load()` in another method of the
//! class. Every case checks git's own merged text, with the side that drops
//! `async` on either side.

use std::fs;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::parse::parse_entities;
use yonk_core::Language;

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// Methods after `load`, which keep the two sides' hunks apart.
const PADS: &str = "
    def one(self):
        return 1

    def two(self):
        return 2

    def last(self):
        return 3
";

const LOAD: &str = "    async def load(self):\n        return 1\n";
/// The body of the new method that is reported, on line 15 of a [`home`].
const USE: &str = "return await self.load()";

/// `git merge-file -p`, which must merge cleanly.
fn git_merge(base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "yonk-await-sync-python-self-{}-{}",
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

/// `a.py` with the class `head` and its `load`, which loses its `async` on one
/// side. The other adds `added` at the end of the class; `rest` follows it.
fn class_file(head: &str, load: &str, added: &str, rest: &str) -> File {
    let sync = load.replacen("async def load", "def load", 1);
    assert_ne!(load, sync);
    let text = |load: &str, added: &str| format!("{head}\n{load}{PADS}{added}{rest}");
    file(
        "a.py",
        &text(load, ""),
        &text(&sync, ""),
        &text(load, added),
    )
}

/// The class `K` that gets `added`.
fn home(added: &str) -> File {
    class_file("class K:", LOAD, added, "")
}

/// The new method, with the statement `body`.
fn total(body: &str) -> String {
    format!("\n    async def total(self, d=None):\n        {body}\n")
}

/// The same file in every version.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

/// A file that only the calling side adds.
fn added(path: &'static str, text: &str) -> File {
    file(path, "", "", text)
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
fn py_await_self_is_reported_once() {
    let base = "import asyncio


class K:
    async def load(self):
        return 1

    def one(self):
        return 1

    def two(self):
        return 2

    def last(self):
        return 3


k = K()
";
    let making = base.replace("async def load", "def load");
    let calling = "import asyncio


class K:
    async def load(self):
        return 1

    def one(self):
        return 1

    def two(self):
        return 2

    def last(self):
        return 3

    async def total(self):
        return await self.load()


k = K()
asyncio.run(k.total())
";
    let files = [file("main.py", base, &making, calling)];
    assert_awaited("py-await-self", &files, "main.py", "line 18");
}

#[test]
fn every_certain_use_is_reported() {
    // No `K(` anywhere in the file.
    assert_awaited("plain", &[home(&total(USE))], "a.py", "line 15");
    let object = class_file("class K(object):", LOAD, &total(USE), "");
    assert_awaited("object", &[object], "a.py", "line 15");
    assert_awaited(
        "subscript",
        &[home(&total("return (await self.load())['k']"))],
        "a.py",
        "line 15",
    );
    for body in [
        "self.x = 1\n        await self.load()",
        "g(self)\n        r = await (self.load())",
        "for x in self:\n            await self.load()",
    ] {
        assert_awaited(body, &[home(&total(body))], "a.py", "line 16");
    }
    let twice = total("await self.load()\n        return await self.load()");
    assert_awaited("two uses", &[home(&twice)], "a.py", "lines 15 and 16");
    // Another method has its own `self`.
    let other = format!(
        "{}\n    def other(self):\n        self = g()\n",
        total(USE)
    );
    assert_awaited("another self", &[home(&other)], "a.py", "line 15");
}

#[test]
fn a_subclass_without_the_method_is_no_doubt() {
    for rest in [
        "\n\nclass J(K):\n    pass\n",
        "\n\nclass J(K, metaclass=M):\n    x = 1\n",
        "\n\nclass P(namedtuple('P', 'x')):\n    pass\n",
    ] {
        let a = class_file("class K:", LOAD, &total(USE), rest);
        assert_awaited(rest, &[a], "a.py", "line 15");
    }
    let sub = same("b.py", "from a import K\n\n\nclass J(K):\n    pass\n");
    assert_awaited("other file", &[home(&total(USE)), sub], "a.py", "line 15");
    // Two bases, but nothing to do with `K`.
    let far = added("b.py", "class J(A, B):\n    pass\n");
    assert_awaited("far", &[home(&total(USE)), far], "a.py", "line 15");
}

#[test]
fn one_more_use_is_reported() {
    // The side that dropped `async` broke the one in base itself.
    let load = format!("{LOAD}\n    async def old(self):\n        await self.load()\n");
    let a = class_file("class K:", &load, &total(USE), "");
    assert_awaited("one more", &[a], "a.py", "line 18");
}

#[test]
fn a_class_that_may_differ_is_silent() {
    for head in [
        "class K(Base):",
        "class K(metaclass=M):",
        "@d\nclass K:",
        "class K(Generic[T]):",
    ] {
        assert_silent(head, &[class_file(head, LOAD, &total(USE), "")]);
    }
    for rest in [
        "\n    def __init__(self):\n        self.load = g\n",
        "\n    load = wrap(load)\n",
        "\n    def __getattribute__(self, name):\n        return g\n",
        "\n\nK = wrap(K)\n",
        "\n\nK.load = g\n",
        "\n\nsetattr(K, 'load', g)\n",
    ] {
        let a = class_file("class K:", LOAD, &total(USE), rest);
        assert_silent(rest, &[a]);
    }
}

#[test]
fn a_subclass_that_may_have_its_own_method_is_silent() {
    for sub in [
        "class J(K):\n    async def load(self):\n        return 2\n",
        "class J(K):\n    load = other\n",
        "class J(K):\n    def __init__(self):\n        self.load = g\n",
        "class J(Other, K):\n    pass\n",
        "class J(K, Other):\n    pass\n",
        "class J(*B):\n    pass\n",
        "class J(mix(K)):\n    pass\n",
        "class J(K):\n    def __getattribute__(self, name):\n        return g\n",
    ] {
        let rest = format!("\n\n{sub}");
        let a = class_file("class K:", LOAD, &total(USE), &rest);
        assert_silent(sub, &[a]);
        let b = added("b.py", &format!("from a import K\n\n\n{sub}"));
        assert_silent(sub, &[home(&total(USE)), b]);
    }
}

#[test]
fn a_subclass_in_a_file_that_cannot_be_read_is_silent() {
    for side in SIDES {
        for (text, count) in [("class J(Other, K):", 0), ("class J(Other, Q):", 1)] {
            let broken = added("b.py", &format!("def f(:\n\n{text}\n    pass\n"));
            let files = [home(&total(USE)), broken];
            assert_eq!(check_files(&files, side).len(), count, "{text}");
        }
    }
}

#[test]
fn a_method_that_may_return_an_awaitable_is_silent() {
    for body in [
        "return g()",
        "return self.x",
        "return x",
        "return asyncio.ensure_future(g())",
        "return self.one()",
        "if x:\n            return g()\n        return 1",
        "...",
        "raise NotImplementedError",
        "yield 1",
    ] {
        let load = format!("    async def load(self):\n        {body}\n");
        let a = class_file("class K:", &load, &total(USE), "");
        assert_silent(body, &[a]);
    }
    let decorated = format!("    @d\n{LOAD}");
    let a = class_file("class K:", &decorated, &total(USE), "");
    assert_silent("decorated", &[a]);
}

#[test]
fn a_self_that_may_be_something_else_is_silent() {
    for body in [
        "self = g()\n        await self.load()",
        "await self.load()\n        self = g()",
        "for self in d:\n            await self.load()",
        "with d as self:\n            await self.load()",
        "g(self := d)\n        await self.load()",
        "(self := g())\n        await self.load()",
        "self, x = d\n        await self.load()",
        "import self\n        await self.load()",
        "return [await self.load() for self in d]",
        "def f():\n            nonlocal self\n            self = d\n        f()\n        await self.load()",
        "async def f():\n            await self.load()\n        await f()",
        "async def f(self):\n            await self.load()\n        await f(d)",
        "class Q:\n            async def f(self):\n                await self.load()",
        // A known miss.
        "async with self:\n            await self.load()",
    ] {
        assert_silent(body, &[home(&total(body))]);
    }
    for added in [
        "\n    @staticmethod\n    async def total(self):\n        await self.load()\n",
        "\n    @classmethod\n    async def total(self):\n        await self.load()\n",
        "\n    async def total(x, self):\n        await self.load()\n",
        "\n    async def total(*self):\n        await self.load()\n",
        "\n    async def total():\n        await self.load()\n",
        "\n    class Q:\n        async def total(self):\n            await self.load()\n",
        "\n\nclass Z:\n    async def total(self):\n        await self.load()\n",
        "\n\nasync def f(self):\n    await self.load()\n",
        // Known misses.
        "\n    @d\n    async def total(self):\n        await self.load()\n",
        "\n    async def total(self: 'K'):\n        await self.load()\n",
        "\n    async def total(this):\n        await this.load()\n",
    ] {
        assert_silent(added, &[home(added)]);
    }
}

#[test]
fn a_use_that_is_safe_is_silent() {
    for body in [
        "try:\n            await self.load()\n        except TypeError:\n            pass",
        "r = self.load()\n        if isawaitable(r):\n            await self.load()",
        "return self.load()",
        "return await g(self.load())",
        "return await self.load",
        "return await self.x.load()",
        "return await self.loader()",
    ] {
        assert_silent(body, &[home(&total(body))]);
    }
}

#[test]
fn a_use_that_is_not_new_in_the_merge_is_silent() {
    let sync = |text: &str| text.replacen("async def load", "def load", 1);
    let base = format!("class K:\n{LOAD}{PADS}");
    let used = format!("{base}{}", total(USE));
    let edited = format!("{used}\n\nx = 1\n");
    let moved = format!("class K:\n{LOAD}{PADS}\n    x = 1\n{}", total(USE));
    for (what, base, making, calling) in [
        ("only the sync side", &base, &sync(&used), &base),
        ("both sides", &base, &sync(&used), &used),
        ("in base", &used, &sync(&used), &used),
        ("in base, edited file", &used, &sync(&used), &edited),
        ("moved down", &used, &sync(&used), &moved),
        ("still async", &base, &base, &used),
        ("never async", &sync(&base), &sync(&base), &sync(&used)),
    ] {
        assert_silent(what, &[file("a.py", base, making, calling)]);
    }
    // The use moves to the end of the class.
    let old = "\n    async def old(self):\n        return await self.load()\n";
    let before = format!("class K:\n{LOAD}{PADS}{old}{PADS}");
    let after = format!("class K:\n{LOAD}{PADS}{PADS}{old}");
    let a = file("a.py", &before, &sync(&before), &after);
    assert_silent("moved in the class", &[a]);
}

#[test]
fn a_broken_use_that_is_only_written_in_another_way_is_silent() {
    for before in [
        "return asyncio.run(self.load())",
        "t = self.load()\n        return await t",
        "f = self.load\n        return await f()",
        "me = self\n        return await me.load()",
    ] {
        let text = |body: &str| format!("class K:\n{LOAD}{PADS}{}", total(body));
        let (old, new) = (text(before), text(USE));
        let making = old.replacen("async def load", "def load", 1);
        assert_silent(before, &[file("a.py", &old, &making, &new)]);
    }
}

#[test]
fn a_use_on_an_instance_is_reported_when_self_is_unclear() {
    let rest = "\n\nclass J(Other, K):\n    pass\n";
    let a = class_file("class K:", LOAD, &total(USE), rest);
    let b = "from a import K\n\n\nasync def use():\n    k = K()\n    return await k.load()\n";
    assert_awaited("instance", &[a, added("b.py", b)], "b.py", "line 6");
}

#[test]
fn odd_input_gives_no_panic() {
    let body = "größe = await self.load()\n        return größe['é'], self.loadé";
    let a = home(&total(body));
    for side in SIDES {
        let (ours, theirs, merged) = a.sides(side);
        let run = |merged: &str| {
            check_merge(&[FileVersions {
                path: a.path,
                base: &a.base,
                ours,
                theirs,
                merged,
            }])
        };
        assert_eq!(run(&merged).len(), 1);
        for cut in (0..merged.len()).filter(|&at| merged.is_char_boundary(at)) {
            run(&merged[..cut]);
        }
    }
}
