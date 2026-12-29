//! A Python read `a.load` that one side adds of a name that the other side
//! moved out of the module `a` (bead yonk-1lp83.156). Git merges these clean.
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};

/// A file: its path, and its text in the base, in the side that moves
/// something, in the side that adds the read, and in the merge.
type File = (&'static str, [&'static str; 4]);

/// A file only the moving side changes.
const fn moving(path: &'static str, base: &'static str, new: &'static str) -> File {
    (path, [base, new, base, new])
}

/// A file only the reading side changes.
const fn reading(path: &'static str, base: &'static str, new: &'static str) -> File {
    (path, [base, base, new, new])
}

/// The findings but the review warnings, with the moving side as `side`.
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
    let mut found = check_merge(&versions);
    found.retain(|f| f.kind != FindingKind::BothEdited);
    found
}

fn is_ours(f: &Finding) -> bool {
    f.message.contains("added a read of")
}

const INIT: File = moving("p/__init__.py", "", "");
const HOME_OLD: &str = "def load():\n    return 1\n\n\ndef keep():\n    return 2\n";
const HOME_NEW: &str = "def keep():\n    return 2\n";
const HOME: File = moving("p/a.py", HOME_OLD, HOME_NEW);
const OTHER_OLD: &str = "def other():\n    return 3\n";
const OTHER_NEW: &str = "def other():\n    return 3\n\n\ndef load():\n    return 1\n";
const OTHER: File = moving("p/b.py", OTHER_OLD, OTHER_NEW);
const USER_OLD: &str = "from p import a\n\na.keep()\n";
const USER_NEW: &str =
    "from p import a\n\na.keep()\n\n\ndef g():\n    return a.load()\n\n\ng()\n";

/// The bead's case with another text of the file that adds the read.
fn user(new: &'static str) -> Vec<File> {
    vec![INIT, HOME, OTHER, reading("main.py", USER_OLD, new)]
}

/// The bead's case with another new text of the home.
fn home(new: &'static str) -> Vec<File> {
    vec![
        INIT,
        moving("p/a.py", HOME_OLD, new),
        OTHER,
        reading("main.py", USER_OLD, USER_NEW),
    ]
}

fn with(mut files: Vec<File>, more: File) -> Vec<File> {
    files.push(more);
    files
}

struct Positive {
    name: &'static str,
    files: Vec<File>,
    path: &'static str,
    /// The module and the read, as the message names them.
    module: &'static str,
    read: &'static str,
}

fn positives() -> Vec<Positive> {
    let main = |name, files, module, read| Positive {
        name,
        files,
        path: "main.py",
        module,
        read,
    };
    vec![
        main("the bead's case", user(USER_NEW), "p.a", "a.load"),
        main(
            "import a, a package",
            vec![
                moving("a/__init__.py", HOME_OLD, HOME_NEW),
                moving("b.py", OTHER_OLD, OTHER_NEW),
                reading(
                    "main.py",
                    "import a\n\na.keep()\n",
                    "import a\n\na.keep()\na.load()\n",
                ),
            ],
            "a",
            "a.load",
        ),
        Positive {
            name: "from . import a",
            files: vec![
                INIT,
                HOME,
                OTHER,
                reading(
                    "p/user.py",
                    "from . import a\n\na.keep()\n",
                    "from . import a\n\na.keep()\na.load()\n",
                ),
            ],
            path: "p/user.py",
            module: ".a",
            read: "a.load",
        },
        main(
            "from p import a as m",
            user("from p import a as m\n\nm.keep()\nm.load()\n"),
            "p.a",
            "m.load",
        ),
        main(
            "import p.a as m",
            user("import p.a as m\n\nm.keep()\nm.load()\n"),
            "p.a",
            "m.load",
        ),
        main(
            "the import and the read are both new",
            vec![
                INIT,
                HOME,
                OTHER,
                reading("main.py", "print(1)\n", "from p import a\n\nprint(a.load)\n"),
            ],
            "p.a",
            "a.load",
        ),
        main(
            "a try without except",
            user("from p import a\n\ntry:\n    a.load()\nfinally:\n    print(1)\n"),
            "p.a",
            "a.load",
        ),
        main(
            "the mover updated the read the base had",
            vec![
                INIT,
                HOME,
                OTHER,
                (
                    "main.py",
                    [
                        "from p import a\n\n\ndef f():\n    return a.load()\n\n\ndef keep():\n    return a.keep()\n",
                        "from p import a, b\n\n\ndef f():\n    return b.load()\n\n\ndef keep():\n    return a.keep()\n",
                        "from p import a\n\n\ndef f():\n    return a.load()\n\n\ndef keep():\n    return a.keep()\n\n\ndef g():\n    return a.load()\n",
                        "from p import a, b\n\n\ndef f():\n    return b.load()\n\n\ndef keep():\n    return a.keep()\n\n\ndef g():\n    return a.load()\n",
                    ],
                ),
            ],
            "p.a",
            "a.load",
        ),
        main(
            "a moved constant, an own attribute of the same name elsewhere",
            vec![
                INIT,
                moving("p/a.py", "load = 1\nkeep = 2\n", "keep = 2\n"),
                moving(
                    "p/b.py",
                    OTHER_OLD,
                    "load = 1\n\n\nclass K:\n    def __init__(self):\n        self.load = 1\n",
                ),
                reading("main.py", "from p import a\n", "from p import a\n\nprint(a.load)\n"),
            ],
            "p.a",
            "a.load",
        ),
    ]
}

#[test]
fn reports_a_read_from_the_old_place() {
    for case in positives() {
        for (side, x, y) in [
            (MergeSide::Ours, "ours", "theirs"),
            (MergeSide::Theirs, "theirs", "ours"),
        ] {
            let want = Finding {
                path: Some(case.path.to_string()),
                kind: FindingKind::BrokenReference,
                symbol: "load".to_string(),
                side: Some(side),
                message: format!(
                    "{x} moved `load` out of `{}`, but {y} added a read of `{}`",
                    case.module, case.read
                ),
            };
            assert_eq!(
                check(&case.files, side),
                [want],
                "{}, moved by {x}",
                case.name
            );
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

fn assert_silent(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let found = check(&files, side);
            assert!(!found.iter().any(is_ours), "{name}, {side:?}: {found:?}");
        }
    }
}

#[test]
fn silent_when_it_was_broken_before_the_merge() {
    assert_silent(vec![
        (
            "the moving side has the read",
            vec![
                INIT,
                HOME,
                OTHER,
                (
                    "main.py",
                    [
                        USER_OLD,
                        "from p import a\n\na.keep()\na.load()\n",
                        USER_NEW,
                        "from p import a\n\na.keep()\na.load()\n\n\ndef g():\n    return a.load()\n\n\ng()\n",
                    ],
                ),
            ],
        ),
        (
            "the base has as many reads",
            vec![
                INIT,
                HOME,
                OTHER,
                reading("main.py", "from p import a\n\na.load()\n", USER_NEW),
            ],
        ),
        (
            "the home never had the name",
            vec![
                INIT,
                moving(
                    "p/a.py",
                    "def gone():\n    return 1\n\n\ndef keep():\n    return 2\n",
                    HOME_NEW,
                ),
                OTHER,
                reading("main.py", USER_OLD, USER_NEW),
            ],
        ),
        (
            "the reading side dropped the name too",
            vec![
                INIT,
                ("p/a.py", [HOME_OLD, HOME_NEW, HOME_NEW, HOME_NEW]),
                OTHER,
                reading("main.py", USER_OLD, USER_NEW),
            ],
        ),
        (
            "the merge kept the name",
            vec![
                INIT,
                ("p/a.py", [HOME_OLD, HOME_NEW, HOME_OLD, HOME_OLD]),
                OTHER,
                reading("main.py", USER_OLD, USER_NEW),
            ],
        ),
    ]);
}

#[test]
fn silent_when_the_home_may_pass_the_name_on() {
    let init = |text| {
        vec![
            moving("p/__init__.py", text, text),
            HOME,
            OTHER,
            reading("main.py", USER_OLD, USER_NEW),
        ]
    };
    assert_silent(vec![
        (
            "it mentions the name",
            home("def keep():\n    return load\n"),
        ),
        (
            "it imports the name back",
            home("from .b import load\n\n\ndef keep():\n    return 2\n"),
        ),
        (
            "a star import",
            home("from .b import *\n\n\ndef keep():\n    return 2\n"),
        ),
        (
            "a module __getattr__",
            home("def __getattr__(name):\n    return 1\n\n\ndef keep():\n    return 2\n"),
        ),
        (
            "globals()",
            home("globals().update(x=1)\n\n\ndef keep():\n    return 2\n"),
        ),
        (
            "the package binds the module's name",
            init("from q import a\n"),
        ),
        ("the package has a star import", init("from q import *\n")),
    ]);
}

#[test]
fn silent_when_no_other_file_binds_the_name() {
    let reader = reading("main.py", USER_OLD, USER_NEW);
    assert_silent(vec![
        ("a definition", vec![INIT, HOME, reader]),
        (
            "a dropped re-export",
            vec![
                INIT,
                moving(
                    "p/a.py",
                    "from q import load\n\n\ndef keep():\n    return 2\n",
                    HOME_NEW,
                ),
                reader,
            ],
        ),
    ]);
}

#[test]
fn silent_when_the_read_may_fail_or_not_run() {
    assert_silent(vec![
        ("try and except", user("from p import a\n\na.keep()\ntry:\n    a.load()\nexcept Exception:\n    pass\n")),
        ("if hasattr", user("from p import a\n\na.keep()\nif hasattr(a, \"load\"):\n    a.load()\n")),
        ("hasattr and", user("from p import a\n\na.keep()\nhasattr(a, \"load\") and a.load()\n")),
        ("a return on not hasattr", user("from p import a\n\na.keep()\n\n\ndef g():\n    if not hasattr(a, \"load\"):\n        return None\n    return a.load()\n")),
        ("under an if", user("from p import a\n\na.keep()\nif NEW:\n    a.load()\n")),
        ("a conditional expression", user("from p import a\n\na.keep()\nx = a.load() if NEW else 1\n")),
        ("an annotation", user("from p import a\n\na.keep()\n\n\ndef g(x: a.load):\n    return x\n")),
        ("a guarded read beside a plain one", user("from p import a\n\na.keep()\na.load()\nif NEW:\n    a.load()\n")),
        ("AttributeError", user("from p import a\n\na.keep()\n\n\ndef g():\n    return a.load()\n\n\nassertRaises(AttributeError, g)\n")),
    ]);
}

#[test]
fn silent_when_the_module_name_may_mean_something_else() {
    assert_silent(vec![
        ("a local", user("from p import a\n\na.keep()\n\n\ndef g():\n    a = K()\n    return a.load()\n")),
        ("a parameter", user("from p import a\n\na.keep()\n\n\ndef g(a):\n    return a.load()\n")),
        ("a second import", user("from p import a\n\na.keep()\n\n\ndef g():\n    from q import a\n\n    return a.load()\n")),
        ("import a.b", user("import a.c\nfrom p import a\n\na.keep()\na.load()\n")),
        ("a for target", user("from p import a\n\na.keep()\nfor a in K:\n    a.load()\n")),
        ("except as", user("from p import a\n\na.keep()\ntry:\n    print(1)\nexcept E as a:\n    print(2)\na.load()\n")),
        ("a star import", user("from p import a\nfrom q import *\n\na.keep()\na.load()\n")),
        ("an import in a function", user("def g():\n    from p import a\n\n    return a.load()\n")),
        ("an import in a try", user("try:\n    from p import a\nexcept ImportError:\n    a = None\n\na.load()\n")),
        ("an attribute of something else", user("from p import a\n\na.keep()\n\n\ndef g(k):\n    return k.a.load()\n")),
    ]);
}

#[test]
fn silent_when_the_module_is_not_surely_the_home() {
    assert_silent(vec![
        (
            "two files",
            with(
                user(USER_NEW),
                moving("src/p/a.py", "X = 1\n", "X = 2\n"),
            ),
        ),
        (
            "a plain module may be a library",
            vec![
                moving("a.py", HOME_OLD, HOME_NEW),
                moving("b.py", OTHER_OLD, OTHER_NEW),
                reading(
                    "main.py",
                    "import a\n\na.keep()\n",
                    "import a\n\na.keep()\na.load()\n",
                ),
            ],
        ),
        (
            "a submodule with the name",
            vec![
                moving("a/__init__.py", HOME_OLD, HOME_NEW),
                moving("a/load.py", "", "def load():\n    return 1\n"),
                reading(
                    "main.py",
                    "import a\n\na.keep()\n",
                    "import a\n\na.keep()\na.load()\n",
                ),
            ],
        ),
        (
            "a syntax error in the reader",
            user("from p import a\n\na.keep()\na.load()\n\ndef run(:\n"),
        ),
        ("a syntax error in the home", home("def keep(:\n    return 2\n")),
    ]);
}

#[test]
fn silent_when_a_file_may_set_the_attribute() {
    let setter = |text| with(user(USER_NEW), moving("p/patch.py", "", text));
    // The control: a file that only reads it changes nothing.
    let read = setter("from p import b\n\nb.load()\n");
    assert_eq!(check(&read, MergeSide::Ours).len(), 1);
    assert_silent(vec![
        (
            "an assignment",
            setter("from p import a\n\na.load = print\n"),
        ),
        (
            "one of several",
            setter("from p import a\n\nx, a.load = 1, print\n"),
        ),
        (
            "with as",
            setter("from p import a\n\nwith open(x) as a.load:\n    pass\n"),
        ),
        (
            "setattr",
            setter("from p import a\n\nsetattr(a, \"load\", print)\n"),
        ),
        (
            "a syntax error",
            setter("from p import a\n\na.load = (\n"),
        ),
    ]);
}
