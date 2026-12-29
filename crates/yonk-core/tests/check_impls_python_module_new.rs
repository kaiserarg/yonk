//! `a.K()`, through a module, that one side adds after the other side made `K`
//! abstract (bead yonk-1lp83.236). Git merges these clean.
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::{parse::parse_entities, Language};

/// Git's line merge of the three texts, which must be clean.
fn git_merge(name: &str, base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("yonk-impls-py-modnew-{}-{id}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    for (file, text) in [("base", base), ("ours", ours), ("theirs", theirs)] {
        std::fs::write(dir.join(file), text).unwrap();
    }
    let output = Command::new("git")
        .current_dir(&dir)
        .args(["merge-file", "-p", "ours", "base", "theirs"])
        .output()
        .unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    assert!(output.status.success(), "{name}: git conflicts: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

/// A file of a merge: its path, its base text, and what the side that adds
/// the abstract method (`a`) and the other side (`b`) make of it.
struct File {
    path: &'static str,
    base: String,
    a: String,
    b: String,
}

/// A file that only the side adding the abstract method changes.
fn by_a(path: &'static str, base: &str, a: &str) -> File {
    let [base, a] = [base, a].map(str::to_string);
    let b = base.clone();
    File { path, base, a, b }
}

/// A file that only the other side changes.
fn by_b(path: &'static str, base: &str, b: &str) -> File {
    let [base, b] = [base, b].map(str::to_string);
    let a = base.clone();
    File { path, base, a, b }
}

/// The findings of [`check_merge`] on git's merge of the files, with the side
/// that made the `a` changes, in both side orders. Every text has to parse,
/// except in a file that has `BROKEN`.
fn merge_all(name: &str, files: &[File]) -> [(MergeSide, Vec<Finding>); 2] {
    [MergeSide::Ours, MergeSide::Theirs].map(|side| {
        let texts: Vec<_> = files
            .iter()
            .map(|f| {
                let (ours, theirs) = match side {
                    MergeSide::Ours => (&f.a, &f.b),
                    MergeSide::Theirs => (&f.b, &f.a),
                };
                let merged = git_merge(name, &f.base, ours, theirs);
                for src in [&f.base, ours, theirs, &merged] {
                    let parsed = parse_entities(Language::Python, src);
                    let ok = parsed.is_ok() || src.contains(BROKEN);
                    assert!(ok, "{name}: {parsed:?}\n{src}");
                }
                (ours, theirs, merged)
            })
            .collect();
        let versions: Vec<_> = files
            .iter()
            .zip(&texts)
            .map(|(f, (ours, theirs, merged))| FileVersions {
                path: f.path,
                base: &f.base,
                ours,
                theirs,
                merged,
            })
            .collect();
        (side, check_merge(&versions))
    })
}

fn assert_silent(name: &str, files: &[File]) {
    for (side, found) in merge_all(name, files) {
        assert_eq!(found, [], "{name}, {side:?}");
    }
}

/// One finding, about new calls of `K` at `at` in the file `path`, where `home`
/// is the file of `K`.
fn assert_creation(name: &str, path: &str, home: &str, at: &str, files: &[File]) {
    for (side, found) in merge_all(name, files) {
        let (a, b) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let [f] = found.as_slice() else {
            panic!("{name}, {side:?}: {found:?}");
        };
        // `yonk check` exits 2 for every kind but `BothEdited`.
        assert_eq!(f.kind, FindingKind::MissingField, "{name}");
        assert_eq!(f.path.as_deref(), Some(path), "{name}");
        assert_eq!((f.symbol.as_str(), f.side), ("K", Some(side)), "{name}");
        let want = format!(
            "{a} made `K.run` (in {home}) abstract, but {b} added `K()` at {at}, \
             which raises a TypeError"
        );
        assert_eq!(f.message, want, "{name}");
    }
}

const BROKEN: &str = "def broken(:\n";
const PLAIN: &str = "from abc import ABC, abstractmethod\n\n\nclass K(ABC):\n    def run(self):\n        return 1\n";
const ABSTRACT: &str = "from abc import ABC, abstractmethod\n\n\nclass K(ABC):\n    @abstractmethod\n    def run(self):\n        return 1\n";
const OLD: &str = "def f():\n    return 0\n";
const NEW: &str = "import a\n\n\ndef f():\n    return a.K()\n";

/// The file of `K`, which one side makes abstract.
fn made_abstract(path: &'static str) -> File {
    by_a(path, PLAIN, ABSTRACT)
}

/// `b.py`, which the other side changes to `new`.
fn uses(new: &str) -> File {
    by_b("b.py", OLD, new)
}

/// A file with `text` in every version, to which the `a` side adds a line.
fn also(path: &'static str, text: &str) -> File {
    by_a(path, text, &format!("{text}\nzzz = 1\n"))
}

#[test]
fn python_abstract_module() {
    let files = [made_abstract("a.py"), uses(NEW)];
    assert_creation("python-abstract-module", "b.py", "a.py", "line 5", &files);
}

#[test]
fn follows_each_import_of_a_module() {
    let cases = [
        ("import a as x", "a.py", "import a as x\n", "x.K()"),
        ("import p.a", "p/a.py", "import p.a\n", "p.a.K()"),
        ("import p.a as x", "p/a.py", "import p.a as x\n", "x.K()"),
        ("from p import a", "p/a.py", "from p import a\n", "a.K()"),
        ("from p import a as x", "p/a.py", "from p import a as x\n", "x.K()"),
        ("from p.q import a", "p/q/a.py", "from p.q import a\n", "a.K()"),
        ("a package", "p/a/__init__.py", "from p import a\n", "a.K()"),
        ("under src", "src/a.py", "import a\n", "a.K()"),
        ("from, under src", "src/p/a.py", "from p import a\n", "a.K()"),
        ("used after", "a.py", "import a\n", "a.K().run(a.z, a=1)"),
    ];
    for (name, home, import, call) in cases {
        let files = [made_abstract(home), uses(&format!("{import}\nk = {call}\n"))];
        assert_creation(name, "b.py", home, "line 3", &files);
    }
    for import in ["from . import a\n", "from ..p import a\n"] {
        let new = format!("{import}\nk = a.K()\n");
        let files = [made_abstract("p/a.py"), by_b("p/u.py", OLD, &new)];
        assert_creation(import, "p/u.py", "p/a.py", "line 3", &files);
    }
    for (import, call) in [("import p.a as x\n", "x.K()"), ("from p import a\n", "a.K()")] {
        let files = [
            made_abstract("p/a.py"),
            also("p/__init__.py", "x = 1\n"),
            uses(&format!("{import}\nk = {call}\n")),
        ];
        assert_creation("a plain package", "b.py", "p/a.py", "line 3", &files);
    }
}

#[test]
fn one_finding_for_all_the_calls_of_a_file() {
    let new = "import a\nfrom a import K\n\nx = K()\ny = a.K()\nz = [a.K(), K()]\n";
    let files = [made_abstract("a.py"), uses(new)];
    assert_creation("both ways", "b.py", "a.py", "lines 4, 5, 6", &files);
}

#[test]
fn a_test_that_expects_the_error_is_no_old_call() {
    let test = "import a\n\n\ndef test_k():\n    with pytest.raises(TypeError):\n        a.K()\n";
    let files = [
        made_abstract("a.py"),
        uses(NEW),
        by_a("t.py", "T = 0\n", test),
    ];
    assert_creation("raises", "b.py", "a.py", "line 5", &files);
}

#[test]
fn silent_when_the_module_name_is_bound_again() {
    let after = [
        ("assigned", "a = x\n"),
        ("a parameter", "def g(a):\n    return a.K()\n"),
        ("a loop", "for a in xs:\n    pass\n"),
        ("a local import", "def g():\n    import a\n"),
        ("a local variable", "def g():\n    a = x\n    return a.K()\n"),
        ("another import", "import z as a\n"),
        ("another from import", "from z import a\n"),
        ("a function", "def a():\n    return 1\n"),
        ("the class is set", "a.K = X\n"),
        ("the class is deleted", "del a.K\n"),
        ("setattr", "setattr(a, \"K\", X)\n"),
        ("another name", "y = a\n"),
        ("star import", "from z import *\n"),
    ];
    for (home, import) in [("a.py", "import a\n"), ("p/a.py", "from p import a\n")] {
        for (name, more) in after {
            let new = format!("{import}\n{more}\nk = a.K()\n");
            assert_silent(name, &[made_abstract(home), uses(&new)]);
        }
        for (name, new) in [
            ("in a function", format!("def f():\n    {import}    return a.K()\n")),
            (
                "in a try",
                format!("try:\n    {import}except ImportError:\n    pass\n\nk = a.K()\n"),
            ),
            ("in an if", format!("if x:\n    {import}\nk = a.K()\n")),
        ] {
            assert_silent(name, &[made_abstract(home), uses(&new)]);
        }
    }
}

#[test]
fn silent_when_it_may_be_another_class() {
    let files = [
        made_abstract("k.py"),
        also("a.py", "from k import K\n"),
        uses(NEW),
    ];
    assert_silent("a re-export", &files);
    let files = [
        made_abstract("a.py"),
        also("a/__init__.py", "x = 1\n"),
        uses(NEW),
    ];
    assert_silent("two files may be the module", &files);
    assert_silent("outside the merge", &[made_abstract("j.py"), uses(NEW)]);
    let cases = [
        ("only a.b is imported", "a/__init__.py", "import a.b\n", "a.K()"),
        ("two submodules", "p/a.py", "import p.a\nimport p.c\n", "p.a.K()"),
        ("only the package", "p/a.py", "import p\n", "p.a.K()"),
        ("the alias's old name", "a.py", "import a as x\n", "a.K()"),
        ("the target's old name", "p/a.py", "from p import a as x\n", "a.K()"),
        ("another package", "p/a.py", "from q import a\n", "a.K()"),
        ("a deeper name", "a.py", "import a\n", "a.z.K()"),
        ("a call's result", "a.py", "import a\n", "a.z().K()"),
        ("another class", "a.py", "import a\n", "a.J(a.K)"),
        ("no import", "a.py", "x = 1\n", "a.K()"),
    ];
    for (name, home, import, call) in cases {
        let files = [made_abstract(home), uses(&format!("{import}\nk = {call}\n"))];
        assert_silent(name, &files);
    }
}

#[test]
fn silent_when_the_package_may_bind_the_name() {
    let new = "from p import a\n\nk = a.K()\n";
    for path in ["p.py", "src/p.py"] {
        let files = [made_abstract("p/a.py"), also(path, "x = 1\n"), uses(new)];
        assert_silent(path, &files);
    }
    let broken = format!("from .c import a\n\n\n{BROKEN}");
    for init in [
        "a = 1\n",
        "from .c import *\n",
        "def __getattr__(name):\n    return 1\n",
        "globals().update(x)\n",
        &broken,
    ] {
        let files = [
            made_abstract("p/a.py"),
            also("p/__init__.py", init),
            uses(new),
        ];
        assert_silent(init, &files);
    }
}

#[test]
fn silent_when_the_call_may_be_there_to_fail() {
    let cases = [
        ("raises", "with pytest.raises(TypeError):\n    a.K()\n"),
        ("try", "try:\n    a.K()\nexcept TypeError:\n    pass\n"),
        ("lambda", "f = lambda: a.K()\n"),
        ("xfail", "@pytest.mark.xfail\ndef test_k():\n    a.K()\n"),
        ("patch", "@patch(\"a.K.run\")\ndef test_k():\n    a.K()\n"),
    ];
    for (home, import) in [("a.py", "import a\n"), ("p/a.py", "from p import a\n")] {
        for (name, call) in cases {
            let files = [made_abstract(home), uses(&format!("{import}\n{call}"))];
            assert_silent(name, &files);
        }
    }
}

#[test]
fn silent_when_the_merge_did_not_break_it() {
    let files = [
        made_abstract("a.py"),
        by_a("b.py", OLD, NEW),
        by_b("z.py", "x = 1\n", "x = 2\n"),
    ];
    assert_silent("one side did both", &files);
    assert_silent("abstract in base", &[also("a.py", ABSTRACT), uses(NEW)]);
    let more = format!("{NEW}\n\ny = 1\n");
    let files = [also("a.py", ABSTRACT), by_b("b.py", NEW, &more)];
    assert_silent("broken in base", &files);
    let files = [made_abstract("a.py"), by_b("b.py", NEW, &more)];
    assert_silent("the abstract side keeps the call", &files);
    let files = [
        made_abstract("a.py"),
        uses(NEW),
        by_a("v.py", "V = 0\n", NEW),
    ];
    assert_silent("the abstract side adds a call too", &files);
    let files = [
        made_abstract("a.py"),
        uses(NEW),
        by_a("v.py", "V = 0\n", &format!("{NEW}\n\n{BROKEN}")),
    ];
    assert_silent("a file that can't be read", &files);
}
