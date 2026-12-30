//! A Python named tuple of which one side renames or removes a field, while the
//! other side adds a `_replace` with the old name (bead yonk-1lp83.412). Git
//! merges these clean.
//! yonk-1lp83.258). Git merges these clean.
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
    let dir = std::env::temp_dir().join(format!("yonk-namedtuple-py-{}-{id}", std::process::id()));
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

const FACTORY: &str = "from collections import namedtuple\n\nP = namedtuple(\"P\", \"x y\")\n";
const CLASS: &str =
    "from typing import NamedTuple\n\n\nclass P(NamedTuple):\n    x: int\n    y: int\n";
const B: &str = "z = 1\n";

/// `b.py` after the other side added `code`.
fn added(code: &str) -> String {
    format!("from a import P\n\nz = 1\n\n\n{code}")
}

/// `a.py` that renames `x`, and `b.py` that gets `code`.
fn renamed(code: &str) -> [File; 2] {
    [
        tuple("a.py", FACTORY, &FACTORY.replace("x y", "left y")),
        user("b.py", B, &added(code)),
    ]
}

fn one(name: &str, files: &[File], path: &str, shown: &str) {
    let message =
        format!("removed the field `x` from the namedtuple `P`, but {{other}} added `{shown}`");
    reports(
        name,
        files,
        (path, FindingKind::MissingField, "P"),
        &message,
    );
}

#[test]
fn nt_replace() {
    let code = "q = P(1, 2)._replace(x=3)\n";
    one(
        "nt_replace",
        &renamed(code),
        "b.py",
        "P(1, 2)._replace(x=3)",
    );
}

#[test]
fn other_forms_are_reported() {
    let local = "def f():\n    p = P(1, 2)\n    print(p)\n    return p._replace(x=3)\n";
    one("local", &renamed(local), "b.py", "p._replace(x=3)");

    let removed = [
        tuple("a.py", FACTORY, &FACTORY.replace("x y", "y")),
        user("b.py", B, &added("q = P(1, 2)._replace(x=3)\n")),
    ];
    one("removed", &removed, "b.py", "P(1, 2)._replace(x=3)");

    for (name, new) in [
        ("class renamed", CLASS.replace("x: int", "left: int")),
        ("class removed", CLASS.replace("    x: int\n", "")),
    ] {
        let files = [
            tuple("a.py", CLASS, &new),
            user("b.py", B, &added("q = P(1, 2)._replace(x=3)\n")),
        ];
        // A class member may be reported as a broken reference instead.
        for (side, found) in findings(name, &files, None) {
            assert_eq!(found.len(), 1, "{name}, {side:?}: {found:?}");
        }
    }

    let module = [
        tuple("a.py", FACTORY, &FACTORY.replace("x y", "left y")),
        user(
            "b.py",
            B,
            "import a\n\nz = 1\n\n\nq = a.P(1, 2)._replace(x=3)\n",
        ),
    ];
    one("module", &module, "b.py", "a.P(1, 2)._replace(x=3)");

    let home = format!("{FACTORY}\n\nA = 1\nB = 2\nC = 3\n");
    let same = [(
        "a.py",
        home.clone(),
        home.replace("x y", "left y"),
        format!("{home}q = P(1, 2)._replace(x=3)\n"),
    )];
    one("same file", &same, "a.py", "P(1, 2)._replace(x=3)");
}

#[test]
fn a_value_that_is_not_surely_the_tuple_or_kwargs() {
    for code in [
        "def f(p):\n    return p._replace(x=3)\n",
        "def f(c):\n    p = P(1, 2)\n    if c:\n        p = other()\n    return p._replace(x=3)\n",
        "def f(p):\n    p = P(1, 2)\n    return p._replace(x=3)\n",
        "def f(o):\n    with o as p:\n        pass\n    p = P(1, 2)\n    return p._replace(x=3)\n",
        "def f():\n    p = P(1, 2)\n\n    def g():\n        nonlocal p\n        p = other()\n\n    g()\n    return p._replace(x=3)\n",
        "def f(c):\n    return (P(1, 2) if c else other())._replace(x=3)\n",
        "def f():\n    p = P(1, 2), 3\n    return p._replace(x=3)\n",
        "p = P(1, 2)\n\n\ndef f(p):\n    return p._replace(x=3)\n",
        "q = other()._replace(x=3)\nr = P(1, 2)\n",
        "def f(kw):\n    return P(1, 2)._replace(x=3, **kw)\n",
        "def f(a):\n    return P(*a)._replace(x=3)\n",
    ] {
        silent(code, &renamed(code));
    }
}

#[test]
fn fields_that_can_not_be_read_or_an_own_replace() {
    let code = "q = P(1, 2)._replace(x=3)\n";
    for (old, new) in [
        (
            "from collections import namedtuple\n\nP = namedtuple(\"P\", FIELDS)\n".to_string(),
            "from collections import namedtuple\n\nP = namedtuple(\"P\", OTHER)\n".to_string(),
        ),
        (
            format!("{FACTORY}P._replace = mine\n"),
            format!("{}P._replace = mine\n", FACTORY.replace("x y", "left y")),
        ),
        (
            format!(
                "{FACTORY}\n\nclass Q(P):\n    def _replace(self, **kw):\n        return self\n"
            ),
            format!(
                "{}\n\nclass Q(P):\n    def _replace(self, **kw):\n        return self\n",
                FACTORY.replace("x y", "left y")
            ),
        ),
    ] {
        let files = [tuple("a.py", &old, &new), user("b.py", B, &added(code))];
        silent(&old, &files);
    }
    let subclass = "class Q(P):\n    def _replace(self, **kw):\n        return self\n\n\nq = Q(1, 2)._replace(x=3)\n";
    silent("subclass", &renamed(subclass));
}

#[test]
fn a_use_that_is_there_to_fail() {
    for code in [
        "try:\n    q = P(1, 2)._replace(x=3)\nexcept ValueError:\n    q = None\n",
        "import pytest\n\n\ndef test_f():\n    p = P(1, 2)\n    with pytest.raises(ValueError):\n        p._replace(x=3)\n",
    ] {
        silent(code, &renamed(code));
    }
}

#[test]
fn a_use_broken_before_or_on_one_side_only() {
    // Already broken on the side that adds it.
    silent("unknown field", &renamed("q = P(1, 2)._replace(w=3)\n"));
    silent("bad constructor", &renamed("q = P(1)._replace(x=3)\n"));
    // Already in base.
    let code = added("q = P(1, 2)._replace(x=3)\n");
    let files = [
        tuple("a.py", FACTORY, &FACTORY.replace("x y", "left y")),
        user("b.py", &code, &format!("{code}w = 2\n")),
    ];
    silent("in base", &files);
    // The side that renames adds the new name.
    let files = [
        tuple("a.py", FACTORY, &FACTORY.replace("x y", "left y")),
        tuple("b.py", B, &added("q = P(1, 2)._replace(left=3)\n")),
    ];
    silent("one side only", &files);
    // The other field is kept.
    silent("kept field", &renamed("q = P(1, 2)._replace(y=3)\n"));
}
