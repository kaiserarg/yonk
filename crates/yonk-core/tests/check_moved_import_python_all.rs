//! A Python name that one side takes out of the `__all__` of a module, while the
//! other side adds a use of it in a file that gets it only from `from a import
//! *` (bead yonk-1lp83.403). Git merges these clean.
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};

/// A file: its path, and its text in the base, in the side that changes
/// `__all__`, in the side that adds the use, and in the merge.
type File = (&'static str, [&'static str; 4]);

/// A file only the side that changes `__all__` changes.
const fn exporting(path: &'static str, base: &'static str, new: &'static str) -> File {
    (path, [base, new, base, new])
}

/// A file only the using side changes.
const fn using(path: &'static str, base: &'static str, new: &'static str) -> File {
    (path, [base, base, new, new])
}

/// All findings, with the side that changes `__all__` as `side`.
fn check(files: &[File], side: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|&(path, [base, x, y, merged])| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (x, y),
                MergeSide::Theirs => (y, x),
            };
            FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            }
        })
        .collect();
    check_merge(&versions)
}

/// The module with the statement `$all` before its two functions.
macro_rules! home {
    ($all:literal) => {
        concat!(
            $all,
            "\n\n\ndef run():\n    return 1\n\n\ndef go():\n    return 2\n"
        )
    };
}

/// A user of the module with `$more` at its end.
macro_rules! user {
    ($more:literal) => {
        concat!("from a import *\n\nz = go()\n", $more)
    };
}

const HOME_OLD: &str = home!("__all__ = [\"run\", \"go\"]");
const HOME_NEW: &str = home!("__all__ = [\"go\"]");
const HOME: File = exporting("a.py", HOME_OLD, HOME_NEW);
const USER_OLD: &str = user!("");
const USER_NEW: &str = user!("y = run()\n");
const USER: File = using("b.py", USER_OLD, USER_NEW);

/// The bead's case with another new text of the file that adds the use.
fn user(new: &'static str) -> Vec<File> {
    vec![HOME, using("b.py", USER_OLD, new)]
}

/// The bead's case with other texts of the module.
fn home(old: &'static str, new: &'static str) -> Vec<File> {
    vec![exporting("a.py", old, new), USER]
}

struct Positive {
    name: &'static str,
    files: Vec<File>,
    path: &'static str,
    module: &'static str,
}

fn positives() -> Vec<Positive> {
    let plain = |name, files| Positive {
        name,
        files,
        path: "b.py",
        module: "a",
    };
    vec![
        plain("the bead's case", vec![HOME, USER]),
        plain(
            "a tuple with a comment, over lines",
            home(
                home!("__all__ = (\n    'run',  # old\n    'go',\n)"),
                home!("__all__ = (\n    'go',\n)"),
            ),
        ),
        plain(
            "a use in a function",
            user(user!("\n\ndef g():\n    return [run]\n")),
        ),
        plain("a use in an f-string", user(user!("y = f\"{run()}\"\n"))),
        plain("two uses", user(user!("y = run()\nw = run()\n"))),
        plain(
            "a try without except",
            user(user!("try:\n    run()\nfinally:\n    go()\n")),
        ),
        plain(
            "an attribute and a keyword with the name",
            user(user!("y = z.run\nw = go(run=run)\n")),
        ),
        plain(
            "the star import and the use are both new",
            vec![HOME, using("b.py", "z = 1\n", USER_NEW)],
        ),
        plain("a new file", vec![HOME, using("b.py", "", USER_NEW)]),
        Positive {
            name: "in src",
            files: vec![
                exporting("src/a.py", HOME_OLD, HOME_NEW),
                using("src/b.py", USER_OLD, USER_NEW),
            ],
            path: "src/b.py",
            module: "a",
        },
        Positive {
            name: "from .a in a package",
            files: vec![
                exporting("p/a.py", HOME_OLD, HOME_NEW),
                using(
                    "p/b.py",
                    "from .a import *\n\nz = go()\n",
                    "from .a import *\n\nz = go()\ny = run()\n",
                ),
            ],
            path: "p/b.py",
            module: ".a",
        },
        Positive {
            name: "a package",
            files: vec![
                exporting("a/__init__.py", HOME_OLD, HOME_NEW),
                using("tests/b.py", USER_OLD, USER_NEW),
            ],
            path: "tests/b.py",
            module: "a",
        },
    ]
}

#[test]
fn reports_a_use_the_star_import_no_longer_brings() {
    for case in positives() {
        for (side, x, y) in [
            (MergeSide::Ours, "ours", "theirs"),
            (MergeSide::Theirs, "theirs", "ours"),
        ] {
            let module = case.module;
            let want = Finding {
                path: Some(case.path.to_string()),
                kind: FindingKind::BrokenReference,
                symbol: "run".to_string(),
                side: Some(side),
                message: format!(
                    "{x} removed `run` from `__all__` of `{module}`, but {y} added a use of it, \
                     which `from {module} import *` no longer brings"
                ),
            };
            assert_eq!(
                check(&case.files, side),
                [want],
                "{}, removed by {x}",
                case.name
            );
        }
    }
}

fn assert_silent(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let mut found = check(&files, side);
            // Only says that both sides edited one definition.
            found.retain(|f| f.kind != FindingKind::BothEdited);
            assert!(found.is_empty(), "{name}, {side:?}: {found:?}");
        }
    }
}

/// With the other side unchanged, or both sides the same, nothing broke in the
/// merge.
#[test]
fn silent_when_one_side_did_everything() {
    for case in positives() {
        let one_sided = |pick: fn([&'static str; 4]) -> [&'static str; 4]| -> Vec<File> {
            case.files.iter().map(|&(p, v)| (p, pick(v))).collect()
        };
        for files in [
            one_sided(|[b, x, _, _]| [b, x, b, x]),
            one_sided(|[b, _, y, _]| [b, b, y, y]),
            one_sided(|[b, _, _, m]| [b, m, b, m]),
            one_sided(|[b, _, _, m]| [b, m, m, m]),
        ] {
            assert_silent(vec![(case.name, files)]);
        }
    }
}

#[test]
fn silent_when_all_is_not_one_plain_list() {
    let shared = |path, text| vec![HOME, USER, exporting(path, text, text)];
    assert_silent(vec![
        (
            "+=",
            home(
                home!("__all__ = [\"run\", \"go\"]\n__all__ += X"),
                home!("__all__ = [\"go\"]\n__all__ += X"),
            ),
        ),
        (
            "append",
            home(
                home!("__all__ = [\"run\", \"go\"]\n__all__.append(X)"),
                home!("__all__ = [\"go\"]\n__all__.append(X)"),
            ),
        ),
        (
            "extended only in the new version",
            home(HOME_OLD, home!("__all__ = [\"go\"]\n__all__ += [\"run\"]")),
        ),
        (
            "a concatenation",
            home(
                home!("__all__ = [\"run\", \"go\"] + X"),
                home!("__all__ = [\"go\"] + X"),
            ),
        ),
        (
            "an item that is no string",
            home(
                home!("__all__ = [\"run\", \"go\", X]"),
                home!("__all__ = [\"go\", X]"),
            ),
        ),
        (
            "a splat",
            home(
                home!("__all__ = [\"run\", \"go\", *X]"),
                home!("__all__ = [\"go\", *X]"),
            ),
        ),
        (
            "an f-string",
            home(HOME_OLD, home!("__all__ = [\"go\", f\"{X}\"]")),
        ),
        (
            "two strings in one item",
            home(HOME_OLD, home!("__all__ = [\"go\", \"r\" \"un\"]")),
        ),
        (
            "an escape",
            home(HOME_OLD, home!("__all__ = [\"go\", \"r\\x75n\"]")),
        ),
        (
            "under an if",
            home(HOME_OLD, home!("if X:\n    __all__ = [\"go\"]")),
        ),
        ("no __all__ any more", home(HOME_OLD, home!("X = 1"))),
        (
            "globals()",
            home(HOME_OLD, home!("__all__ = [\"go\"]\nglobals()")),
        ),
        (
            "another file changes it",
            shared("c.py", "import a\n\na.__all__.append(\"run\")\n"),
        ),
        (
            "another file imports it",
            shared("c.py", "from a import __all__\n\n__all__ += [\"run\"]\n"),
        ),
        (
            "a file that can't be read changes it",
            shared("c.py", "import a\n\na.__all__.append(\"run\"\n"),
        ),
    ]);
}

#[test]
fn silent_when_the_file_may_bind_the_name_otherwise() {
    assert_silent(vec![
        (
            "a definition",
            user(user!("\n\ndef run():\n    return 3\n\n\ny = run()\n")),
        ),
        ("a class", user(user!("\n\nclass run:\n    x = 1\n\n\ny = run()\n"))),
        ("an assignment", user(user!("run = go\ny = run()\n"))),
        ("an unpacking", user(user!("run, w = go()\ny = run()\n"))),
        ("a walrus", user(user!("print(run := go)\ny = run()\n"))),
        (
            "a parameter",
            user(user!("\n\ndef g(run):\n    return run()\n")),
        ),
        (
            "a parameter with a default",
            user(user!("\n\ndef g(run=1):\n    return run\n")),
        ),
        ("a lambda", user(user!("y = lambda run: run()\n"))),
        ("a for target", user(user!("for run in z:\n    run()\n"))),
        ("a comprehension", user(user!("y = [run() for run in z]\n"))),
        ("with as", user(user!("with z as run:\n    run()\n"))),
        (
            "global",
            user(user!(
                "\n\ndef g():\n    global run\n    run = go\n\n\ng()\ny = run()\n"
            )),
        ),
        (
            "from a import run",
            user("from a import *\nfrom a import run\n\nz = go()\ny = run()\n"),
        ),
        (
            "an import from another module",
            user("from a import *\nfrom q import w as run\n\nz = go()\ny = run()\n"),
        ),
        (
            "only from a import run",
            user("from a import go, run\n\nz = go()\ny = run()\n"),
        ),
        (
            "a second star import",
            user("from a import *\nfrom q import *\n\nz = go()\ny = run()\n"),
        ),
        (
            "globals()",
            user(user!("globals().update(z)\ny = run()\n")),
        ),
        (
            "another file sets it",
            vec![HOME, USER, using("c.py", "", "import builtins\n\nbuiltins.run = 1\n")],
        ),
        (
            "a submodule",
            vec![
                exporting("p/a.py", HOME_OLD, HOME_NEW),
                using(
                    "p/__init__.py",
                    "from .a import *\n\nz = go()\n",
                    "from .a import *\nfrom .run import w\n\nz = go()\ny = run\n",
                ),
            ],
        ),
    ]);
}

#[test]
fn silent_for_a_builtin() {
    assert_silent(vec![
        (
            "open",
            vec![
                exporting(
                    "a.py",
                    "__all__ = [\"open\", \"go\"]\n\n\ndef open():\n    return 1\n\n\ndef go():\n    return 2\n",
                    "__all__ = [\"go\"]\n\n\ndef open():\n    return 1\n\n\ndef go():\n    return 2\n",
                ),
                using("b.py", USER_OLD, user!("y = open(\"f\")\n")),
            ],
        ),
        (
            "TimeoutError",
            vec![
                exporting(
                    "a.py",
                    "__all__ = [\"TimeoutError\", \"go\"]\n\n\nclass TimeoutError(Exception):\n    x = 1\n\n\ndef go():\n    return 2\n",
                    "__all__ = [\"go\"]\n\n\nclass TimeoutError(Exception):\n    x = 1\n\n\ndef go():\n    return 2\n",
                ),
                using("b.py", USER_OLD, user!("y = TimeoutError()\n")),
            ],
        ),
    ]);
}

#[test]
fn silent_when_the_use_may_fail_or_not_run() {
    assert_silent(vec![
        (
            "try and except NameError",
            user(user!("try:\n    y = run()\nexcept NameError:\n    y = 1\n")),
        ),
        (
            "a caller catches NameError",
            user(user!(
                "\n\ndef g():\n    return run()\n\n\ntry:\n    g()\nexcept NameError:\n    go()\n"
            )),
        ),
        (
            "a bare except",
            user(user!("try:\n    y = run()\nexcept:\n    y = 1\n")),
        ),
        ("under an if", user(user!("if z:\n    run()\n"))),
        (
            "a conditional expression",
            user(user!("y = run() if z else 1\n")),
        ),
        (
            "a guarded use beside a plain one",
            user(user!("y = run()\nif z:\n    run()\n")),
        ),
    ]);
}

#[test]
fn silent_when_it_was_broken_before_the_merge() {
    assert_silent(vec![
        (
            "the base and both sides have the use",
            vec![
                HOME,
                using("b.py", USER_NEW, user!("y = run()\nw = run()\n")),
            ],
        ),
        (
            "the side that changes __all__ has a use",
            vec![
                HOME,
                (
                    "b.py",
                    [
                        USER_OLD,
                        "from a import *\n\nw = run()\nz = go()\n",
                        USER_NEW,
                        "from a import *\n\nw = run()\nz = go()\ny = run()\n",
                    ],
                ),
            ],
        ),
        (
            "both sides changed __all__",
            vec![("a.py", [HOME_OLD, HOME_NEW, HOME_NEW, HOME_NEW]), USER],
        ),
        (
            "the name never was in __all__",
            home(
                home!("__all__ = [\"go\", \"w\"]"),
                home!("__all__ = [\"go\"]"),
            ),
        ),
        (
            "the merge kept the name",
            vec![("a.py", [HOME_OLD, HOME_NEW, HOME_OLD, HOME_OLD]), USER],
        ),
    ]);
}

#[test]
fn silent_when_the_module_is_not_surely_the_file() {
    assert_silent(vec![
        (
            "a standard module",
            vec![
                exporting("typing.py", HOME_OLD, HOME_NEW),
                using(
                    "b.py",
                    "from typing import *\n\nz = go()\n",
                    "from typing import *\n\nz = go()\ny = run()\n",
                ),
            ],
        ),
        (
            "a plain module that is not beside the file",
            vec![HOME, using("tests/b.py", USER_OLD, USER_NEW)],
        ),
        (
            "a package beside the module",
            vec![HOME, USER, exporting("a/__init__.py", "", "X = 1\n")],
        ),
        (
            "a file in a directory with the module's name",
            vec![HOME, USER, exporting("a/c.py", "", "X = 1\n")],
        ),
        (
            "sys.modules",
            vec![
                HOME,
                USER,
                exporting("c.py", "", "import sys\n\nsys.modules[\"a\"] = go\n"),
            ],
        ),
        (
            "a star import in a try",
            user("try:\n    from a import *\nexcept ImportError:\n    go = 1\n\nz = go()\ny = run()\n"),
        ),
    ]);
}
