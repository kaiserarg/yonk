//! Bead yonk-rgukv: one side changes how many values a Python function
//! returns, the other adds an unpacking into the old number. Git merges both
//! cleanly and the result raises a `ValueError`. Every case checks git's own
//! merged text, with the changing side on either side. Bead yonk-1lp83.69: the
//! same for `a.f()` through a module and `k.f()` on a parameter `k: K`.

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
const K_TWO: &str = "class K:\n    def f(self):\n        return 1, 2\n";
const K_THREE: &str = "class K:\n    def f(self):\n        return 1, 2, 3\n";
const K_IMPORT: &str = "from a import K\n";
const IMPORT: &str = "from a import f\n";
const UNPACK: &str = "\n\nx, y = f()\n";

/// `git merge-file -p`, which must merge cleanly.
fn git_merge(base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "yonk-results-python-{}-{}",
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

/// `a.py`, whose `K.f` returns three values instead of two.
fn k_home() -> File {
    declares("a.py", K_TWO, K_THREE, "")
}

/// A function with the parameters `params` and the statement `body`.
fn takes(params: &str, body: &str) -> String {
    format!("\n\ndef use({params}):\n    {body}\n")
}

/// Both new forms with the statement `body`, which calls `CALL`: through the
/// module and on an instance.
fn both_forms(body: &str) -> [[File; 2]; 2] {
    let with = |call: &str| body.replace("CALL", call);
    let module = takes("d, g", &with("a.f()"));
    let method = takes("d, g, k: K", &with("k.f()"));
    [
        [home(), user("b.py", "import a\n", &module)],
        [k_home(), user("b.py", K_IMPORT, &method)],
    ]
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

#[test]
fn the_smallest_case_is_reported_once() {
    let use_ = "from a import f\n\nx, y = f()\n";
    let files = [
        file("a.py", TWO, THREE, TWO),
        file("b.py", "", "", use_), // New on the calling side.
    ];
    assert_broken("smallest", &files, "b.py", "`x, y = f()`");
}

#[test]
fn every_plain_tuple_is_counted() {
    let def = |body: &str| format!("def f(a=0):\n    {body}\n");
    let branches = |one: &str, two: &str| def(&format!("if a:\n        {one}\n    {two}"));
    for (what, before, after, values) in [
        ("fewer", "return 1, 2", "return 1", None),
        ("parentheses", "return (1, 2)", "return (1, 2, 3)", Some("3 values")),
        ("double", "return ((1, 2))", "return ((1, 2, 3))", Some("3 values")),
        ("trailing comma", "return (1, 2,)", "return (1, 2, 3)", Some("3 values")),
        ("one value", "return 1, 2", "return 1,", Some("1 value")),
        ("no values", "return 1, 2", "return ()", Some("0 values")),
        ("nested", "return (1, 2), 3", "return (1, 2), 3, 4", Some("3 values")),
        ("strings", "return ',', \"a,\"", "return ',', \"a,\", 1", Some("3 values")),
        (
            "lines and comments",
            "return (\n        1,  # a, b\n        2,\n    )",
            "return (\n        1,  # a, b\n        # c, d\n        2,\n        3,  # e\n    )",
            Some("3 values"),
        ),
        ("continued", "return 1, \\\n        2", "return 1, \\\n        2, 3", Some("3 values")),
        (
            "an inner function",
            "def g():\n        return 1\n    return g(), lambda: 1",
            "def g():\n        yield 1\n    return g(), lambda: 1, 2",
            Some("3 values"),
        ),
    ] {
        let files = [
            declares("a.py", &def(before), &def(after), ""),
            user("b.py", IMPORT, UNPACK),
        ];
        match values {
            Some(values) => assert_finding(what, &files, "b.py", "f", values, "`x, y = f()`"),
            None => assert_silent(what, &files), // Not a tuple any more.
        }
    }
    let files = [
        declares(
            "a.py",
            &branches("return 1, 2", "return (3, 4)"),
            &branches("return 1, 2, 3", "return (3, 4, 5)"),
            "",
        ),
        user("b.py", IMPORT, UNPACK),
    ];
    assert_broken("several returns", &files, "b.py", "`x, y = f()`");

    let files = [
        declares("a.py", THREE, TWO, ""),
        user("b.py", IMPORT, "\n\nx, y, z = f()\n"),
    ];
    assert_finding("3 to 2", &files, "b.py", "f", "2 values", "`x, y, z = f()`");

    let files = [
        declares("a.py", &def("return 1,"), &def("return 1, 2"), ""),
        user("b.py", IMPORT, "\n\n(\n    x,\n) = f()\n"),
    ];
    let added = "an unpacking into 1 value";
    assert_finding("1 to 2", &files, "b.py", "f", "2 values", added);
}

#[test]
fn every_unpacking_into_the_old_number_is_reported() {
    for body in [
        "x, y = f()",
        "x, y = f(d, g=1)",
        "(x, y) = f()",
        "[x, y] = f()",
        "x, y = (f())",
        "x, y, = f()",
        "x, (y, z) = f()",
        "x, (y, *z) = f()",
        "d.x, d[0] = f()",
    ] {
        assert_broken(body, &using(body), "b.py", &format!("`{body}`"));
    }
    for (body, added) in [
        ("z = x, y = f()", "`x, y = f()`"),
        ("x, y = f()  # now", "`x, y = f()`"),
        ("(\n        x,  # a\n        y,\n    ) = f()", "an unpacking into 2 values"),
        ("x, y = f('`')", "an unpacking into 2 values"),
        (
            "x, y = f('a long argument that makes the statement too long to quote')",
            "an unpacking into 2 values",
        ),
        (
            "try:\n        x, y = f()\n    except KeyError:\n        pass",
            "`x, y = f()`",
        ),
        ("with d:\n        x, y = f()", "`x, y = f()`"),
    ] {
        assert_broken(body, &using(body), "b.py", added);
    }
}

#[test]
fn every_way_to_reach_the_function_is_reported() {
    let quote = "`x, y = f()`";
    let same = declares("a.py", TWO, THREE, UNPACK);
    assert_broken("same file", &[same], "a.py", quote);

    for (at, path, import) in [
        ("pkg/a.py", "pkg/b.py", "from .a import f\n"),
        ("pkg/a.py", "pkg/sub/b.py", "from ..a import f\n"),
        ("src/pkg/a.py", "tests/b.py", "from pkg.a import f\n"),
        ("pkg/__init__.py", "b.py", "from pkg import f\n"),
        ("a.py", "b.py", "from a import (\n    f,\n    other,\n)\n"),
    ] {
        let files = [declares(at, TWO, THREE, ""), user(path, import, UNPACK)];
        assert_broken(import, &files, path, quote);
    }

    let late = "\n\ndef use():\n    from a import f\n\n    x, y = f()\n";
    let files = [home(), user("b.py", "import os\n", late)];
    assert_broken("import in a function", &files, "b.py", quote);
}

#[test]
fn two_unpackings_in_a_file_are_one_finding() {
    let files = using("x, y = f()\n    d, g = f()");
    assert_broken("two", &files, "b.py", "2 unpackings into 2 values");

    // One of them only replaced an old one: which one is not known.
    let with = |tail: &str| format!("{IMPORT}{PADS}{tail}");
    let old = with(&caller("x, y = f()"));
    let new = with(&caller("d, g = f()\n    a, b = f()"));
    let files = [home(), file("b.py", &old, &old, &new)];
    assert_broken("reworded", &files, "b.py", "an unpacking into 2 values");

    let new = with(&caller("x, y = f()\n    a, b = f()"));
    let files = [home(), file("b.py", &old, &old, &new)];
    assert_broken("one more", &files, "b.py", "`a, b = f()`");
}

#[test]
fn each_calling_file_gets_its_own_finding() {
    let files = [
        home(),
        user("b.py", IMPORT, UNPACK),
        user("c.py", IMPORT, UNPACK),
    ];
    for side in SIDES {
        let found = check_files(&files, side);
        let paths: Vec<_> = found.iter().filter_map(|f| f.path.as_deref()).collect();
        assert_eq!(paths, ["b.py", "c.py"], "{found:?}");
    }
}

#[test]
fn names_that_are_not_ascii_are_read() {
    let name = |text: &str| text.replace("f()", "größe()").replace("import f", "import größe");
    let files = [
        declares("a.py", &name(TWO), &name(THREE), ""),
        user("b.py", &name(IMPORT), &caller("höhe, é = größe()")),
    ];
    let quote = "`höhe, é = größe()`";
    assert_finding("umlauts", &files, "b.py", "größe", "3 values", quote);
}

#[test]
fn a_use_that_may_work_with_the_new_number_is_silent() {
    for body in [
        "x, *y = f()",
        "x, y, *z = f()",
        "*x, y = f()",
        "(x, *y) = f()",
        "x, y, z = f()",
        "x = f()",
        "x = f()\n    d, g = x",
        "x, y = f()[:2]",
        "x, y = g(f())",
        "x, y = f(), 1",
        "x, y = f",
        "x, y = f() or d",
        "f()",
        "return f()",
        "try:\n        x, y = f()\n    except ValueError:\n        x, y, z = f()",
        "try:\n        x, y = f()\n    except (KeyError, ValueError):\n        pass",
        "try:\n        x, y = f()\n    except Exception as e:\n        pass",
        "try:\n        x, y = f()\n    except BaseException:\n        pass",
        "try:\n        x, y = f()\n    except:\n        pass",
        "try:\n        if d:\n            x, y = f()\n    except:  # any\n        pass",
        "with pytest.raises(ValueError):\n        x, y = f()",
        "with suppress(Exception):\n        x, y = f()",
    ] {
        assert_silent(body, &using(body));
    }
}

#[test]
fn a_function_without_one_certain_number_of_values_is_silent() {
    let def = |body: &str| format!("def f(a=0):\n    {body}\n");
    // In base, on the changing side, or both.
    for (old, new) in [
        ("if a:\n        return 1\n    return 1, 2", "if a:\n        return 1\n    return 1, 2, 3"),
        ("if a:\n        return 1, 2, 3\n    return 1, 2", "if a:\n        return 1, 2, 3, 4\n    return 1, 2"),
        ("if a:\n        return\n    return 1, 2", "if a:\n        return\n    return 1, 2, 3"),
        ("return (1, 2) if a else (3, 4)", "return (1, 2, 3) if a else (3, 4, 5)"),
        ("return *a, 1", "return *a, 1, 2"),
        ("return (*a, 1)", "return (*a, 1, 2)"),
        ("return (*a), 1", "return (*a), 1, 2"),
        ("return [1, 2]", "return [1, 2, 3]"),
        ("return (1, 2) + a", "return (1, 2, 3) + a"),
        ("yield 1\n    return 1, 2", "yield 1\n    return 1, 2, 3"),
        ("a = yield\n    return 1, 2", "a = yield\n    return 1, 2, 3"),
        ("yield from a\n    return 1, 2", "yield from a\n    return 1, 2, 3"),
        ("return 1, (yield)", "return 1, 2, (yield)"),
    ] {
        let (old, new) = (def(old), def(new));
        for (before, after) in [
            (&old, &new),
            (&old, &def("return 1, 2, 3")),
            (&def("return 1, 2"), &new),
        ] {
            let files = [
                declares("a.py", before, after, ""),
                user("b.py", IMPORT, UNPACK),
            ];
            assert_silent(&format!("{before}{after}"), &files);
        }
    }
    for old in ["return a", "return g(1, 2)", "return", "pass"] {
        let files = [
            declares("a.py", &def(old), &def("return 1, 2, 3"), ""),
            user("b.py", IMPORT, UNPACK),
        ];
        assert_silent(old, &files);
    }
}

#[test]
fn a_function_that_may_be_something_else_is_silent() {
    let twice = "\n\ndef f():\n    return 1, 2\n";
    let nest = |head: &str, def: &str| format!("{head}\n    {}", def.replace("\n ", "\n     "));
    let both = |change: &dyn Fn(&str) -> String| (change(TWO), change(THREE));
    for (what, (before, after)) in [
        ("decorated", both(&|d| format!("@pair\n{d}"))),
        ("decorated by the changing side", (TWO.into(), format!("@pair\n{THREE}"))),
        ("no longer decorated", (format!("@pair\n{TWO}"), THREE.into())),
        ("async", both(&|d| format!("async {d}"))),
        ("made async", (TWO.into(), format!("async {THREE}"))),
        ("defined twice", both(&|d| format!("{d}{twice}"))),
        ("under an if", both(&|d| nest("if x:", d))),
        ("wrapped", both(&|d| format!("{d}\n\nf = wrap(f)\n"))),
        (
            "wrapped by the changing side",
            (TWO.into(), format!("{THREE}\n\nf = wrap(f)\n")),
        ),
        (
            "replaced through globals",
            both(&|d| format!("{d}\n\nglobals()['f'] = wrap(f)\n")),
        ),
        ("a method", both(&|d| nest("class K:", &d.replace("()", "(self)")))),
    ] {
        let files = [
            declares("a.py", &before, &after, ""),
            user("b.py", IMPORT, UNPACK),
        ];
        assert_silent(what, &files);
        assert_silent(what, &[declares("a.py", &before, &after, UNPACK)]);
    }

    let files = [
        declares("a.py", TWO, THREE, "\n\nf = wrap(f)\n"),
        user("b.py", IMPORT, UNPACK),
    ];
    assert_silent("wrapped by the calling side", &files);
}

#[test]
fn a_name_that_may_mean_something_else_is_silent() {
    let unpack = || UNPACK.to_string();
    for (what, head, added) in [
        ("no import", "import os\n", unpack()),
        ("another module", "from c import f\n", unpack()),
        ("star import", "from a import *\n", unpack()),
        ("star import beside it", "from a import f\nfrom c import *\n", unpack()),
        ("two imports", "from a import f\nfrom c import f\n", unpack()),
        ("alias", "from a import f as h\n", "\n\nx, y = h()\n".into()),
        ("another name's alias", "from a import other as f\n", unpack()),
        ("under a try", "try:\n    from a import f\nexcept ImportError:\n    pass\n", unpack()),
        ("under an if", "if FAST:\n    from a import f\n", unpack()),
        ("in a class", "class K:\n    from a import f\n", unpack()),
        ("in another function", "def other():\n    from a import f\n\n    f()\n", unpack()),
        ("parameter", IMPORT, "\n\ndef use(f):\n    x, y = f()\n".into()),
        ("local", IMPORT, caller("f = g\n    x, y = f()")),
        ("loop variable", IMPORT, caller("for f in d:\n        x, y = f()")),
        (
            "nested def",
            IMPORT,
            caller("def f():\n        return 1, 2\n\n    x, y = f()"),
        ),
        ("wrapped in the calling file", "from a import f\n\nf = wrap(f)\n", unpack()),
        ("attribute replaced", "import a\nfrom a import f\n\na.f = fake\n", unpack()),
        ("patch", "from unittest.mock import patch\nfrom a import f\n", unpack()),
        ("setattr", IMPORT, caller("g.setattr('a.f', d)\n    x, y = f()")),
        ("exec", "from a import f\n\nexec(CODE)\n", unpack()),
    ] {
        assert_silent(what, &[home(), user("b.py", head, &added)]);
    }

    let files = [
        home(),
        user("a/__init__.py", "import os\n", ""),
        user("b.py", IMPORT, UNPACK),
    ];
    assert_silent("a.py and a/__init__.py", &files);

    let sibling = declares("pkg/a.py", TWO, THREE, "");
    let files = [sibling, user("pkg/b.py", IMPORT, UNPACK)];
    assert_silent("a sibling only a script can import", &files);
}

#[test]
fn a_file_that_cannot_be_read_and_may_replace_the_function_is_silent() {
    for (tail, count) in [("patch('a.f')", 0), ("patch('a.g')", 1), ("f()", 1)] {
        let files = [home(), user("b.py", IMPORT, UNPACK)];
        for side in SIDES {
            let sides: Vec<_> = files.iter().map(|f| f.sides(side)).collect();
            let mut versions: Vec<FileVersions> = files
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
            versions.push(FileVersions {
                path: "run.unknown",
                base: "",
                ours: tail,
                theirs: "",
                merged: tail,
            });
            let found = check_merge(&versions);
            assert_eq!(found.len(), count, "{tail} ({side:?}): {found:?}");
        }
    }
}

#[test]
fn a_merge_that_breaks_nothing_new_is_silent() {
    let with = |head: &str, tail: &str| format!("{head}{PADS}{tail}");
    let import = with(IMPORT, "");
    let calls = with(IMPORT, UNPACK);
    let more = format!("import os\n{calls}");
    for (what, b) in [
        ("only the changing side calls", file("b.py", &import, &calls, &import)),
        ("both sides call", file("b.py", &import, &calls, &calls)),
        ("an old call", file("b.py", &calls, &calls, &calls)),
        ("an old call, edited file", file("b.py", &calls, &calls, &more)),
        ("the right number", user("b.py", IMPORT, "\n\nx, y, z = f()\n")),
    ] {
        assert_silent(what, &[home(), b]);
    }
    let two = "\n\nother()\n";
    let four = "def f():\n    return 3, 4\n";
    for (what, a) in [
        ("three before", declares("a.py", THREE, THREE, two)),
        ("same number", declares("a.py", TWO, four, two)),
        ("both changed it", file("a.py", TWO, THREE, THREE)),
        ("back to two", declares("a.py", THREE, TWO, two)),
    ] {
        assert_silent(what, &[a, user("b.py", IMPORT, UNPACK)]);
    }
    let one = file("a.py", TWO, &with(THREE, UNPACK), TWO);
    assert_silent("one side did both", &[one]);
}

/// `a.py`, a `b.py` that starts with `head` and loses its unpacking on the
/// calling side, and a new `c.py` with the statements `body` there.
fn moving(head: &str, body: &str) -> [File; 3] {
    let old = format!("{head}{PADS}{UNPACK}");
    [
        home(),
        file("b.py", &old, &old, &format!("{head}{PADS}")),
        file("c.py", "", "", &format!("{IMPORT}{}", caller(body))),
    ]
}

#[test]
fn an_unpacking_that_only_moved_to_another_file_is_silent() {
    assert_silent("moved", &moving(IMPORT, "x, y = f()"));

    // One of the two in `c.py` is new.
    let two = "x, y = f()\n    d, g = f()";
    let added = "2 unpackings into 2 values";
    assert_broken("moved and new", &moving(IMPORT, two), "c.py", added);

    // Unknown how many `b.py` had.
    let patch = format!("from unittest.mock import patch\n{IMPORT}");
    assert_silent("moved from an unsure file", &moving(&patch, two));
}

#[test]
fn odd_input_gives_no_finding_and_no_panic() {
    let f = declares("a.py", TWO, THREE, UNPACK);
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
        let broken = format!("{UNPACK}\ndef (((\n");
        let found = check_files(&[home(), user("b.py", IMPORT, &broken)], side);
        assert!(found.is_empty(), "{found:?}");
    }
}

#[test]
fn the_smallest_module_and_method_cases_are_reported() {
    let caller = "import a\n\nx, y = a.f()\n";
    let files = [file("a.py", TWO, THREE, TWO), file("u.py", "u = 0\n", "u = 0\n", caller)];
    assert_broken("py-results-module", &files, "u.py", "`x, y = a.f()`");

    let caller = "from a import K\n\n\ndef g(k: K):\n    x, y = k.f()\n    return x + y\n";
    let files = [
        file("a.py", K_TWO, K_THREE, K_TWO),
        file("u.py", "u = 0\n", "u = 0\n", caller),
    ];
    assert_finding("py-results-method", &files, "u.py", "K.f", "3 values", "`x, y = k.f()`");
}

#[test]
fn every_certain_module_is_reported() {
    for (at, head, call) in [
        ("a.py", "import a as m\n", "m.f()"),
        ("a.py", "import os, a\n", "a.f(1)"),
        ("p/a.py", "import p.a\n", "p.a.f()"),
        ("p/a.py", "import p.a as m\n", "m.f()"),
        ("src/p/a.py", "import p.a\n", "p.a.f()"),
        ("a/__init__.py", "import a\n", "a.f()"),
        // Other things of the same names.
        ("a.py", "import a\nfrom a import g\n\ng(a=1).a = 2\n", "a.f()"),
        ("a.py", "import a\n\n\ndef f():\n    return 1\n", "a.f()"),
    ] {
        let body = format!("x, y = {call}");
        let files = [declares(at, TWO, THREE, ""), user("b.py", head, &caller(&body))];
        assert_broken(head, &files, "b.py", &format!("`{body}`"));
    }
}

#[test]
fn every_certain_instance_is_reported() {
    let added = "`x, y = k.f()`";
    let same = takes("k: K", "x, y = k.f()");
    let files = [declares("a.py", K_TWO, K_THREE, &same)];
    assert_finding("same file", &files, "a.py", "K.f", "3 values", added);

    for (params, body) in [
        ("k: K = None", "x, y = k.f()"),
        ("d, *, k: K", "x, y = k.f()"),
        ("k: K, d: K | None, g: list[K]", "x, y = k.f()"),
        ("k: K", "print(k, d=k)\n    k.n = d.k\n    x, y = k.f()"),
        ("k: K", "d = K()\n    x, y = k.f()"),
    ] {
        let files = [k_home(), user("b.py", K_IMPORT, &takes(params, body))];
        assert_finding(params, &files, "b.py", "K.f", "3 values", added);
    }

    let class = |body: &str| format!("class K(object):\n    \"\"\"Has f.\"\"\"\n\n    n = 1\n\n{body}");
    let more = "\n    @property\n    def g(self):\n        return self.f()[0]\n";
    let body = |size: &str| class(&format!("    def f(self):\n        return {size}\n{more}"));
    let files = [
        declares("a.py", &body("1, 2"), &body("1, 2, 3"), ""),
        user("b.py", K_IMPORT, &takes("k: K", "x, y = k.f()")),
    ];
    assert_finding("a larger class", &files, "b.py", "K.f", "3 values", added);
}

#[test]
fn a_module_or_method_call_that_may_work_is_silent() {
    for body in [
        "x, *y = CALL",
        "x, y, z = CALL",
        "x = CALL",
        "CALL",
        "x, y = CALL[:2]",
        "try:\n        x, y = CALL\n    except ValueError:\n        pass",
        "try:\n        x, y = CALL\n    except:\n        pass",
        "with suppress(Exception):\n        x, y = CALL",
    ] {
        for files in both_forms(body) {
            assert_silent(body, &files);
        }
    }
    // The same helper does report the plain one.
    for (files, name) in both_forms("x, y = CALL").iter().zip(["f", "K.f"]) {
        assert_eq!(check_files(files, MergeSide::Ours).len(), 1, "{name}");
    }
}

#[test]
fn a_module_function_or_method_without_a_certain_size_is_silent() {
    let def = |head: &str, body: &str| format!("{head}def f(self=0):\n    {body}\n");
    let class = |def: &str| format!("class K:\n    {}\n", def.trim_end().replace('\n', "\n    "));
    for (what, head, old, new) in [
        (
            "different lengths",
            "",
            "if d:\n        return 1\n    return 1, 2",
            "if d:\n        return 1\n    return 1, 2, 3",
        ),
        (
            "different lengths now",
            "",
            "return 1, 2",
            "if d:\n        return 1, 2\n    return 1, 2, 3",
        ),
        ("decorated", "@pair\n", "return 1, 2", "return 1, 2, 3"),
        ("static", "@staticmethod\n", "return 1, 2", "return 1, 2, 3"),
        ("property", "@property\n", "return 1, 2", "return 1, 2, 3"),
        ("async", "async ", "return 1, 2", "return 1, 2, 3"),
        ("generator", "", "yield 1\n    return 1, 2", "yield 1\n    return 1, 2, 3"),
    ] {
        let (old, new) = (def(head, old), def(head, new));
        let files = [
            declares("a.py", &old, &new, ""),
            user("b.py", "import a\n", "\n\nx, y = a.f()\n"),
        ];
        assert_silent(what, &files);
        let files = [
            declares("a.py", &class(&old), &class(&new), ""),
            user("b.py", K_IMPORT, &takes("k: K", "x, y = k.f()")),
        ];
        assert_silent(what, &files);
    }
}

#[test]
fn a_module_that_may_be_something_else_is_silent() {
    let body = "x, y = a.f()";
    for (what, head, added) in [
        ("parameter", "import a\n", takes("a", body)),
        ("another parameter", "import a\n\n\ndef other(a):\n    pass\n", takes("d", body)),
        ("local", "import a\n", takes("d", &format!("a = d\n    {body}"))),
        ("rebound", "import a\n\na = other\n", takes("d", body)),
        ("passed on", "import a\n\nwrap(a)\n", takes("d", body)),
        ("second import", "import a\nimport c as a\n", takes("d", body)),
        ("second from import", "import a\nfrom c import a\n", takes("d", body)),
        ("another module", "import c as a\n", takes("d", body)),
        ("from a package", "from pkg import a\n", takes("d", body)),
        ("no import", "import os\n", takes("d", body)),
        (
            "under a try",
            "try:\n    import a\nexcept ImportError:\n    pass\n",
            takes("d", body),
        ),
        ("in a function", "import os\n", takes("d", &format!("import a\n    {body}"))),
        ("replaced", "import a\n\na.f = fake\n", takes("d", body)),
        ("setattr", "import a\n\nsetattr(a, 'f', fake)\n", takes("d", body)),
        ("an attribute", "import a\n", takes("d", "x, y = d.a.f()")),
        ("star import", "import a\nfrom c import *\n", takes("d", body)),
    ] {
        assert_silent(what, &[home(), user("b.py", head, &added)]);
    }

    let body = takes("d", "x, y = p.a.f()");
    let init = |text: &str| user("p/__init__.py", text, "");
    let nested = || declares("p/a.py", TWO, THREE, "");
    let files = [nested(), init("from c import a\n"), user("b.py", "import p.a\n", &body)];
    assert_silent("the package binds the name", &files);
    let files = [nested(), user("b.py", "import p.a\n\np.a = fake\n", &body)];
    assert_silent("the submodule is replaced", &files);
    let files = [nested(), user("b.py", "import p.a\n", &takes("d", "x, y = a.f()"))];
    assert_silent("only the last name", &files);
}

#[test]
fn a_receiver_that_may_be_something_else_is_silent() {
    let body = "x, y = k.f()";
    for params in [
        "k", "k=None", "k: \"K\"", "k: K | None", "k: Optional[K]", "k: a.K", "k: J", "*k: K",
        "**k: K", "d: K",
    ] {
        let files = [k_home(), user("b.py", K_IMPORT, &takes(params, body))];
        assert_silent(params, &files);
    }
    for text in [
        "k = d\n    x, y = k.f()",
        "x, y = k.f()\n    k = d",
        "k, y = k.f()",
        "for k in d:\n        x, y = k.f()",
        "with d as k:\n        x, y = k.f()",
        "del k\n    x, y = k.f()",
        "j = k\n    x, y = k.f()",
        "def g():\n        x, y = k.f()",
        "class C:\n        x, y = k.f()",
        "x, y = k.k.f()",
        "x, y = K().f()",
        "d = K()\n    x, y = d.f()",
    ] {
        let files = [k_home(), user("b.py", K_IMPORT, &takes("k: K, d", text))];
        assert_silent(text, &files);
    }
    let use_ = || takes("k: K", body);
    for (what, head, added) in [
        ("another class", "from c import K\n", use_()),
        ("its own class", "class K:\n    pass\n", use_()),
        ("no import", "import os\n", use_()),
        ("star import", "from a import *\n", use_()),
        ("star import beside it", "from a import K\nfrom c import *\n", use_()),
        ("two imports", "from a import K\nfrom c import K\n", use_()),
        ("another name's alias", "from a import J as K\n", use_()),
        ("aliased", "from a import K as B\n", takes("k: B", body)),
        ("under an if", "if FAST:\n    from a import K\n", use_()),
        ("rebound", "from a import K\n\nK = wrap(K)\n", use_()),
        ("another name", "from a import K\n\nB = K\n", use_()),
        ("type parameter", K_IMPORT, use_().replace("use(", "use[K](")),
        ("replaced on the class", "from a import K\n\nK.f = fake\n", use_()),
        ("replaced on it", K_IMPORT, takes("k: K", "k.f = fake\n    x, y = k.f()")),
        ("setattr", K_IMPORT, takes("k: K", "setattr(k, 'f', d)\n    x, y = k.f()")),
        ("another class for it", K_IMPORT, takes("k: K", "k.__class__ = d\n    x, y = k.f()")),
        ("subclass", "from a import K\n\n\nclass S(K):\n    pass\n", use_()),
    ] {
        assert_silent(what, &[k_home(), user("b.py", head, &added)]);
    }
}

#[test]
fn a_class_that_may_run_another_method_is_silent() {
    let use_ = || user("b.py", K_IMPORT, &takes("k: K", "x, y = k.f()"));
    let change = |change: &dyn Fn(&str) -> String| (change(K_TWO), change(K_THREE));
    let head = |line: &str| change(&|k: &str| k.replace("class K:", line));
    let tail = |text: &str| change(&|k: &str| format!("{k}{text}"));
    for (what, (before, after)) in [
        ("class decorator", head("@wrap\nclass K:")),
        ("metaclass", head("class K(metaclass=M):")),
        ("base class", head("class K(Base):")),
        ("generic", head("class K(Generic[T]):")),
        ("rebound in the class", tail("\n    f = wrap(f)\n")),
        ("deleted in the class", tail("\n    del f\n")),
        ("used by a decorator", tail("\n    @f.register\n    def h(self):\n        pass\n")),
        ("__new__", tail("\n    def __new__(cls):\n        return d\n")),
        ("__getattribute__", tail("\n    def __getattribute__(self, n):\n        return d\n")),
        ("replaced on self", tail("\n    def __init__(self):\n        self.f = d\n")),
        ("subclass", tail("\n\nclass S(K):\n    pass\n")),
        ("wrapped", tail("\n\nK = wrap(K)\n")),
        ("in a class", change(&|k| format!("class O:\n    {}\n", k.trim_end().replace('\n', "\n    ")))),
        ("defined twice", tail("\n    def f(self):\n        return 1, 2\n")),
    ] {
        assert_silent(what, &[declares("a.py", &before, &after, ""), use_()]);
    }

    let third = |text: &str| [k_home(), use_(), user("c.py", "import os\n", text)];
    for text in [
        "\nfrom a import K\n\n\nclass S(K):\n    pass\n",
        "\nimport a\n\n\nclass S(a.K):\n    pass\n",
        "\nfrom a import K as B\n\n\nclass S(B):\n    pass\n",
        "\nfrom a import K\n\nS = type('S', (K,), {})\n",
        "\nfrom a import K\n\nB = K\n",
        "\nmake().f = fake\n",
        "\npatch('a.K.f', fake)\n",
    ] {
        assert_silent(text, &third(text));
    }
    let files = third("\nfrom a import K\n\n\ndef h(k: K):\n    return K()\n");
    assert_finding("a harmless file", &files, "b.py", "K.f", "3 values", "`x, y = k.f()`");
}

#[test]
fn a_module_or_method_merge_that_breaks_nothing_new_is_silent() {
    let with = |head: &str, tail: &str| format!("{head}{PADS}{tail}");
    let module = ("import a\n", "\n\nx, y = a.f()\n".to_string());
    let method = (K_IMPORT, takes("k: K", "x, y = k.f()"));
    let homes: [fn() -> File; 2] = [home, k_home];
    for (home, (head, call)) in homes.into_iter().zip([module, method]) {
        let import = with(head, "");
        let calls = with(head, &call);
        let more = format!("import os\n{calls}");
        for (what, b) in [
            ("only the changing side", file("b.py", &import, &calls, &import)),
            ("both sides call", file("b.py", &import, &calls, &calls)),
            ("an old call", file("b.py", &calls, &calls, &calls)),
            ("an old call, edited file", file("b.py", &calls, &calls, &more)),
        ] {
            assert_silent(what, &[home(), b]);
        }
        let moved = [
            home(),
            file("b.py", &calls, &calls, &import),
            file("c.py", "", "", &calls),
        ];
        assert_silent("moved", &moved);
        // Both sides changed the function.
        let a = home();
        let both = file("a.py", &a.base, &a.changing, &a.changing);
        assert_silent("both changed it", &[both, user("b.py", head, &call)]);
    }
}

#[test]
fn an_old_use_that_only_became_certain_is_silent() {
    let method = |params: &str, more: &str| {
        let body = format!("x, y = k.f(){more}");
        format!("{K_IMPORT}{PADS}{}", takes(params, &body))
    };
    let old = method("k, z", "");
    for (what, new) in [
        ("annotated", method("k: K, z", "")),
        ("annotated, and an unrelated use", method("k: K, z", "\n    d, e = z.f()")),
    ] {
        assert_silent(what, &[k_home(), file("b.py", &old, &old, &new)]);
    }

    let module = |import: &str| format!("{import}{PADS}\n\nx, y = a.f()\n");
    let old = module("from pkg import a\n");
    let files = [home(), file("b.py", &old, &old, &module("import a\n"))];
    assert_silent("another import", &files);

    // An unrelated old use doesn't hide a new one.
    let old = format!("import a\n{PADS}{}", takes("z", "d, e = z.f()"));
    let new = format!("{old}\n\nx, y = a.f()\n");
    let files = [home(), file("b.py", &old, &old, &new)];
    assert_broken("beside an unrelated use", &files, "b.py", "`x, y = a.f()`");
}

#[test]
fn a_method_in_odd_input_gives_no_finding_and_no_panic() {
    let f = declares("a.py", K_TWO, K_THREE, &takes("k: K", "x, y = k.f()"));
    for side in SIDES {
        let (ours, theirs, merged) = f.sides(side);
        let run = |base: &str, ours: &str, theirs: &str, merged: &str| {
            let found = check(Language::Python, base, ours, theirs, merged);
            found.iter().filter(|f| f.kind == FindingKind::ArityMismatch).count()
        };
        assert_eq!(run(&f.base, ours, theirs, &merged), 1);
        for found in [
            run(&f.base, ours, theirs, &format!("{merged}(((")),
            run(&format!("{}(((", f.base), ours, theirs, &merged),
            run(&f.base, &format!("{ours}((("), theirs, &merged),
            run(&f.base, ours, &format!("{theirs}((("), &merged),
            run("", ours, theirs, &merged),
            run(&f.base, ours, theirs, ""),
        ] {
            assert_eq!(found, 0);
        }
        // A third file that names the class can't be read.
        let broken = "\nfrom a import K\n\nclass S(((\n";
        let files = [
            k_home(),
            user("b.py", K_IMPORT, &takes("k: K", "x, y = k.f()")),
            user("c.py", "import os\n", broken),
        ];
        let found = check_files(&files, side);
        assert!(found.is_empty(), "{found:?}");
    }
}
