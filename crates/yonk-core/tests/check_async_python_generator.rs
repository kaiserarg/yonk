//! Bead yonk-1lp83.98: one side makes a Python generator `async def`, the
//! other adds a plain iteration over it: `for`, a comprehension, `list(..)` or
//! `next(..)`. Git merges both cleanly and the loop raises `TypeError`. Every
//! case checks git's own merged text, with the async side on either side.
//! `check_async_python.rs` has the cases of the same check for coroutines.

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

const SYNC: &str = "def rows():\n    yield 1\n";
const ASYNC: &str = "async def rows():\n    yield 1\n";
const IMPORT: &str = "from a import rows\n";
const LOOP: &str = "for r in rows():  # new\n        g(r)";

/// `git merge-file -p`, which must merge cleanly.
fn git_merge(base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "yonk-async-python-generator-{}-{}",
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

/// One file: base, the side that makes the generator async, the calling side.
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

/// `before` becomes `after` on one side, the other appends `added`.
fn declares(path: &'static str, before: &str, after: &str, added: &str) -> File {
    file(
        path,
        &format!("{before}{PADS}"),
        &format!("{after}{PADS}"),
        &format!("{before}{PADS}{added}"),
    )
}

/// A file that starts with `head`, to which only the calling side adds `added`.
fn user(head: &str, added: &str) -> File {
    declares("b.py", head, head, added)
}

fn home() -> File {
    declares("a.py", SYNC, ASYNC, "")
}

/// A function with the statement `body`.
fn caller(body: &str) -> String {
    format!("\n\nasync def use(g, x):\n    {body}\n")
}

/// `a.py`, and a `b.py` that imports `rows` and gets a function with `body`.
fn using(body: &str) -> [File; 2] {
    [home(), user(IMPORT, &caller(body))]
}

/// `class S` with the generator `rows` and a new method with `body`.
fn method(body: &str) -> File {
    let class = |def: &str, added: &str| {
        format!(
            "class S:\n    {def} rows(self):\n        yield 1\n\n    def pad(self):\n        \
             one()\n        two()\n        three()\n{added}"
        )
    };
    let added = format!("\n    def last(self, g):\n        {body}\n");
    file(
        "a.py",
        &class("def", ""),
        &class("async def", ""),
        &class("def", &added),
    )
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

fn message(name: &str, side: MergeSide, uses: &str) -> String {
    let (made, added) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    format!("{made} made the generator `{name}` async, but {added} added {uses}")
}

/// Exactly one finding in both orders, for `name` in the file at `path` and
/// the lines of its merged text with the comment `# new`.
fn assert_finding(what: &str, files: &[File], path: &str, name: &str) {
    for side in SIDES {
        let merged = files.iter().find(|f| f.path == path).unwrap().sides(side).2;
        let lines: Vec<String> = (1..)
            .zip(merged.lines())
            .filter(|(_, text)| text.contains("# new"))
            .map(|(n, _)| n.to_string())
            .collect();
        let uses = match lines.as_slice() {
            [line] => format!("a plain iteration over it (line {line})"),
            _ => format!(
                "{} plain iterations over it (lines {})",
                lines.len(),
                lines.join(", ")
            ),
        };
        let found = check_files(files, side);
        assert_eq!(found.len(), 1, "{what} ({side:?}): {found:?}");
        let f = &found[0];
        // Any kind but `BothEdited` makes `yonk check` exit 2.
        assert_eq!(f.kind, FindingKind::ArityMismatch, "{what}");
        assert_eq!(f.symbol, name.rsplit('.').next().unwrap(), "{what}");
        assert_eq!(f.side, Some(side), "{what}");
        assert_eq!(f.path.as_deref(), Some(path), "{what}");
        assert_eq!(f.message, message(name, side, &uses), "{what}");
    }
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
fn smallest_case() {
    let use_ = "from a import rows\n\ndef f():\n    for r in rows():\n        print(r)\n";
    let files = [
        file("a.py", SYNC, ASYNC, SYNC),
        file("u.py", "U = 0\n", "U = 0\n", use_),
    ];
    for side in SIDES {
        let found = check_files(&files, side);
        assert_eq!(found.len(), 1, "{found:?}");
        let f = &found[0];
        assert_eq!(f.kind, FindingKind::ArityMismatch);
        assert_eq!(f.symbol, "rows");
        assert_eq!(f.side, Some(side));
        assert_eq!(f.path.as_deref(), Some("u.py"));
        let uses = "a plain iteration over it (line 4)";
        assert_eq!(f.message, message("rows", side, uses));
    }
}

#[test]
fn every_plain_iteration_is_reported() {
    for body in [
        LOOP,
        "for r in (rows()):  # new\n        g(r)",
        "return [r for r in rows()]  # new",
        "return {r for r in rows()}  # new",
        "return {r: 1 for r in rows() if r}  # new",
        "return g(r for r in rows())  # new",
        "return list(rows())  # new",
        "return list((rows()))  # new",
        "return list(\n        # all\n        rows(),  # new\n    )",
        "return next(rows())  # new",
        "return next(rows(), None)  # new",
        "return next(rows()) + 1  # new",
        "it = rows()\n    for r in it:  # new\n        g(r)",
        "it = rows()\n    x = list(it)  # new\n    return x",
        "it = rows()\n    return next(it)  # new",
        "try:\n        return list(rows())  # new\n    except ValueError:\n        return 0",
        // `list` keeps its meaning.
        "y: list = [list, g(list)]\n    return list(rows())  # new",
        "y: list[int] = x.list\n    return list(rows())  # new",
    ] {
        assert_finding(body, &using(body), "b.py", "rows");
    }

    let same = declares("a.py", SYNC, ASYNC, &caller(LOOP));
    assert_finding("same file", &[same], "a.py", "rows");

    for def in [
        "def rows() -> Iterator[Any]:\n    yield 1\n",
        "def rows():\n    try:\n        x = yield 1\n    finally:\n        one()\n",
        "def rows():\n    yield 1\n    return\n",
        "def rows():\n    def key():\n        return 1\n\n    yield key\n",
    ] {
        let files = [
            declares("a.py", def, &format!("async {def}"), ""),
            user(IMPORT, &caller(LOOP)),
        ];
        assert_finding(def, &files, "b.py", "rows");
    }
    let from = "def rows():\n    yield from range(3)\n";
    let made = "async def rows():\n    for i in range(3):\n        yield i\n";
    let files = [
        declares("a.py", from, made, ""),
        user(IMPORT, &caller(LOOP)),
    ];
    assert_finding("yield from in base", &files, "b.py", "rows");
}

#[test]
fn a_plain_iteration_over_a_method_is_reported() {
    for body in [
        "for r in self.rows():  # new\n            g(r)",
        "return list(self.rows())  # new",
        "return next(self.rows())  # new",
        "it = self.rows()\n        return [r for r in it]  # new",
    ] {
        assert_finding(body, &[method(body)], "a.py", "S.rows");
    }
    for body in [
        "return self.rows()",
        "return g(self.rows())",
        "self.rows()",
        "return g.list(self.rows())",
    ] {
        assert_silent(body, &[method(body)]);
    }
}

#[test]
fn lines_are_of_the_new_use() {
    // The async side already has a broken loop above the new one.
    let old = "\n\ndef old():\n    for r in rows():\n        two(r)\n";
    let b = |old: &str, new: &str| format!("{IMPORT}{old}{PADS}{new}");
    let files = [
        home(),
        file("b.py", &b("", ""), &b(old, ""), &b("", &caller(LOOP))),
    ];
    assert_finding("one is old", &files, "b.py", "rows");

    let two = "x = list(rows())  # new\n    return next(rows())  # new";
    assert_finding("two are new", &using(two), "b.py", "rows");
}

#[test]
fn handed_on_or_async_is_silent() {
    for body in [
        "async for r in rows():\n        g(r)",
        "return [r async for r in rows()]",
        "it = rows()\n    async for r in it:\n        g(r)",
        "return rows()",
        "return g(rows())",
        "return g(x=rows())",
        "x = rows()",
        "x = rows()\n    return x",
        "yield rows()",
        "rows()",
        "return rows() + 1",
        "return rows()[0]",
        "return rows().name",
        "return next(x, rows())",
        "return list(*rows())",
        "return list(x=rows())",
        "return x.next(rows())",
        "return x.list(rows())",
        "return list([rows()])",
        "return anext(rows())",
    ] {
        assert_silent(body, &using(body));
    }
}

#[test]
fn an_unclear_generator_is_silent() {
    let twice = "\n\ndef rows():\n    yield 2\n";
    let nested = "def rows():\n    def inner():\n        yield 1\n\n    return inner()\n";
    let lambda = "def rows():\n    return lambda: (yield 1)\n";
    let made = |def: &str| def.replacen("def rows", "async def rows", 1);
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
            "defined twice",
            format!("{SYNC}{twice}"),
            format!("{ASYNC}{twice}"),
        ),
        (
            "wrapped",
            format!("{SYNC}\n\nrows = sync(rows)\n"),
            format!("{ASYNC}\n\nrows = sync(rows)\n"),
        ),
        ("only a nested yield", nested.to_string(), made(nested)),
        ("only a yield in a lambda", lambda.to_string(), made(lambda)),
        (
            "no generator before",
            "def rows():\n    return [1]\n".to_string(),
            ASYNC.to_string(),
        ),
        (
            "a yield from, which async def can't have",
            "def rows():\n    yield from x\n".to_string(),
            "async def rows():\n    yield from x\n".to_string(),
        ),
        (
            "a returned value, which an async generator can't have",
            "def rows():\n    yield 1\n    return 2\n".to_string(),
            "async def rows():\n    yield 1\n    return 2\n".to_string(),
        ),
    ] {
        let files = [
            declares("a.py", &before, &after, ""),
            user(IMPORT, &caller(LOOP)),
        ];
        assert_silent(what, &files);
    }
}

#[test]
fn a_doubtful_use_is_silent() {
    for body in [
        "try:\n        return list(rows())\n    except TypeError:\n        return 0",
        "with pytest.raises(TypeError):\n        next(rows())",
        "it = rows()\n    if x:\n        it = x\n    return list(it)",
        "it = rows()\n    if hasattr(it, '__aiter__'):\n        return x\n    return list(it)",
        "list = x\n    return list(rows())",
        "from x import next\n    return next(rows())",
        "it = rows()\n    list = x\n    return list(it)",
    ] {
        assert_silent(body, &using(body));
    }
    for (head, name) in [
        ("from c import list\n", "list"),
        ("from c import peek as next\n", "next"),
        ("def list(x):\n    return x\n", "list"),
        ("class next:\n    pass\n", "next"),
        ("next = one\n", "next"),
        ("next: Any = one\n", "next"),
        ("for list in one:\n    pass\n", "list"),
        ("with one() as next:\n    pass\n", "next"),
    ] {
        let added = caller(&format!("return {name}(rows())"));
        let files = [home(), user(&format!("{IMPORT}{head}"), &added)];
        assert_silent(head, &files);
    }
    for name in ["list", "next"] {
        let added = format!("\n\ndef use({name}):\n    return {name}(rows())\n");
        assert_silent(name, &[home(), user(IMPORT, &added)]);
    }
    // One builtin with another meaning says nothing about the other, or `for`.
    let head = format!("{IMPORT}next = one\n");
    for body in ["return list(rows())  # new", LOOP] {
        let files = [home(), user(&head, &caller(body))];
        assert_finding(body, &files, "b.py", "rows");
    }
    // A method may be called on anything here, but a wildcard hides `list`.
    let mut wild = method("return list(self.rows())");
    for text in [&mut wild.base, &mut wild.making, &mut wild.calling] {
        text.insert_str(0, "from c import *\n");
    }
    assert_silent("wildcard import", &[wild]);
}

#[test]
fn renamed_is_silent() {
    let files = [
        declares("a.py", SYNC, "async def lines():\n    yield 1\n", ""),
        user(IMPORT, &caller(LOOP)),
    ];
    for side in SIDES {
        // Another check may report the import of a name that is gone.
        let found = check_files(&files, side);
        let ours = found.iter().find(|f| f.message.contains("async"));
        assert!(ours.is_none(), "{found:?}");
    }
}

#[test]
fn already_broken_is_silent() {
    let added = caller(LOOP);
    let import = format!("{IMPORT}{PADS}");
    let loops = format!("{import}{added}");
    let more = format!("import os\n{loops}");
    for (what, b) in [
        ("an old loop", file("b.py", &loops, &loops, &loops)),
        (
            "an old loop, edited file",
            file("b.py", &loops, &loops, &more),
        ),
        (
            "only the async side loops",
            file("b.py", &import, &loops, &import),
        ),
        ("both sides loop", file("b.py", &import, &loops, &loops)),
    ] {
        assert_silent(what, &[home(), b]);
    }
    let moved = [
        home(),
        file("b.py", &loops, &loops, &import),
        file("c.py", "", "", &format!("{IMPORT}{added}")),
    ];
    assert_silent("a loop that moved to a new file", &moved);

    for (what, a) in [
        (
            "async before",
            declares("a.py", ASYNC, ASYNC, "\n\nother()\n"),
        ),
        ("both made it async", file("a.py", SYNC, ASYNC, ASYNC)),
    ] {
        assert_silent(what, &[a, user(IMPORT, &added)]);
    }
}

#[test]
fn odd_input_does_not_panic() {
    let name = |text: &str| text.replace("rows", "größen");
    let files = [
        declares("a.py", &name(SYNC), &name(ASYNC), ""),
        user(&name(IMPORT), &caller(&name(LOOP))),
    ];
    assert_finding("umlauts", &files, "b.py", "größen");

    let body = "é = 'é'; it = größen()\n    return next(it)  # new";
    let f = declares("a.py", &name(SYNC), &name(ASYNC), &caller(body));
    for side in SIDES {
        let (ours, theirs, merged) = f.sides(side);
        let run = |base: &str, ours: &str, theirs: &str, merged: &str| {
            let found = check_merge(&[FileVersions {
                path: "a.py",
                base,
                ours,
                theirs,
                merged,
            }]);
            found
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
