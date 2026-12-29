//! A Python read `p.a.run` after `import p.a` that one side adds of a name that
//! the other side moved out of the module `p.a` (bead yonk-1lp83.272). Git
//! merges these clean.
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

const HOME_OLD: &str = "def run():\n    return 1\n\n\ndef other():\n    return 2\n";
const HOME_NEW: &str = "def other():\n    return 2\n";
const HOME: File = moving("p/a.py", HOME_OLD, HOME_NEW);
const OTHER_OLD: &str = "Q = 1\n";
const OTHER_NEW: &str = "Q = 1\n\n\ndef run():\n    return 1\n";
const OTHER: File = moving("p/c.py", OTHER_OLD, OTHER_NEW);
const USER_OLD: &str = "def z():\n    return 0\n";
const USER_NEW: &str = "import p.a\n\n\ndef z():\n    return p.a.run()\n";
const USER: File = reading("b.py", USER_OLD, USER_NEW);

/// The bead's case.
fn bead() -> Vec<File> {
    vec![HOME, OTHER, USER]
}

/// The bead's case with another text of the file that adds the read.
fn user(new: &'static str) -> Vec<File> {
    vec![HOME, OTHER, reading("b.py", USER_OLD, new)]
}

/// The bead's case with another new text of the home.
fn home(new: &'static str) -> Vec<File> {
    vec![moving("p/a.py", HOME_OLD, new), OTHER, USER]
}

fn with(mut files: Vec<File>, more: File) -> Vec<File> {
    files.push(more);
    files
}

/// The bead's case with the file `path`, which the moving side touched.
fn beside(path: &'static str, text: &'static str) -> Vec<File> {
    with(bead(), moving(path, "", text))
}

/// The home two packages deep, `p/q/a.py`.
fn deep() -> Vec<File> {
    vec![
        moving("p/q/a.py", HOME_OLD, HOME_NEW),
        OTHER,
        reading(
            "b.py",
            USER_OLD,
            "import p.q.a\n\n\ndef z():\n    return p.q.a.run()\n",
        ),
    ]
}

struct Positive {
    name: &'static str,
    files: Vec<File>,
    /// The module as the message names it.
    module: &'static str,
}

fn positives() -> Vec<Positive> {
    let case = |name, files| Positive {
        name,
        files,
        module: "p.a",
    };
    vec![
        case("the bead's case", bead()),
        case(
            "the import is in the base",
            vec![
                HOME,
                OTHER,
                reading(
                    "b.py",
                    "import p.a\n\np.a.other()\n",
                    "import p.a\n\np.a.other()\np.a.run()\n",
                ),
            ],
        ),
        Positive {
            name: "a package in a package",
            files: deep(),
            module: "p.q.a",
        },
        Positive {
            name: "packages with an __init__.py that binds nothing",
            files: with(
                with(deep(), moving("p/__init__.py", "", "X = 1\n")),
                moving("p/q/__init__.py", "", "Y = 1\n"),
            ),
            module: "p.q.a",
        },
        case(
            "an empty __init__.py",
            with(bead(), moving("p/__init__.py", "X = 1\n", "")),
        ),
        case(
            "under src",
            vec![
                moving("src/p/a.py", HOME_OLD, HOME_NEW),
                moving("src/p/c.py", OTHER_OLD, OTHER_NEW),
                USER,
            ],
        ),
        case(
            "the mover updated the read the base had and imports p.c",
            vec![
                HOME,
                OTHER,
                (
                    "b.py",
                    [
                        "import p.a\n\n\ndef f():\n    return p.a.run()\n\n\ndef keep():\n    return p.a.other()\n",
                        "import p.a\nimport p.c\n\n\ndef f():\n    return p.c.run()\n\n\ndef keep():\n    return p.a.other()\n",
                        "import p.a\n\n\ndef f():\n    return p.a.run()\n\n\ndef keep():\n    return p.a.other()\n\n\ndef g():\n    return p.a.run()\n",
                        "import p.a\nimport p.c\n\n\ndef f():\n    return p.c.run()\n\n\ndef keep():\n    return p.a.other()\n\n\ndef g():\n    return p.a.run()\n",
                    ],
                ),
            ],
        ),
        case(
            "import p too",
            user("import p\nimport p.a\n\n\ndef z():\n    return p.a.run()\n"),
        ),
        case(
            "a package.json",
            beside("package.json", "{\n  \"name\": \"x\"\n}\n"),
        ),
        case(
            "a YAML file",
            beside("ci.yml", "jobs:\n  build: go\n"),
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
            let module = case.module;
            let want = Finding {
                path: Some("b.py".to_string()),
                kind: FindingKind::BrokenReference,
                symbol: "run".to_string(),
                side: Some(side),
                message: format!(
                    "{x} moved `run` out of `{module}`, but {y} added a read of `{module}.run`"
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
    /// The base and the moving side have `old`, which reaches the name already;
    /// the other side turns that into the read.
    fn rewritten(old: &'static str) -> Vec<File> {
        vec![HOME, OTHER, reading("b.py", old, USER_NEW)]
    }
    assert_silent(vec![
        (
            "the moving side has the read",
            vec![
                HOME,
                OTHER,
                (
                    "b.py",
                    [
                        USER_OLD,
                        "import p.a\n\np.a.run()\n\n\ndef z():\n    return 0\n",
                        USER_NEW,
                        "import p.a\n\np.a.run()\n\n\ndef z():\n    return p.a.run()\n",
                    ],
                ),
            ],
        ),
        (
            "the base has as many reads",
            rewritten("import p.a\n\np.a.run()\n"),
        ),
        (
            "the base reads it through an alias",
            rewritten("import p.a as m\n\n\ndef z():\n    return m.run()\n"),
        ),
        (
            "the base reads it through from p import a",
            rewritten("from p import a\n\n\ndef z():\n    return a.run()\n"),
        ),
        (
            "the base imports the name",
            rewritten("from p.a import run\n\n\ndef z():\n    return run()\n"),
        ),
        (
            "the home never had the name",
            vec![
                moving(
                    "p/a.py",
                    "def gone():\n    return 1\n\n\ndef other():\n    return 2\n",
                    HOME_NEW,
                ),
                OTHER,
                USER,
            ],
        ),
    ]);
}

#[test]
fn silent_when_a_package_may_bind_a_part_or_the_name() {
    assert_silent(vec![
        ("binds a", beside("p/__init__.py", "from q import a\n")),
        ("assigns a", beside("p/__init__.py", "a = 1\n")),
        ("binds run", beside("p/__init__.py", "from .c import run\n")),
        ("a star import", beside("p/__init__.py", "from .c import *\n")),
        (
            "a module __getattr__",
            beside("p/__init__.py", "def __getattr__(name):\n    return 1\n"),
        ),
        ("a syntax error", beside("p/__init__.py", "def f(:\n")),
        ("an open bracket", beside("p/__init__.py", "X = (\n")),
        (
            "the outer package binds q",
            with(deep(), moving("p/__init__.py", "", "from x import q\n")),
        ),
        (
            "the outer package binds run",
            with(deep(), moving("p/__init__.py", "", "from .c import run\n")),
        ),
        (
            "the inner package binds a",
            with(deep(), moving("p/q/__init__.py", "", "from x import a\n")),
        ),
    ]);
}

#[test]
fn silent_when_a_package_is_too_large_to_read() {
    let large: &'static str = Box::leak("X = 1\n".repeat(200_000).into_boxed_str());
    assert!(large.len() > yonk_core::checks::MAX_FILE_BYTES);
    assert_silent(vec![("over the limit", beside("p/__init__.py", large))]);
}

#[test]
fn silent_when_the_read_may_fail_or_not_run() {
    assert_silent(vec![
        ("try and except", user("import p.a\n\ntry:\n    p.a.run()\nexcept Exception:\n    pass\n")),
        ("if hasattr", user("import p.a\n\nif hasattr(p.a, \"run\"):\n    p.a.run()\n")),
        ("hasattr and", user("import p.a\n\nhasattr(p.a, \"run\") and p.a.run()\n")),
        ("a return on not hasattr", user("import p.a\n\n\ndef z():\n    if not hasattr(p.a, \"run\"):\n        return None\n    return p.a.run()\n")),
        ("under an if", user("import p.a\n\nif NEW:\n    p.a.run()\n")),
        ("AttributeError", user("import p.a\n\n\ndef z():\n    return p.a.run()\n\n\nassertRaises(AttributeError, z)\n")),
    ]);
}

#[test]
fn silent_when_the_module_name_may_mean_something_else() {
    assert_silent(vec![
        ("a parameter", user("import p.a\n\n\ndef z(p):\n    return p.a.run()\n")),
        ("a local", user("import p.a\n\n\ndef z():\n    p = K()\n    return p.a.run()\n")),
        ("from q import p", user("import p.a\nfrom q import p\n\n\ndef z():\n    return p.a.run()\n")),
        ("import q as p", user("import p.a\nimport q as p\n\n\ndef z():\n    return p.a.run()\n")),
        ("the module is passed on", user("import p.a\n\nf(p.a)\np.a.run()\n")),
        ("the package is passed on", user("import p.a\n\nf(p)\np.a.run()\n")),
        ("an attribute of something else", user("import p.a\n\n\ndef z(k):\n    return k.p.a.run()\n")),
        ("another module of the package", user("import p.a\n\n\ndef z():\n    return p.b.run()\n")),
        ("an import in a function", user("def z():\n    import p.a\n\n    return p.a.run()\n")),
        ("import p.a.b only", user("import p.a.b\n\n\ndef z():\n    return p.a.run()\n")),
    ]);
}

#[test]
fn silent_when_a_file_may_set_the_attribute() {
    // The control: a file that only reads them changes nothing.
    let read = beside("t.py", "import p.c\n\np.c.run()\n");
    assert_eq!(check(&read, MergeSide::Ours).len(), 1);
    assert_silent(vec![
        (
            "the reader sets it",
            user("import p.a\n\np.a.run = print\np.a.run()\n"),
        ),
        (
            "another file sets it",
            beside("t.py", "import p.a\n\np.a.run = print\n"),
        ),
        (
            "the reader replaces the module",
            user("import p.a\n\np.a = Fake()\np.a.run()\n"),
        ),
        (
            "another file replaces the module",
            beside("t.py", "import p\n\np.a = Fake()\n"),
        ),
        (
            "setattr",
            beside("t.py", "import p.a\n\nsetattr(p.a, \"run\", print)\n"),
        ),
    ]);
}

#[test]
fn silent_when_the_home_may_pass_the_name_on() {
    assert_silent(vec![
        (
            "a module __getattr__",
            home("def __getattr__(name):\n    return 1\n\n\ndef other():\n    return 2\n"),
        ),
        (
            "a star import",
            home("from .c import *\n\n\ndef other():\n    return 2\n"),
        ),
        (
            "it mentions the name",
            home("def other():\n    return run\n"),
        ),
        ("no other file binds the name", vec![HOME, USER]),
    ]);
}
