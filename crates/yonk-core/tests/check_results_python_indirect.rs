//! Bead yonk-1lp83.180: one side changes how many values a Python function
//! returns, the other adds an unpacking into the old number through a variable
//! (`r = f()`, then `a, b = r`) or of an `await f()`. Git merges both cleanly
//! and the result raises a `ValueError`. Every case checks git's own merged
//! text, with the changing side on either side. The direct unpackings are in
//! `check_results_python.rs`.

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

const TWO: &str = "def f():\n    return 1, 2\n";
const THREE: &str = "def f():\n    return 1, 2, 3\n";
const K_IMPORT: &str = "from a import K\n";
const IMPORT: &str = "from a import f\n";
const ASYNC_TWO: &str = "async def f():\n    return 1, 2\n";
const ASYNC_THREE: &str = "async def f():\n    return 1, 2, 3\n";
const R: &str = "`a, b = r`";

/// `git merge-file -p`, which must merge cleanly.
fn git_merge(base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "yonk-results-python-indirect-{}-{}",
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

/// One file: base, the side that changes the number of values, the calling
/// side.
struct File {
    path: &'static str,
    base: String,
    changing: String,
    calling: String,
}

fn file(path: &'static str, base: &str, changing: &str, calling: &str) -> File {
    File {
        path,
        base: base.to_string(),
        changing: changing.to_string(),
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

/// `a.py`, whose `f` returns three values instead of two.
fn home() -> File {
    declares("a.py", TWO, THREE, "")
}

/// A function with the statement `body`.
fn caller(body: &str) -> String {
    format!("\n\ndef use(d, g):\n    {body}\n")
}

/// `a.py`, and a `b.py` that imports `f` and gets a function with `body`.
fn using(body: &str) -> [File; 2] {
    [home(), user("b.py", IMPORT, &caller(body))]
}

/// A function with the parameters `params` and the statement `body`.
fn takes(params: &str, body: &str) -> String {
    format!("\n\ndef use({params}):\n    {body}\n")
}

impl File {
    /// ours, theirs and git's merge, with `side` the changing one.
    fn sides(&self, side: MergeSide) -> (&str, &str, String) {
        let (ours, theirs) = match side {
            MergeSide::Ours => (&self.changing, &self.calling),
            MergeSide::Theirs => (&self.calling, &self.changing),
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
/// `values` is what the function returns now, `added` what the other side did.
fn assert_finding(what: &str, files: &[File], path: &str, name: &str, values: &str, added: &str) {
    for side in SIDES {
        let found = check_files(files, side);
        assert_eq!(found.len(), 1, "{what} ({side:?}): {found:?}");
        let f = &found[0];
        // Any kind but `BothEdited` makes `yonk check` exit 2.
        assert_eq!(f.kind, FindingKind::ArityMismatch, "{what}");
        let symbol = name.rsplit('.').next();
        assert_eq!(Some(f.symbol.as_str()), symbol, "{what}");
        assert_eq!(f.side, Some(side), "{what}");
        assert_eq!(f.path.as_deref(), Some(path), "{what}");
        let (made, other) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let message = format!("{made} made `{name}` return {values}, but {other} added {added}");
        assert_eq!(f.message, message, "{what}");
    }
}

/// One finding in `path` for `f`, which returns three values now.
fn assert_broken(what: &str, files: &[File], path: &str, added: &str) {
    assert_finding(what, files, path, "f", "3 values", added);
}

/// No finding in either order, and not because a file can't be read.
fn assert_silent(what: &str, files: &[File]) {
    for side in SIDES {
        for f in files {
            let merged = f.sides(side).2;
            for text in [&f.base, &f.changing, &f.calling, &merged] {
                let parsed = parse_entities(Language::Python, text);
                assert!(parsed.is_ok(), "{what}:\n{text}");
            }
        }
        let found = check_files(files, side);
        assert!(found.is_empty(), "{what} ({side:?}): {found:?}");
    }
}

/// `a.py`, whose `async def f` returns three values instead of two.
fn async_home() -> File {
    declares("a.py", ASYNC_TWO, ASYNC_THREE, "")
}

/// An `async` function with the statement `body`.
fn async_caller(body: &str) -> String {
    format!("\n\nasync def use(d, g):\n    {body}\n")
}

/// `async_home()`, and a `b.py` that gets an `async` function with `body`.
fn awaiting(body: &str) -> [File; 2] {
    [async_home(), user("b.py", IMPORT, &async_caller(body))]
}

/// `text`, the definition of `f`, as a method of a class `K`.
fn in_class(text: &str) -> String {
    let method = text.replace("f()", "f(self)");
    format!("class K:\n    {}\n", method.trim_end().replace('\n', "\n    "))
}

/// Both callers of `f`: through a variable, and the same with `await`.
fn both_callers() -> [String; 2] {
    [
        caller("r = f()\n    a, b = r"),
        async_caller("a, b = await f()"),
    ]
}

#[test]
fn the_smallest_cases_are_reported_once() {
    let u = "from a import f\n\nr = f()\na, b = r\n";
    let files = [file("a.py", TWO, THREE, TWO), file("u.py", "U = 0\n", "U = 0\n", u)];
    assert_broken("py-results-variable", &files, "u.py", R);

    let u = "import asyncio\n\nfrom a import f\n\n\nasync def main():\n    a, b = await f()\n    \
             return a + b\n\n\nasyncio.run(main())\n";
    let files = [
        file("a.py", ASYNC_TWO, ASYNC_THREE, ASYNC_TWO),
        file("u.py", "U = 0\n", "U = 0\n", u),
    ];
    assert_broken("py-results-await", &files, "u.py", "`a, b = await f()`");
}

#[test]
fn a_variable_with_only_the_result_is_reported() {
    for (body, added) in [
        ("r = f()\n    a, b = r", R),
        ("x = f()\n    d, g = x", "`d, g = x`"),
        ("r = (f(d))\n    a, b = (r)", "`a, b = (r)`"),
        ("r: tuple = f()\n    a, b = r", R),
        ("r = f()\n    print(d)\n    a, b = r\n    return a", R),
        ("r = f()\n    if d:\n        a, b = r", R),
        ("if d:\n        r = f()\n        a, b = r", R),
        ("for r2 in d:\n        r = f()\n        a, b = r", R),
        ("r = f()\n    try:\n        a, b = r\n    except KeyError:\n        pass", R),
        // Other things named `r`.
        ("r = f()\n    d.r = g(r=1)\n    a, b = r", R),
        // The first one raises, so the second is no other break.
        ("r = f()\n    a, b = r\n    x, y = r", R),
    ] {
        assert_broken(body, &using(body), "b.py", added);
    }
    let two = "r = f()\n    a, b = r\n    s = f()\n    x, y = s";
    assert_broken("two variables", &using(two), "b.py", "2 unpackings into 2 values");

    let same = declares("a.py", TWO, THREE, "\n\nr = f()\na, b = r\n");
    assert_broken("same file", &[same], "a.py", R);

    // Another function has its own `r`.
    let apart = format!("{}\n\ndef other(r):\n    print(r)\n", caller("r = f()\n    a, b = r"));
    assert_broken("own scope", &[home(), user("b.py", IMPORT, &apart)], "b.py", R);
}

#[test]
fn an_unpacking_added_below_an_old_assignment_is_reported() {
    let old = format!("{IMPORT}{PADS}{}", caller("r = f()"));
    let new = format!("{IMPORT}{PADS}{}", caller("r = f()\n    a, b = r"));
    let files = [home(), file("b.py", &old, &old, &new)];
    assert_broken("old assignment", &files, "b.py", R);
}

#[test]
fn an_awaited_result_is_reported() {
    for (body, added) in [
        ("a, b = await f()", "`a, b = await f()`"),
        ("a, b = (await f(d))", "`a, b = (await f(d))`"),
        ("a, b = await (f())", "`a, b = await (f())`"),
        ("r = await f()\n    a, b = r", R),
        ("async with d:\n        a, b = await f()", "`a, b = await f()`"),
    ] {
        assert_broken(body, &awaiting(body), "b.py", added);
    }
}

#[test]
fn a_module_function_or_method_is_followed_too() {
    for (is_async, body, added) in [
        (false, "r = CALL\n    x, y = r", "`x, y = r`"),
        (true, "x, y = await CALL", "`x, y = await CALL`"),
        (true, "r = await CALL\n    x, y = r", "`x, y = r`"),
    ] {
        let (two, three, def) = if is_async {
            (ASYNC_TWO, ASYNC_THREE, "async def")
        } else {
            (TWO, THREE, "def")
        };
        let with = |params: &str, call: &str| {
            let text = takes(params, &body.replace("CALL", call));
            (text.replace("def", def), added.replace("CALL", call))
        };
        let (text, quote) = with("d", "a.f()");
        let files = [declares("a.py", two, three, ""), user("b.py", "import a\n", &text)];
        assert_broken(body, &files, "b.py", &quote);

        let (k_two, k_three) = (in_class(two), in_class(three));
        let (text, quote) = with("k: K", "k.f()");
        let files = [declares("a.py", &k_two, &k_three, ""), user("b.py", K_IMPORT, &text)];
        assert_finding(body, &files, "b.py", "K.f", "3 values", &quote);

        let method = body.replace("CALL", "self.f()").replace('\n', "\n    ");
        let method = format!("\n    {def} use(self):\n        {method}\n");
        // The method is apart from the change, below `pad`.
        let pad = "\n    def pad(self):\n        one()\n        two()\n        three()\n";
        let files = [file(
            "a.py",
            &format!("{k_two}{pad}"),
            &format!("{k_three}{pad}"),
            &format!("{k_two}{pad}{method}"),
        )];
        let quote = added.replace("CALL", "self.f()");
        assert_finding(body, &files, "a.py", "K.f", "3 values", &quote);
    }
}

#[test]
fn a_variable_that_may_be_something_else_is_silent() {
    for body in [
        "r = f()\n    r = d\n    a, b = r",
        "r = d\n    r = f()\n    a, b = r",
        "r = f()\n    r += (1,)\n    a, b = r",
        "global r\n    r = f()\n    a, b = r",
        "r = f()\n    del r\n    a, b = r",
        "r = f()\n    for r in d:\n        a, b = r",
        "r = f()\n    with d as r:\n        a, b = r",
        "r = f()\n    print(r)\n    a, b = r",
        "r = f()\n    r, b = r",
        // Another scope.
        "r = f()\n\n    def h():\n        a, b = r",
        "r = f()\n\n    class C:\n        a, b = r",
        "r = f()\n\n    def h():\n        nonlocal r\n        r = d\n\n    h()\n    a, b = r",
        // The assignment may not come first.
        "if d:\n        r = f()\n    a, b = r",
        "a, b = r\n    r = f()",
        "for x in d:\n        a, b = r\n        r = f()",
        "r = s = f()\n    a, b = r",
        "r = f() or d\n    a, b = r",
        "g(r := f())\n    a, b = r",
        // Other targets.
        "r = f()\n    a, *b = r",
        "r = f()\n    a, b, *c = r",
        "r = f()\n    a, b, c = r",
        "r = f()\n    a, b = r[:2]",
        "r = f()[:2]\n    a, b = r",
        "r = f\n    a, b = r",
        // The length is known, or the error is expected.
        "r = f()\n    if len(r) == 2:\n        a, b = r",
        "r = f()\n    if len(r) != 2:\n        return\n    a, b = r",
        "r = f()\n    n = len(r)\n    if n == 2:\n        a, b = r",
        "r = f()\n    try:\n        a, b = r\n    except ValueError:\n        pass",
        "try:\n        r = f()\n        a, b = r\n    except:\n        pass",
    ] {
        assert_silent(body, &using(body));
    }
    for (what, added) in [
        ("parameter", "\n\ndef use(r):\n    r = f()\n    a, b = r\n"),
        ("module variable in a function", "\n\nr = f()\n\n\ndef use():\n    a, b = r\n"),
        ("changed by a function", "\n\nr = f()\n\n\ndef use():\n    global r\n    r = 1\n\n\nuse()\na, b = r\n"),
        ("class body", "\n\nclass C:\n    r = f()\n    a, b = r\n"),
        ("under an if", "\n\nif FAST:\n    r = f()\na, b = r\n"),
    ] {
        assert_silent(what, &[home(), user("b.py", IMPORT, added)]);
    }
}

#[test]
fn an_await_that_may_work_or_never_did_is_silent() {
    for body in [
        "a, b = f()",
        "r = f()\n    a, b = r",
        "a, *b = await f()",
        "a, b, c = await f()",
        "a, b = (await f())[:2]",
        "a, b = await g(f())",
        "r = await f()\n    if len(r) == 2:\n        a, b = r",
        "try:\n        a, b = await f()\n    except ValueError:\n        pass",
    ] {
        assert_silent(body, &awaiting(body));
    }
    let body = "a, b = await f()";
    let files = [async_home(), user("b.py", IMPORT, &caller(body))];
    assert_silent("await outside an async function", &files);
    let files = [home(), user("b.py", IMPORT, &async_caller(body))];
    assert_silent("await of a plain function", &files);
}

#[test]
fn a_function_without_one_certain_result_is_silent() {
    let def = |body: &str| format!("def f(a=0):\n    {body}\n");
    let paths = "if a:\n        return 1\n    return 1, 2";
    for (what, old, new) in [
        ("other counts per path", def(paths), def(&format!("{paths}, 3"))),
        (
            "other counts per path now",
            def("return 1, 2"),
            def("if a:\n        return 1, 2\n    return 1, 2, 3"),
        ),
        ("generator", def("yield 1\n    return 1, 2"), def("yield 1\n    return 1, 2, 3")),
        ("decorated", format!("@pair\n{TWO}"), format!("@pair\n{THREE}")),
    ] {
        for (use_, head) in both_callers().iter().zip(["", "async "]) {
            let add = |text: &str| text.replace("def f", &format!("{head}def f"));
            // `return 1, 2` in an async generator is no valid Python, but parses.
            let files = [
                declares("a.py", &add(&old), &add(&new), ""),
                user("b.py", IMPORT, use_),
            ];
            assert_silent(&format!("{head}{what}"), &files);
        }
    }
    let [direct, awaited] = both_callers();
    for (what, old, new, use_) in [
        ("made async", TWO, ASYNC_THREE, &direct),
        ("made async, awaited", TWO, ASYNC_THREE, &awaited),
        ("made plain", ASYNC_TWO, THREE, &direct),
    ] {
        let files = [declares("a.py", old, new, ""), user("b.py", IMPORT, use_)];
        assert_silent(what, &files);
    }
    // The `await` raises before the unpacking: `check_await_sync_python.rs`.
    let files = [
        declares("a.py", ASYNC_TWO, THREE, ""),
        user("b.py", IMPORT, &awaited),
    ];
    for side in SIDES {
        let found = check_files(&files, side);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].message.contains("made `f` a plain function"));
    }
}

#[test]
fn a_merge_that_breaks_nothing_new_is_silent() {
    let homes: [fn() -> File; 2] = [home, async_home];
    for (home, use_) in homes.into_iter().zip(both_callers()) {
        let import = format!("{IMPORT}{PADS}");
        let calls = format!("{import}{use_}");
        let more = format!("import os\n{calls}");
        for (what, b) in [
            ("only the changing side", file("b.py", &import, &calls, &import)),
            ("both sides", file("b.py", &import, &calls, &calls)),
            ("an old use", file("b.py", &calls, &calls, &calls)),
            ("an old use, edited file", file("b.py", &calls, &calls, &more)),
        ] {
            assert_silent(what, &[home(), b]);
        }
        let a = home();
        let one = file("a.py", &a.base, &format!("{}{use_}", a.changing), &a.base);
        assert_silent("one side did both", &[one]);
        let both = file("a.py", &a.base, &a.changing, &a.changing);
        assert_silent("both changed it", &[both, user("b.py", IMPORT, &use_)]);
        let moved = [
            home(),
            file("b.py", &calls, &calls, &import),
            file("c.py", "", "", &calls),
        ];
        assert_silent("moved", &moved);
    }
}

#[test]
fn an_old_unpacking_in_another_form_is_silent() {
    let with = |body: &str| format!("{IMPORT}{PADS}{}", caller(body));
    let plain = "r = f()\n    a, b = r";
    for old in [
        "a, b = f()",
        // Uncertain, but as broken before.
        "r = f()\n    print(r)\n    a, b = r",
        "r = s = f()\n    a, b = r",
        "r = f() or d\n    a, b = r",
        "g(r := f())\n    a, b = r",
        "if d:\n        r = f()\n    a, b = r",
    ] {
        let (old, new) = (with(old), with(plain));
        assert_silent(&old, &[home(), file("b.py", &old, &old, &new)]);
        // To another file.
        let import = format!("{IMPORT}{PADS}");
        let files = [
            home(),
            file("b.py", &old, &old, &import),
            file("c.py", "", "", &new),
        ];
        assert_silent(&format!("moved: {old}"), &files);
    }
    // And back.
    let (old, new) = (with(plain), with("a, b = f()"));
    assert_silent("made direct", &[home(), file("b.py", &old, &old, &new)]);
}

#[test]
fn odd_input_gives_no_finding_and_no_panic() {
    for (two, three, use_) in [
        (TWO, THREE, caller("r = f()\n    a, b = r")),
        (ASYNC_TWO, ASYNC_THREE, async_caller("a, b = await f()")),
    ] {
        let f = declares("a.py", two, three, &use_);
        for side in SIDES {
            let (ours, theirs, merged) = f.sides(side);
            let run = |base: &str, ours: &str, theirs: &str, merged: &str| {
                let found = check(Language::Python, base, ours, theirs, merged);
                let of_kind = |f: &&Finding| f.kind == FindingKind::ArityMismatch;
                found.iter().filter(of_kind).count()
            };
            assert_eq!(run(&f.base, ours, theirs, &merged), 1);
            for found in [
                run(&f.base, ours, theirs, &format!("{merged}(((")),
                run(&format!("{}(((", f.base), ours, theirs, &merged),
                run(&f.base, &format!("{ours}((("), theirs, &merged),
                run(&f.base, ours, &format!("{theirs}((("), &merged),
                run("", ours, theirs, &merged),
                run(&f.base, ours, theirs, ""),
                run("", "", "", ""),
            ] {
                assert_eq!(found, 0);
            }
        }
    }
}
