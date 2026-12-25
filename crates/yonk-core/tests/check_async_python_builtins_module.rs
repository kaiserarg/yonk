//! Bead yonk-1lp83.277: one side makes a Python generator or method `async def`,
//! the other adds `sorted(rows())` or another builtin that iterates over the
//! generator, or a call on an instance made through the module of its class
//! (`k = a.K()`, then `k.load() + 1`). Every case checks git's own merged text,
//! with the async side on either side.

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

const ROWS: &str = "def rows():\n    yield 1\n";
const LOAD: &str = "class K:\n    def load(self):\n        return 1\n";
const METHOD_ROWS: &str = "class K:\n    def rows(self):\n        yield 1\n";
const IMPORT: &str = "from a import rows\n";
const MODULE: &str = "import a\n";
/// The body of a function with a broken call.
const USE: &str = "k = a.K()\n    return k.load() + 1";

/// `git merge-file -p`, which must merge cleanly.
fn git_merge(base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "yonk-async-python-builtins-module-{}-{}",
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

/// `text` with its function or method `rows` or `load` made async.
fn made_async(text: &str) -> String {
    let made = text
        .replacen("def rows(", "async def rows(", 1)
        .replacen("def load(", "async def load(", 1);
    assert_ne!(made, text);
    made
}

/// `a.py` with `text`, made async on one side, and a `b.py` that starts with
/// `head` and gets `added`.
fn with(text: &str, head: &str, added: &str) -> [File; 2] {
    [home(text), user("b.py", head, added)]
}

fn home(text: &str) -> File {
    declares("a.py", text, &made_async(text), "")
}

/// A function with the statement `body` that uses the generator `rows`.
fn iterating(body: &str) -> [File; 2] {
    with(ROWS, IMPORT, &caller(body))
}

/// A function with the statement `body` that uses the class through `a`.
fn on_module(body: &str) -> [File; 2] {
    with(LOAD, MODULE, &caller(body))
}

fn message(side: MergeSide, name: &str, calls: &str) -> String {
    let (made, added) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    format!("{made} made {name} async, but {added} added {calls}")
}

/// Exactly one finding in `b.py`, in both orders.
fn assert_finding(what: &str, files: &[File], symbol: &str, name: &str, calls: &str) {
    for side in SIDES {
        let found = check_files(files, side);
        assert_eq!(found.len(), 1, "{what} ({side:?}): {found:?}");
        let f = &found[0];
        // Any kind but `BothEdited` makes `yonk check` exit 2.
        assert_eq!(f.kind, FindingKind::ArityMismatch, "{what}");
        assert_eq!(f.symbol, symbol, "{what}");
        assert_eq!(f.side, Some(side), "{what}");
        assert_eq!(f.path.as_deref(), Some("b.py"), "{what}");
        assert_eq!(f.message, message(side, name, calls), "{what}");
    }
}

fn assert_broken(what: &str, files: &[File]) {
    let calls = "a call that uses its result without `await`";
    assert_finding(what, files, "load", "`K.load`", calls);
}

/// One plain iteration over the generator `name`, on the line of `b.py` with
/// the comment `# new`.
fn assert_iterates(what: &str, files: &[File], name: &str) {
    let merged = files[1].sides(MergeSide::Ours).2;
    let line = 1 + merged.lines().position(|l| l.contains("# new")).unwrap();
    let calls = format!("a plain iteration over it (line {line})");
    assert_finding(what, files, "rows", &format!("the generator `{name}`"), &calls);
}

/// The files of a smallest case, whose `main.py` nobody changed.
fn smallest(a: &str, b: &str) -> [File; 3] {
    let before = "def z():\n    return 0\n";
    let main = "import b\nb.z()\n";
    [
        file("a.py", a, &made_async(a), a),
        file("b.py", before, before, b),
        file("main.py", main, main, main),
    ]
}

#[test]
fn py_async_sorted() {
    let files = smallest(ROWS, "from a import rows\n\ndef z():\n    return sorted(rows())\n");
    let calls = "a plain iteration over it (line 4)";
    assert_finding("sorted", &files, "rows", "the generator `rows`", calls);
}

#[test]
fn py_async_instance_import() {
    let files = smallest(LOAD, "import a\n\ndef z():\n    k = a.K()\n    return k.load() + 1\n");
    assert_broken("instance", &files);
}

#[test]
fn every_builtin_that_iterates_is_reported() {
    for name in [
        "list", "next", "sorted", "tuple", "set", "frozenset", "sum", "iter", "min", "max", "any",
        "all", "enumerate",
    ] {
        let body = format!("return {name}(rows())  # new");
        assert_iterates(&body, &iterating(&body), "rows");
    }
    for body in [
        "return sorted(rows(), key=g)  # new",
        "return sorted(rows(), key=g, reverse=True)  # new",
        "return sorted(rows(), **x)  # new",
        "return sorted((rows()))  # new",
        "return sorted(\n        # all\n        rows(),  # new\n        # by g\n        key=g,\n    )",
        "return sum(rows(), 0)  # new",
        "return sum(rows(), start=0)  # new",
        "return enumerate(rows(), 1)  # new",
        "return max(rows(), default=0)  # new",
        "return min(rows(), key=g, default=0)  # new",
        "it = rows()\n    return sorted(it)  # new",
        // Reading the name leaves it the builtin.
        "y: set = (tuple, set)\n    return set(rows())  # new",
    ] {
        assert_iterates(body, &iterating(body), "rows");
    }
    let body = "k = a.K()\n    return sorted(k.rows())  # new";
    let files = with(METHOD_ROWS, MODULE, &caller(body));
    assert_iterates(body, &files, "K.rows");
}

#[test]
fn a_builtin_that_may_not_iterate_is_silent() {
    for body in [
        "return min(rows(), x)",
        "return max(rows(), *x)",
        "return max(x, rows())",
        "return sorted(x, rows())",
        "return sorted(rows(), g)",
        "return sorted(*rows())",
        "return sorted(key=rows())",
        "return sum(rows(), *x)",
        "return sum(rows(), 0, x)",
        "return enumerate(x, rows())",
        "return iter(rows(), x)",
        "return tuple(rows(), x)",
        "return x.sorted(rows())",
        "return sorted([rows()])",
        "return sorted([r async for r in rows()])",
        // Known misses.
        "return zip(rows(), x)",
        "return map(g, rows())",
        "return dict(rows())",
    ] {
        assert_silent(body, &iterating(body));
    }
    // A coroutine is no iterable before the merge either: a known miss.
    let load = "def load():\n    return [1]\n";
    let added = caller("return sorted(load())");
    assert_silent("a coroutine", &with(load, "from a import load\n", &added));
}

#[test]
fn a_builtin_with_another_meaning_is_silent() {
    for name in ["sorted", "list", "set"] {
        let body = caller(&format!("return {name}(rows())"));
        for head in [
            format!("from c import {name}\n"),
            format!("from c import other as {name}\n"),
            format!("import c as {name}\n"),
            format!("def {name}(x):\n    return x\n"),
            format!("class {name}:\n    pass\n"),
            format!("{name} = one\n"),
            format!("with one() as {name}:\n    pass\n"),
        ] {
            let files = with(ROWS, &format!("{IMPORT}{head}"), &body);
            assert_silent(&head, &files);
        }
        let parameter = format!("\n\ndef use({name}):\n    return {name}(rows())\n");
        assert_silent(&parameter, &with(ROWS, IMPORT, &parameter));
        let local = format!("{name} = x\n    return {name}(rows())");
        assert_silent(&local, &iterating(&local));
        // The generator of a method: a wildcard alone hides a function too.
        let class = |def: &str, added: &str| {
            format!(
                "from c import *\n\n\nclass K:\n    {def} rows(self):\n        yield 1\n\n    \
                 def pad(self):\n        one()\n        two()\n        three()\n{added}"
            )
        };
        let added = format!("\n    def last(self):\n        return {name}(self.rows())\n");
        let (before, made) = (class("def", ""), class("async def", ""));
        let own = file("a.py", &before, &made, &class("def", &added));
        assert_silent("a wildcard import", &[own]);
    }
    // One of them with another meaning says nothing about the others.
    let head = format!("{IMPORT}sorted = one\n");
    let files = with(ROWS, &head, &caller("return tuple(rows())  # new"));
    assert_iterates("another builtin", &files, "rows");
}

#[test]
fn every_use_of_an_instance_from_a_module_is_reported() {
    for (head, new) in [(MODULE, "a.K()"), ("import a as m\n", "m.K()"), (MODULE, "a.K(1, x=g)")] {
        for body in [
            "return k.load() + 1",
            "return k.load()['k']",
            "for i in k.load():\n        g(i)",
            "r = k.load()\n    return r['k']",
            "k.load()",
            "return lambda: k.load() + 1",
        ] {
            let body = format!("k = {new}\n    {body}");
            assert_broken(&body, &with(LOAD, head, &caller(&body)));
        }
        for added in [
            format!("\n\nk = {new}\nx = k.load() + 1\n"),
            format!("\n\nk = {new}\n{}", caller("return k.load() + 1")),
        ] {
            assert_broken(&added, &with(LOAD, head, &added));
        }
    }
}

#[test]
fn a_result_that_is_handed_on_is_silent() {
    for body in [
        "return CALL",
        "r = CALL\n    return r",
        "return g(CALL)",
        "return asyncio.run(CALL)",
        "return asyncio.gather(CALL, x)",
        "return asyncio.create_task(CALL)",
    ] {
        let rows = body.replace("CALL", "rows()");
        assert_silent(&rows, &iterating(&rows));
        let load = format!("k = a.K()\n    {}", body.replace("CALL", "k.load()"));
        assert_silent(&load, &on_module(&load));
    }
    for body in ["return await rows()", "return sorted(await rows())"] {
        assert_silent(body, &iterating(body));
    }
    for body in [
        "await k.load()",
        "return (await k.load()) + 1",
        "r = await k.load()\n    return r + 1",
        "r = k.load()\n    return (await r) + 1",
    ] {
        let body = format!("k = a.K()\n    {body}");
        assert_silent(&body, &on_module(&body));
    }
}

#[test]
fn a_variable_that_may_be_something_else_is_silent() {
    for body in [
        "k = a.K()\n    k = a.K()\n    return k.load() + 1",
        "k = a.K()\n    k = g\n    return k.load() + 1",
        "k = a.K()\n    k += 1\n    return k.load() + 1",
        "k: a.K = a.K()\n    return k.load() + 1",
        "while x:\n        g(k.load() + 1)\n        k = a.K()",
        "a = a.K()\n    return a.load() + 1",
        "k = a.K\n    return k.load() + 1",
        "k = a.J()\n    return k.load() + 1",
        "k = x.a.K()\n    return k.load() + 1",
        "k = a.K().copy()\n    return k.load() + 1",
        "k = a.K() or x\n    return k.load() + 1",
        "k = j = a.K()\n    return k.load() + 1",
        "with a.K() as k:\n        return k.load() + 1",
    ] {
        assert_silent(body, &on_module(body));
    }
    let parameter = "\n\nk = a.K()\n\n\ndef use(k):\n    return k.load() + 1\n";
    assert_silent(parameter, &with(LOAD, MODULE, parameter));
}

#[test]
fn a_module_that_may_be_something_else_is_silent() {
    for head in [
        "import os\n",
        "import c as a\n",
        "import a\n\na = g\n",
        "import a\n\n\ndef other(a):\n    pass\n",
        "import a\n\na.K = fake\n",
        "import a\n\ndel a.K\n",
        "import a\nfrom c import *\n",
        "def other():\n    import a\n",
        "try:\n    import a\nexcept ImportError:\n    pass\n",
        "if x:\n    import a\n",
    ] {
        assert_silent(head, &with(LOAD, head, &caller(USE)));
    }
    let parameter = format!("\n\ndef use(a):\n    {USE}\n");
    assert_silent(&parameter, &with(LOAD, MODULE, &parameter));
    let local = caller(&format!("import a\n    {USE}"));
    assert_silent(&local, &with(LOAD, "import os\n", &local));

    let [a, b] = on_module(USE);
    let third = user("c.py", "import a\n\na.K = fake\n", "\n\nother()\n");
    assert_silent("replaced in another file", &[a, b, third]);

    // In a package, `pkg/__init__.py` may bind `a` to something else.
    let used = caller("k = m.K()\n    return k.load() + 1");
    for import in ["import pkg.a as m\n", "from pkg import a as m\n"] {
        let a = declares("pkg/a.py", LOAD, &made_async(LOAD), "");
        assert_silent(import, &[a, user("b.py", import, &used)]);
    }
}

#[test]
fn a_class_that_is_not_plain_is_silent() {
    let load = "    def load(self):\n        return 1\n";
    // The control: the same files do give a finding.
    let plain = format!("class K(object):\n{load}");
    assert_broken("plain", &with(&plain, MODULE, &caller(USE)));
    for text in [
        format!("class K(Base):\n{load}"),
        format!("class K(metaclass=M):\n{load}"),
        format!("@wraps\nclass K:\n{load}"),
        format!("class K:\n    def __new__(cls):\n        return other\n\n{load}"),
        format!("class K:\n    def __getattr__(self, n):\n        return 1\n\n{load}"),
    ] {
        assert_silent(&text, &with(&text, MODULE, &caller(USE)));
    }
}

#[test]
fn a_use_that_is_not_new_in_the_merge_is_silent() {
    for (text, head, body) in [
        (ROWS, IMPORT, "return sorted(rows())"),
        (LOAD, MODULE, USE),
    ] {
        let used = caller(body);
        let (import, calls) = (format!("{head}{PADS}"), format!("{head}{PADS}{used}"));
        let edited = format!("import os\n{calls}");
        for (what, b) in [
            ("only the async side", file("b.py", &import, &calls, &import)),
            ("both sides", file("b.py", &import, &calls, &calls)),
            ("in base", file("b.py", &calls, &calls, &calls)),
            ("in base, edited file", file("b.py", &calls, &calls, &edited)),
        ] {
            assert_silent(what, &[home(text), b]);
        }
        let moved = [
            home(text),
            file("b.py", &calls, &calls, &import),
            file("c.py", "", "", &format!("{head}{used}")),
        ];
        assert_silent("moved to another file", &moved);
        let made = made_async(text);
        for (what, a) in [
            ("async before", declares("a.py", &made, &made, "\n\nother()\n")),
            ("never async", declares("a.py", text, text, "\n\nother()\n")),
        ] {
            assert_silent(what, &[a, user("b.py", head, &used)]);
        }
    }
}

#[test]
fn a_broken_use_that_is_only_written_in_another_way_is_silent() {
    let direct = "return a.K().load() + 1";
    let typed = "k: a.K = a.K()\n    return k.load() + 1";
    let (list, sorted) = ("return list(rows())", "return sorted(rows())");
    for (text, head, old, new) in [
        (LOAD, MODULE, direct, USE),
        (LOAD, MODULE, USE, direct),
        (LOAD, MODULE, typed, USE),
        (ROWS, IMPORT, list, sorted),
        (ROWS, IMPORT, sorted, list),
    ] {
        let of = |body: &str| format!("{head}{PADS}{}", caller(body));
        let (old, new) = (of(old), of(new));
        assert_silent(&new, &[home(text), file("b.py", &old, &old, &new)]);
    }
}

#[test]
fn odd_input_gives_no_panic() {
    let body = "é = 'é'; it = rows()\n    return sorted(it, key=é)";
    odd_input(&iterating(body));
    odd_input(&on_module("größe = a.K('é')\n    return größe.load()['é']"));
}

/// Checks the merge cut off at every character.
fn odd_input([a, b]: &[File; 2]) {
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
