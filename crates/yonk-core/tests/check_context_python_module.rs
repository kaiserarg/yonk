//! Bead yonk-1lp83.280: as in `check_context_python.rs`, but the new `with`
//! reaches the function through its module: `with a.lock():`. Every case checks
//! git's own merged text, with the changing side on either side.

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

const HEAD: &str = "from contextlib import contextmanager\n\n";
const MANAGER: &str = "@contextmanager\ndef lock():\n    yield 1\n";
const PLAIN: &str = "def lock():\n    return 1\n";
const IMPORT: &str = "import a\n";
/// Its `with` is on the fifth line of what is appended.
const WITH: &str = "\n\ndef use(p):\n    with a.lock() as x:\n        return x\n";

/// `git merge-file -p`, which must merge cleanly.
fn git_merge(base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "yonk-context-python-module-{}-{}",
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

/// One file: base, the side that drops the decorator, the side that adds the
/// `with`.
struct File {
    path: &'static str,
    base: String,
    dropping: String,
    using: String,
}

fn file(path: &'static str, base: &str, dropping: &str, using: &str) -> File {
    File {
        path,
        base: base.to_string(),
        dropping: dropping.to_string(),
        using: using.to_string(),
    }
}

/// `a.py`, where one side turns `before` into `after` and the other appends
/// `added`.
fn declares(before: &str, after: &str, added: &str) -> File {
    file(
        "a.py",
        &format!("{HEAD}{before}{PADS}"),
        &format!("{HEAD}{after}{PADS}"),
        &format!("{HEAD}{before}{PADS}{added}"),
    )
}

/// `a.py`, whose `lock` loses its decorator.
fn home() -> File {
    declares(MANAGER, PLAIN, "")
}

/// A file with `base`, to which only the other side adds `added`.
fn user(path: &'static str, base: &str, added: &str) -> File {
    file(path, base, base, &format!("{base}{added}"))
}

/// `a.py`, and a `b.py` that imports it and gets `added`.
fn using(added: &str) -> [File; 2] {
    [home(), user("b.py", IMPORT, added)]
}

impl File {
    /// ours, theirs and git's merge, with `side` the dropping one.
    fn sides(&self, side: MergeSide) -> (&str, &str, String) {
        let (ours, theirs) = match side {
            MergeSide::Ours => (&self.dropping, &self.using),
            MergeSide::Theirs => (&self.using, &self.dropping),
        };
        (ours, theirs, git_merge(&self.base, ours, theirs))
    }
}

/// The findings, once every version of every file is known to parse.
fn check_files(what: &str, files: &[File], side: MergeSide) -> Vec<Finding> {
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
    for v in &versions {
        for text in [v.base, v.ours, v.theirs, v.merged] {
            let parsed = parse_entities(Language::Python, text);
            assert!(parsed.is_ok(), "{what}:\n{text}");
        }
    }
    check_merge(&versions)
}

/// Exactly one finding, in the file at `path`, in both orders. `place` is like
/// `line 4`.
fn assert_broken(what: &str, files: &[File], path: &str, place: &str) {
    let changed = "dropped `@contextmanager` from `lock`";
    assert_reported(
        what,
        files,
        path,
        changed,
        &format!("`with lock()` on {place}"),
    );
}

/// The same, for a side that `changed` the function and one that `added` a use.
fn assert_reported(what: &str, files: &[File], path: &str, changed: &str, added: &str) {
    for side in SIDES {
        let found = check_files(what, files, side);
        assert_eq!(found.len(), 1, "{what} ({side:?}): {found:?}");
        let f = &found[0];
        // Any kind but `BothEdited` makes `yonk check` exit 2.
        assert_eq!(f.kind, FindingKind::ArityMismatch, "{what}");
        assert_eq!(f.symbol, "lock", "{what}");
        assert_eq!(f.side, Some(side), "{what}");
        assert_eq!(f.path.as_deref(), Some(path), "{what}");
        let (made, other) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let message = format!("{made} {changed}, but {other} added {added}, where it raises");
        assert_eq!(f.message, message, "{what}");
    }
}

/// No finding in either order.
fn assert_silent(what: &str, files: &[File]) {
    for side in SIDES {
        let found = check_files(what, files, side);
        assert!(found.is_empty(), "{what} ({side:?}): {found:?}");
    }
}

/// The files of the bead, whose `a.py` turns into `after`.
fn smallest(after: &str) -> [File; 3] {
    let a = format!("{HEAD}{MANAGER}");
    let main = "import b\nb.z()\n";
    [
        file("a.py", &a, after, &a),
        file(
            "b.py",
            "def z():\n    return 0\n",
            "def z():\n    return 0\n",
            "import a\n\ndef z():\n    with a.lock():\n        return 1\n",
        ),
        file("main.py", main, main, main),
    ]
}

#[test]
fn the_smallest_cases_are_reported_once() {
    for after in [PLAIN, "def lock():\n    yield 1\n"] {
        assert_broken(after, &smallest(after), "b.py", "line 4");
    }
}

#[test]
fn every_import_of_the_module_is_reported() {
    let as_m = WITH.replace("a.lock", "m.lock");
    let twice = format!("{WITH}{}", WITH.replace("use", "use2"));
    for (what, base, added, place) in [
        ("alias", "import a as m\n", as_m.as_str(), "line 5"),
        ("two modules", "import os, a\n", WITH, "line 5"),
        (
            "both imports",
            "import a\nfrom a import lock\n",
            WITH,
            "line 6",
        ),
        (
            "own function",
            "import a\n\n\ndef lock():\n    return open(p)\n",
            WITH,
            "line 9",
        ),
        (
            "read elsewhere",
            "import a\n\nprint(a, a.x)\n",
            WITH,
            "line 7",
        ),
        ("handed on", "import a\n\nprint(a.lock)\n", WITH, "line 7"),
        (
            "attribute of that name",
            "import a\n\nx.a = 1\n",
            WITH,
            "line 7",
        ),
        ("two", IMPORT, twice.as_str(), "lines 5 and 10"),
    ] {
        assert_broken(what, &[home(), user("b.py", base, added)], "b.py", place);
    }

    let mixed = format!(
        "{WITH}{}",
        WITH.replace("use", "use2").replace("a.lock", "lock")
    );
    let files = [
        home(),
        user("b.py", "import a\nfrom a import lock\n", &mixed),
    ];
    assert_broken("one of each", &files, "b.py", "lines 6 and 11");

    let mut a = home();
    a.path = "a/__init__.py";
    let files = [a, user("b.py", IMPORT, WITH)];
    assert_broken("a package that defines it", &files, "b.py", "line 5");
}

#[test]
fn a_change_to_the_other_kind_is_reported() {
    let sync = format!("{HEAD}{MANAGER}{PADS}");
    let other = "from contextlib import asynccontextmanager\n\n\
                 @asynccontextmanager\nasync def lock():\n    yield 1\n";
    let other = format!("{other}{PADS}");
    let async_with = "\n\nasync def use(p):\n    async with a.lock() as x:\n        return x\n";
    let b = || user("b.py", IMPORT, WITH);
    assert_reported(
        "to async",
        &[file("a.py", &sync, &other, &sync), b()],
        "b.py",
        "changed `lock` from `@contextmanager` to `@asynccontextmanager`",
        "`with lock()` on line 5",
    );
    assert_reported(
        "to sync",
        &[
            file("a.py", &other, &sync, &other),
            user("b.py", IMPORT, async_with),
        ],
        "b.py",
        "changed `lock` from `@asynccontextmanager` to `@contextmanager`",
        "`async with lock()` on line 5",
    );
    assert_silent("right kind", &[file("a.py", &other, &sync, &other), b()]);
}

#[test]
fn a_function_that_may_still_give_a_manager_is_silent() {
    for (what, after) in [
        ("call", "def lock():\n    return make()\n"),
        ("variable", "def lock():\n    return held\n"),
        ("instance", "def lock():\n    return Lock()\n"),
        ("another decorator", "@other\ndef lock():\n    yield 1\n"),
        (
            "another decorator, plain",
            "@other\ndef lock():\n    return 1\n",
        ),
    ] {
        let files = [declares(MANAGER, after, ""), user("b.py", IMPORT, WITH)];
        assert_silent(what, &files);
    }
}

#[test]
fn a_module_name_that_is_bound_twice_is_silent() {
    let head = |head: &str| WITH.replace("    with", &format!("    {head}\n    with"));
    for (what, base, added) in [
        ("parameter", IMPORT, WITH.replace("(p)", "(a)")),
        ("default parameter", IMPORT, WITH.replace("(p)", "(a=1)")),
        ("typed parameter", IMPORT, WITH.replace("(p)", "(a: int)")),
        ("assignment", IMPORT, head("a = p")),
        ("walrus", IMPORT, head("print(a := p)")),
        ("loop", IMPORT, head("for a in p: pass")),
        ("comprehension", IMPORT, head("print([a for a in p])")),
        ("as", IMPORT, WITH.replace("as x", "as a")),
        ("global", IMPORT, head("global a")),
        ("deleted", IMPORT, head("del a")),
        ("second import", "import a\nimport a\n", WITH.to_string()),
        ("import in a function", IMPORT, head("import a")),
        ("submodule", "import a\nimport a.b\n", WITH.to_string()),
        (
            "alias of another",
            "import a\nimport c as a\n",
            WITH.to_string(),
        ),
        (
            "member of another",
            "import a\nfrom c import a\n",
            WITH.to_string(),
        ),
        (
            "only an alias of another",
            "import c as a\n",
            WITH.to_string(),
        ),
        (
            "star import",
            "import a\nfrom c import *\n",
            WITH.to_string(),
        ),
        (
            "function",
            "import a\n\n\ndef a():\n    pass\n",
            WITH.to_string(),
        ),
        (
            "class",
            "import a\n\n\nclass a:\n    pass\n",
            WITH.to_string(),
        ),
    ] {
        assert_silent(what, &[home(), user("b.py", base, &added)]);
    }
}

#[test]
fn a_package_that_may_bind_the_function_is_silent() {
    let at = |path| File { path, ..home() };
    let init = "from .a import lock\n";
    let with = |name: &str| WITH.replace("a.lock", &format!("{name}.lock"));
    let files = [
        at("pkg/a.py"),
        file("pkg/__init__.py", init, init, init),
        user("b.py", "import pkg\n", &with("pkg")),
    ];
    assert_silent("reexport", &files);

    let second = "\n\nif FAST:\n    from fast import lock\n";
    let (old, new) = (
        format!("{HEAD}{MANAGER}{PADS}{second}"),
        format!("{HEAD}{PLAIN}{PADS}{second}"),
    );
    let files = [
        file("a/__init__.py", &old, &new, &old),
        user("b.py", IMPORT, WITH),
    ];
    assert_silent("second binding", &files);

    let empty = "A = 1\n";
    let files = [
        home(),
        file("a/__init__.py", empty, empty, empty),
        user("b.py", IMPORT, WITH),
    ];
    assert_silent("module and package", &files);

    for (what, path, base, name) in [
        ("dotted import", "b.py", "import pkg.a\n", "pkg.a"),
        (
            "dotted import with alias",
            "b.py",
            "import pkg.a as m\n",
            "m",
        ),
        ("member of the package", "b.py", "from pkg import a\n", "a"),
        ("relative", "pkg/b.py", "from . import a\n", "a"),
        ("depends on the directory", "pkg/b.py", "import a\n", "a"),
    ] {
        assert_silent(what, &[at("pkg/a.py"), user(path, base, &with(name))]);
    }
}

#[test]
fn any_other_doubt_is_silent() {
    let tried = "try:\n    import a\nexcept ImportError:\n    a = None\n";
    let only_tried = "try:\n    import a\nfinally:\n    pass\n";
    let body = |body: &str| format!("\n\ndef use(p):\n    {body}\n");
    let plain = "with a.lock():\n        g()";
    for (what, base, added) in [
        ("import in a try", tried, body(plain)),
        ("import in a try, bound once", only_tried, body(plain)),
        ("import in an if", "if FAST:\n    import a\n", body(plain)),
        ("import in a function", "B = 1\n", body(&format!("import a\n    {plain}"))),
        ("no import", "B = 1\n", body(plain)),
        ("replaced", "import a\na.lock = fake\n", body(plain)),
        ("setattr", "import a\nsetattr(a, 'lock', g)\n", body(plain)),
        ("kept in a variable", "import a\nf = a.lock\n", body(plain)),
        (
            "error caught",
            IMPORT,
            body("try:\n        with a.lock():\n            g()\n    except TypeError:\n        pass"),
        ),
        (
            "error expected",
            IMPORT,
            body("with pytest.raises(E):\n        with a.lock():\n            g()"),
        ),
        ("another object", IMPORT, body("with x.lock():\n        g()")),
        ("member of a member", IMPORT, body("with a.b.lock():\n        g()")),
        ("member of a call", IMPORT, body("with a().lock():\n        g()")),
        ("not called", IMPORT, body("with a.lock:\n        g()")),
        ("only a call", IMPORT, body("a.lock()")),
        ("argument", IMPORT, body("with g(a.lock()):\n        g()")),
    ] {
        assert_silent(what, &[home(), user("b.py", base, &added)]);
    }
    let [a, b] = using(WITH);
    let other = "import a\n\na.lock = fake\n";
    assert_silent(
        "replaced elsewhere",
        &[a, b, user("c.py", other, "\n\nC = 1\n")],
    );
}

#[test]
fn a_use_that_was_already_broken_is_silent() {
    let with_use = format!("{IMPORT}{WITH}");
    let b = |base: &str, dropping: &str, using: &str| file("b.py", base, dropping, using);
    for (what, b) in [
        ("in base", user("b.py", &with_use, "\n\nB = 1\n")),
        ("on the dropping side", b(IMPORT, &with_use, IMPORT)),
        ("on both sides", b(IMPORT, &with_use, &with_use)),
    ] {
        assert_silent(what, &[home(), b]);
    }

    let moved = [
        home(),
        b(&with_use, &with_use, "B = 1\n"),
        file("c.py", "", "", &with_use),
    ];
    assert_silent("moved to another file", &moved);

    let (manager, plain) = (format!("{HEAD}{MANAGER}"), format!("{HEAD}{PLAIN}"));
    for (what, a) in [
        (
            "dropped on both sides",
            file("a.py", &manager, &plain, &plain),
        ),
        ("dropped before base", file("a.py", &plain, &plain, &plain)),
        ("never dropped", file("a.py", &manager, &manager, &manager)),
    ] {
        assert_silent(what, &[a, user("b.py", IMPORT, WITH)]);
    }

    let new = "import a\n\n\ndef use(p):\n    with a.lock():\n        g()\n";
    for (what, before) in [
        (
            "by its name",
            "from a import lock\n\n\ndef use(p):\n    with lock():\n        g()\n",
        ),
        (
            "function in a variable",
            "import a\n\n\ndef use(p):\n    f = a.lock\n    with f():\n        g()\n",
        ),
        (
            "function in a variable, import in a try",
            "try:\n    import a\nfinally:\n    pass\n\n\ndef use(p):\n    f = a.lock\n    \
             with f():\n        g()\n",
        ),
        (
            "manager in a variable",
            "import a\n\n\ndef use(p):\n    cm = a.lock()\n    with cm:\n        g()\n",
        ),
        (
            "import in the function",
            "def use(p):\n    import a\n    with a.lock():\n        g()\n",
        ),
        (
            "guard removed",
            "import a\n\n\ndef use(p):\n    try:\n        with a.lock():\n            g()\n    \
             except TypeError:\n        pass\n",
        ),
    ] {
        assert_silent(what, &[home(), b(before, before, new)]);
    }
}

#[test]
fn a_new_use_beside_a_broken_one_names_the_new_line() {
    let with_use = format!("{IMPORT}{WITH}");
    let files = [
        home(),
        user("b.py", &with_use, &WITH.replace("use", "use2")),
    ];
    assert_broken("second use", &files, "b.py", "line 10");
}

#[test]
fn odd_input_gives_no_panic() {
    let marks = "<<<<<<< ours\none()\n=======\ntwo()\n>>>>>>> theirs\n";
    let added = "\n\ndef größe(p):\n    f = 'é'\n    with a.lock() as ü:\n        return ü, f\n";
    let [a, b] = using(added);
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
        let found = run(&format!("{merged}{marks}"));
        assert!(
            found.iter().all(|f| f.kind != FindingKind::ArityMismatch),
            "{found:?}"
        );
    }
}
