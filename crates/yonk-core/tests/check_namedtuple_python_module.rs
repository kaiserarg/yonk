//! A Python named tuple that one side gives another field while the other side
//! adds a call `a.P(..)` with the old ones after `import a` (bead
//! yonk-1lp83.318). Git merges these clean.
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::{parse::parse_entities, Language};

/// Git's line merge of the three texts, which must be clean.
fn git_merge(name: &str, base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("yonk-namedtuple-py-module-{}-{id}", std::process::id()));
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

/// The unchanged files of a repository, all with the same text.
struct Repo(&'static [&'static str]);

impl RepoFiles for Repo {
    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        let has = |p: &String| self.0.contains(&p.as_str());
        paths
            .iter()
            .map(|p| has(p).then(|| "P = 1\n".to_string()))
            .collect()
    }
}

/// A file as (path, base, the side that changes the tuple, the other side).
type File = (&'static str, String, String, String);

/// The findings on git's merge of `files`, once with each side changing the
/// tuple.
fn findings(name: &str, files: &[File], repo: Option<&Repo>) -> [(MergeSide, Vec<Finding>); 2] {
    [MergeSide::Ours, MergeSide::Theirs].map(|side| {
        let sides: Vec<_> = files
            .iter()
            .map(|(path, base, changed, other)| match side {
                MergeSide::Ours => (*path, base, changed, other),
                MergeSide::Theirs => (*path, base, other, changed),
            })
            .collect();
        let merged: Vec<String> = sides
            .iter()
            .map(|(_, base, ours, theirs)| git_merge(name, base, ours, theirs))
            .collect();
        let versions: Vec<FileVersions> = sides
            .iter()
            .zip(&merged)
            .map(|(&(path, base, ours, theirs), merged)| FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            })
            .collect();
        for f in &versions {
            for src in [f.base, f.ours, f.theirs, f.merged] {
                let parsed = parse_entities(Language::Python, src);
                assert!(parsed.is_ok(), "{name}: {parsed:?}\n{src}");
            }
        }
        let found = match repo {
            Some(repo) => check_merge_in(&versions, repo),
            None => check_merge(&versions),
        };
        (side, found)
    })
}

/// One finding, of `kind` about `symbol` in `path`, that blames the side that
/// changed the tuple. `message` follows its name; `{other}` is the other side.
fn reports(name: &str, files: &[File], at: (&str, FindingKind, &str), message: &str) {
    for (side, found) in findings(name, files, None) {
        let (this, other) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        // Every kind but `BothEdited` makes `yonk check` exit 2.
        let want = Finding {
            path: Some(at.0.into()),
            kind: at.1,
            symbol: at.2.into(),
            side: Some(side),
            message: format!("{this} {}", message.replace("{other}", other)),
        };
        assert_eq!(found, [want], "{name}, {side:?}");
    }
}

fn silent(name: &str, files: &[File]) {
    for (side, found) in findings(name, files, None) {
        assert_eq!(found, [], "{name}, {side:?}");
    }
}

/// `path`, which only the side that changes the tuple edits.
fn tuple(path: &'static str, old: &str, new: &str) -> File {
    (path, old.into(), new.into(), old.into())
}

/// `path`, which only the other side edits.
fn user(path: &'static str, old: &str, new: &str) -> File {
    (path, old.into(), old.into(), new.into())
}

const Z: &str = "Z = 1\n";
const OLD: &str = "from collections import namedtuple\n\nP = namedtuple('P', ['x', 'y'])\n";
const NEW: &str = "from collections import namedtuple\n\nP = namedtuple('P', ['x', 'y', 'z'])\n";
const USER: &str = "import a\n\nZ = 1\n\n\ndef g():\n    return a.P(1, 2)\n\n\ng()\n";
const AT: (&str, FindingKind, &str) = ("u.py", FindingKind::MissingField, "P");
const CALLED: &str = "added the field `z` to the namedtuple `P`, but {other} added `a.P(1, 2)`";
const CLASS: &str = "from typing import NamedTuple\n\n\nclass P(NamedTuple):\n    x: int\n";

fn change() -> File {
    tuple("a.py", OLD, NEW)
}

/// `u.py`, where the other side adds `import a` and then `code`.
fn with(code: &str) -> File {
    user("u.py", Z, &format!("import a\n\n{code}\n"))
}

#[test]
fn reports_the_beads_case() {
    let files = [change(), user("u.py", Z, USER)];
    reports("py-namedtuple-module", &files, AT, CALLED);
}

#[rustfmt::skip]
#[test]
fn reports_calls_through_the_module() {
    for (name, code, shown) in [
        ("module", "import a\n\nO = a.P(1, 2)\n", "`a.P(1, 2)`"),
        ("module beside the name", "import a\nfrom a import P\n\nO = P(1, 2), a.P(1, 2)\n", "`P(1, 2)` and 1 more such call"),
        ("name beside the module", "import a\nfrom a import P\n\nO = a.P(1, 2), P(1, 2)\n", "`a.P(1, 2)` and 1 more such call"),
        ("keywords", "import a\n\nO = a.P(x=1, y=2)\n", "`a.P(x=1, y=2)`"),
        ("two modules", "import os, a\n\nO = a.P(1, 2)\n", "`a.P(1, 2)`"),
        ("P of another module", "import a\nfrom c import P\n\nO = P(1), a.P(1, 2)\n", "`a.P(1, 2)`"),
        ("other uses of the module", "import a\n\nN = a.N\nO = a.f(a.P(1, 2), a=a)\n", "`a.P(1, 2)`"),
    ] {
        let message = CALLED.replace("`a.P(1, 2)`", shown);
        reports(name, &[change(), user("u.py", Z, code)], AT, &message);
    }
}

#[test]
fn reports_in_other_directories() {
    let files = [tuple("src/a.py", OLD, NEW), user("u.py", Z, USER)];
    reports("src", &files, AT, CALLED);
    let files = [change(), user("t/u.py", Z, USER)];
    reports("caller in t", &files, ("t/u.py", AT.1, AT.2), CALLED);
}

/// The side that adds the field updates the calls it knows of.
#[test]
fn reports_a_call_added_beside_one_that_was_updated() {
    let c = tuple("c.py", USER, &USER.replace("(1, 2)", "(1, 2, 3)"));
    let files = [change(), user("u.py", Z, USER), c];
    reports("updated", &files, AT, CALLED);
}

/// `dataclass_python` reports the class, and this check not once more.
#[test]
fn reports_a_class_once() {
    let a = tuple("a.py", CLASS, &format!("{CLASS}    y: int\n"));
    let message = "added the required field `y` to `P`, but {other} added `a.P(1)`";
    reports("class", &[a, with("O = a.P(1)")], AT, message);
}

#[test]
fn quiet_when_the_field_has_a_default() {
    let new = NEW.replace("'z']", "'z'], defaults=(0,)");
    let files = [tuple("a.py", OLD, &new), user("u.py", Z, USER)];
    silent("defaults", &files);
    let a = tuple("a.py", CLASS, &format!("{CLASS}    y: int = 0\n"));
    silent("class", &[a, with("O = a.P(1)")]);
}

#[test]
fn quiet_when_the_arguments_are_unsure() {
    for call in ["a.P(*A)", "a.P(1, *A)", "a.P(1, **A)", "a.P(i for i in A)"] {
        silent(call, &[change(), with(&format!("O = {call}"))]);
    }
}

#[rustfmt::skip]
#[test]
fn quiet_when_the_module_is_bound_again_or_unsure() {
    for (name, code) in [
        ("assigned", "a = f()\nO = a.P(1, 2)"),
        ("parameter", "def g(a):\n    return a.P(1, 2)"),
        ("local", "def g():\n    a = f()\n    return a.P(1, 2)"),
        ("for", "for a in A:\n    a.P(1, 2)"),
        ("comprehension", "O = [a.P(1, 2) for a in A]"),
        ("with", "with f() as a:\n    a.P(1, 2)"),
        ("walrus", "O = (a := f()), a.P(1, 2)"),
        ("global", "def g():\n    global a\n    a = f()\n\n\nO = a.P(1, 2)"),
        ("del", "del a\nO = a.P(1, 2)"),
        ("function", "def a():\n    pass\n\n\nO = a.P(1, 2)"),
        ("imported twice", "import a\nO = a.P(1, 2)"),
        ("other module as a", "import z as a\nO = a.P(1, 2)"),
        ("from import", "from z import a\nO = a.P(1, 2)"),
        ("submodule", "import a.b\nO = a.P(1, 2)"),
        ("star import", "from z import *\nO = a.P(1, 2)"),
        ("attribute replaced", "a.P = f\nO = a.P(1, 2)"),
        ("attribute alias", "Q = a.P\nO = a.P(1, 2)"),
        ("attribute of self", "class K:\n    def g(self):\n        return self.a.P(1, 2)"),
        ("another object", "O = a.P(1, 2), x.P(3)"),
        ("another object first", "O = x.P(3), a.P(1, 2)"),
        ("result of a call", "O = a.P(1, 2), f().P(3)"),
        ("setattr", "setattr(a, 'P', f)\nO = a.P(1, 2)"),
    ] {
        silent(name, &[change(), with(code)]);
    }
    for (name, code) in [
        ("only in a function", "def g():\n    import a\n    return a.P(1, 2)\n"),
        ("only in an if", "if A:\n    import a\n\nO = a.P(1, 2)\n"),
        ("only in a try", "try:\n    import a\nexcept ImportError:\n    a = None\n\nO = a.P(1, 2)\n"),
        ("alias", "import a as m\n\nO = m.P(1, 2)\n"),
        ("only a submodule", "import a.b\n\nO = a.P(1, 2)\n"),
        ("no import", "O = a.P(1, 2)\n"),
        ("another module", "import c\n\nO = c.P(1, 2)\n"),
    ] {
        silent(name, &[change(), user("u.py", Z, code)]);
    }
}

/// A module that imports itself may be half loaded, so it is a doubt.
#[test]
fn quiet_in_the_file_of_the_tuple() {
    let pad = "\n\ndef pad():\n    one()\n    two()\n";
    let end = "\n\ndef g():\n    return a.P(1, 2)\n";
    let file = |text: &str, end: &str| format!("import a\n{text}{pad}{end}");
    let a = ("a.py", file(OLD, ""), file(NEW, ""), file(OLD, end));
    silent("home", &[a]);
}

#[test]
fn quiet_when_another_module_may_be_meant() {
    let files = |extra: &'static str| {
        let other = user(extra, "A = 1\n", "A = 2\n");
        [change(), user("u.py", Z, USER), other]
    };
    silent("package in the merge", &files("a/__init__.py"));
    silent("src in the merge", &files("src/a.py"));
    reports("unrelated file", &files("c.py"), AT, CALLED);

    let files = [change(), user("t/u.py", Z, USER)];
    let count = |repo: &'static [&'static str]| {
        findings("repository", &files, Some(&Repo(repo))).map(|(_, found)| found.len())
    };
    assert_eq!(count(&[]), [1, 1]);
    assert_eq!(count(&["a.py", "t/c.py"]), [1, 1], "the file itself");
    for hides in [&["a/__init__.py"], &["src/a.py"], &["t/a.py"]] {
        assert_eq!(count(hides), [0, 0], "{hides:?}");
    }
}

#[rustfmt::skip]
#[test]
fn quiet_when_the_call_may_be_meant_to_fail() {
    for (name, code) in [
        ("try", "try:\n    O = a.P(1, 2)\nexcept TypeError:\n    O = None"),
        ("pytest.raises", "def test():\n    with pytest.raises(TypeError):\n        a.P(1, 2)"),
        ("lambda", "O = lambda: a.P(1, 2)"),
        ("xfail", "@pytest.mark.xfail\ndef test():\n    a.P(1, 2)"),
        ("pytestmark", "pytestmark = pytest.mark.xfail\n\n\ndef test():\n    a.P(1, 2)"),
    ] {
        silent(name, &[change(), with(code)]);
    }
}

#[rustfmt::skip]
#[test]
fn quiet_when_the_merge_is_not_the_cause() {
    let edited = |s: &str| format!("{s}\n\nN = 1\n");
    let short = USER.replace("(1, 2)", "(1)");
    let long = USER.replace("(1, 2)", "(1, 2, 3)");
    for (name, files) in [
        ("broken on the calling side", vec![change(), user("u.py", Z, &short)]),
        ("broken in base", vec![change(), user("u.py", &short, &edited(&short))]),
        ("broken in base beside a new call", vec![change(), user("u.py", Z, USER), user("c.py", &short, &edited(&short))]),
        ("in base", vec![change(), user("u.py", USER, &edited(USER))]),
        ("one side only", vec![change(), tuple("u.py", Z, USER)]),
        ("broken by the changer elsewhere", vec![change(), user("u.py", Z, USER), tuple("c.py", Z, USER)]),
        ("both sides add the field", vec![("a.py", OLD.into(), NEW.into(), NEW.into()), user("u.py", Z, &long)]),
    ] {
        silent(name, &files);
    }
}

#[test]
fn quiet_about_an_unpacking_through_the_module() {
    let load = |fields: &str, call: &str| {
        format!("{CLASS}{fields}\n\ndef load():\n    return {call}\n")
    };
    let new = load("    y: int\n", "P(1, 2)");
    let a = tuple("a.py", &load("", "P(1)"), &new);
    silent("load", &[a, with("(x,) = a.load()")]);
}
