//! Bead yonk-1lp83.337: as in `check_context_python_module.rs`, but the module
//! is imported from its package: `with a.lock():` after `from pkg import a`.
//! Every case checks git's own merged text, with the changing side on either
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

const HEAD: &str = "from contextlib import contextmanager\n\n";
const MANAGER: &str = "@contextmanager\ndef lock():\n    yield 1\n";
const PLAIN: &str = "def lock():\n    return 1\n";
const IMPORT: &str = "from pkg import a\n";
const DROPPED: &str = "dropped `@contextmanager` from `lock`";
/// Its `with` is on the fifth line of what is appended.
const WITH: &str = "\n\ndef use(p):\n    with a.lock() as x:\n        return x\n";

/// `git merge-file -p`, which must merge cleanly.
fn git_merge(base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "yonk-context-python-from-package-{}-{}",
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

/// `pkg/a.py`, where one side turns `before` into `after` and the other appends
/// `added`.
fn declares(before: &str, after: &str, added: &str) -> File {
    file(
        "pkg/a.py",
        &format!("{HEAD}{before}{PADS}"),
        &format!("{HEAD}{after}{PADS}"),
        &format!("{HEAD}{before}{PADS}{added}"),
    )
}

/// `pkg/a.py`, whose `lock` loses its decorator.
fn home() -> File {
    declares(MANAGER, PLAIN, "")
}

/// A file with `base`, to which only the other side adds `added`.
fn user(path: &'static str, base: &str, added: &str) -> File {
    file(path, base, base, &format!("{base}{added}"))
}

/// `pkg/a.py`, and a `b.py` that imports it and gets `added`.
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

/// [`assert_reported`] for a dropped decorator and a `with` in `b.py` on
/// `place`, which is like `line 4`.
fn assert_broken(what: &str, files: &[File], place: &str) {
    let added = format!("`with lock()` on {place}");
    assert_reported(what, files, "b.py", DROPPED, &added);
}

/// Exactly one finding, in the file at `path`, in both orders: one side
/// `changed` the function, the other `added` a use.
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

/// A file that no side changes.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

/// [`home`] at another `path`.
fn home_at(path: &'static str) -> File {
    File { path, ..home() }
}

#[test]
fn the_smallest_case_is_reported_once() {
    let a = format!("{HEAD}\n{MANAGER}");
    let base = "from pkg import a\n\nZ = a\n";
    let used = format!("{base}\n\ndef g():\n    with a.lock():\n        return 1\n\n\ng()\n");
    let files = [
        file("pkg/a.py", &a, PLAIN, &a),
        file("main.py", base, base, &used),
        same("pkg/__init__.py", ""),
    ];
    let added = "`with lock()` on line 7";
    assert_reported("with the package", &files, "main.py", DROPPED, added);
    assert_reported("two files", &files[..2], "main.py", DROPPED, added);
}

#[test]
fn every_import_of_the_member_is_reported() {
    let as_m = WITH.replace("a.lock", "m.lock");
    for (what, path, base, added, place) in [
        ("member of the package", "pkg/a.py", IMPORT, WITH, "line 5"),
        (
            "nested package",
            "p/q/a.py",
            "from p.q import a\n",
            WITH,
            "line 5",
        ),
        (
            "alias",
            "pkg/a.py",
            "from pkg import a as m\n",
            as_m.as_str(),
            "line 5",
        ),
        (
            "two members",
            "pkg/a.py",
            "from pkg import (\n    b,\n    a,\n)\n",
            WITH,
            "line 8",
        ),
        ("in src", "src/pkg/a.py", IMPORT, WITH, "line 5"),
        (
            "a package itself",
            "pkg/a/__init__.py",
            IMPORT,
            WITH,
            "line 5",
        ),
        (
            "handed on",
            "pkg/a.py",
            "from pkg import a\n\nprint(a.lock)\n",
            WITH,
            "line 7",
        ),
        (
            "same name as the package",
            "a/a.py",
            "from a import a\n",
            WITH,
            "line 5",
        ),
        (
            "both imports",
            "pkg/a.py",
            "from pkg import a\nfrom pkg.a import lock\n",
            WITH,
            "line 6",
        ),
    ] {
        assert_broken(what, &[home_at(path), user("b.py", base, added)], place);
    }

    let [a, b] = using(WITH);
    let init = same("pkg/__init__.py", "A = 1\n");
    assert_broken("unrelated `__init__.py`", &[a, b, init], "line 5");

    let files = [
        home_at("pkg/a/__init__.py"),
        user("b.py", IMPORT, WITH),
        same("pkg/__init__.py", "A = 1\n"),
    ];
    assert_broken("`__init__.py` above a package", &files, "line 5");
}

#[test]
fn a_change_to_the_other_kind_is_reported() {
    let sync = format!("{HEAD}{MANAGER}{PADS}");
    let other = format!(
        "from contextlib import asynccontextmanager\n\n\
         @asynccontextmanager\nasync def lock():\n    yield 1\n{PADS}"
    );
    assert_reported(
        "to async",
        &[
            file("pkg/a.py", &sync, &other, &sync),
            user("b.py", IMPORT, WITH),
        ],
        "b.py",
        "changed `lock` from `@contextmanager` to `@asynccontextmanager`",
        "`with lock()` on line 5",
    );
}

#[test]
fn an_init_that_may_bind_the_name_is_silent() {
    for (what, init) in [
        ("import of the module", "from .a import a\n"),
        ("assignment", "a = 1\n"),
        ("star import", "from .x import *\n"),
        ("hook", "def __getattr__(name):\n    return 1\n"),
        ("another path", "__path__ = [p]\n"),
        (
            "replaced module",
            "import sys\nsys.modules[__name__] = X()\n",
        ),
    ] {
        for (home, path) in [
            ("pkg/a.py", "pkg/__init__.py"),
            ("src/pkg/a.py", "src/pkg/__init__.py"),
            ("pkg/a/__init__.py", "pkg/__init__.py"),
        ] {
            let files = [home_at(home), user("b.py", IMPORT, WITH), same(path, init)];
            assert_silent(what, &files);
        }
        for (dropping, using) in [(init, ""), ("", init)] {
            let [a, b] = self::using(WITH);
            let init = file("pkg/__init__.py", "", dropping, using);
            assert_silent(what, &[a, b, init]);
        }
    }
}

#[test]
fn an_init_that_does_not_parse_is_silent() {
    let init = "def f(:\n    a = 1\n";
    let [a, b] = using(WITH);
    for side in SIDES {
        let (a_ours, a_theirs, a_merged) = a.sides(side);
        let (b_ours, b_theirs, b_merged) = b.sides(side);
        let run = |init: &str| {
            let versions = [
                (a.path, a.base.as_str(), a_ours, a_theirs, a_merged.as_str()),
                (b.path, b.base.as_str(), b_ours, b_theirs, b_merged.as_str()),
                ("pkg/__init__.py", init, init, init, init),
            ];
            check_merge(
                &versions.map(|(path, base, ours, theirs, merged)| FileVersions {
                    path,
                    base,
                    ours,
                    theirs,
                    merged,
                }),
            )
        };
        assert_eq!(run("").len(), 1);
        let found = run(init);
        assert!(found.is_empty(), "{side:?}: {found:?}");
    }
}

#[test]
fn any_other_doubt_about_the_package_is_silent() {
    for (what, other) in [
        ("module and package", same("pkg.py", "A = 1\n")),
        ("another package", same("src/pkg/__init__.py", "A = 1\n")),
        ("package elsewhere", same("tools/pkg/__init__.py", "")),
        (
            "member is a package too",
            same("pkg/a/__init__.py", "A = 1\n"),
        ),
        (
            "member is an empty package too",
            same("pkg/a/__init__.py", ""),
        ),
        ("in src too", same("src/pkg/a.py", "A = 1\n")),
        ("elsewhere too", same("tools/pkg/a.py", "")),
        (
            "set in another file",
            same("c.py", "import pkg\n\npkg.a = fake\n"),
        ),
        (
            "patched",
            same("c.py", "import pkg\n\nsetattr(pkg, 'a', fake)\n"),
        ),
    ] {
        let [a, b] = using(WITH);
        assert_silent(what, &[a, b, other]);
    }

    let set = "import pkg\nfrom pkg import a\n\npkg.a = fake\n";
    assert_silent("set in the file", &[home(), user("b.py", set, WITH)]);

    let own = format!("{WITH}\n\ndef a():\n    return 1\n").replace("a.lock()", "open(p)");
    let files = [
        file(
            "pkg/a.py",
            &format!("{HEAD}{MANAGER}{PADS}{own}"),
            &format!("{HEAD}{PLAIN}{PADS}{own}"),
            &format!("{HEAD}{MANAGER}{PADS}{own}"),
        ),
        user("b.py", IMPORT, WITH),
    ];
    assert_silent("module that defines its own name", &files);

    let files = [home_at("tools/pkg/a.py"), user("b.py", IMPORT, WITH)];
    assert_silent("depends on the directory", &files);
    let files = [home(), user("pkg/b.py", "from . import a\n", WITH)];
    assert_silent("relative", &files);
    let files = [home(), user("b.py", "from other import a\n", WITH)];
    assert_silent("another package's member", &files);
}

#[test]
fn a_name_that_is_bound_twice_or_assigned_is_silent() {
    let head = |head: &str| WITH.replace("    with", &format!("    {head}\n    with"));
    let with = WITH.to_string();
    for (what, base, added) in [
        ("parameter", IMPORT, WITH.replace("(p)", "(a)")),
        ("assignment", IMPORT, head("a = p")),
        (
            "import in a function too",
            IMPORT,
            head("from pkg import a"),
        ),
        ("import in a function", "B = 1\n", head("from pkg import a")),
        (
            "second import",
            "from pkg import a\nfrom pkg import a\n",
            with.clone(),
        ),
        (
            "another member",
            "from pkg import a\nfrom pkg import c as a\n",
            with.clone(),
        ),
        (
            "both kinds of import",
            "import a\nfrom pkg import a\n",
            with.clone(),
        ),
        (
            "star import",
            "from pkg import a\nfrom c import *\n",
            with.clone(),
        ),
        (
            "import in a try",
            "try:\n    from pkg import a\nfinally:\n    pass\n",
            with.clone(),
        ),
        (
            "import in an if",
            "if FAST:\n    from pkg import a\n",
            with.clone(),
        ),
        (
            "replaced",
            "from pkg import a\na.lock = fake\n",
            with.clone(),
        ),
        (
            "kept in a variable",
            "from pkg import a\nf = a.lock\n",
            with.clone(),
        ),
    ] {
        assert_silent(what, &[home(), user("b.py", base, &added)]);
    }
    let [a, b] = using(WITH);
    let other = same("c.py", "from pkg import a\n\na.lock = fake\n");
    assert_silent("replaced elsewhere", &[a, b, other]);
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
            file("pkg/a.py", &manager, &plain, &plain),
        ),
        ("dropped before base", same("pkg/a.py", &plain)),
        ("never dropped", same("pkg/a.py", &manager)),
    ] {
        assert_silent(what, &[a, user("b.py", IMPORT, WITH)]);
    }

    let new = "from pkg import a\n\n\ndef use(p):\n    with a.lock():\n        g()\n";
    for (what, before) in [
        (
            "manager in a variable",
            "from pkg import a\n\n\ndef use(p):\n    cm = a.lock()\n    with cm:\n        g()\n",
        ),
        (
            "function in a variable",
            "from pkg import a\n\n\ndef use(p):\n    f = a.lock\n    with f():\n        g()\n",
        ),
        (
            "function in a variable, relative import",
            "from . import a\n\n\ndef use(p):\n    f = a.lock\n    with f():\n        g()\n",
        ),
        (
            "by its name",
            "from pkg.a import lock\n\n\ndef use(p):\n    with lock():\n        g()\n",
        ),
        (
            "guard removed",
            "from pkg import a\n\n\ndef use(p):\n    try:\n        with a.lock():\n            \
             g()\n    except TypeError:\n        pass\n",
        ),
    ] {
        assert_silent(what, &[home(), b(before, before, new)]);
    }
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
