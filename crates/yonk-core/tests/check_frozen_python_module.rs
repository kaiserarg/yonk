//! A Python dataclass that one side makes `frozen=True` while the other side
//! adds a write to a field of a local `p = a.P(..)`, made through the module
//! after `import a` (bead yonk-1lp83.319). Git merges these clean.
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::{parse::parse_entities, Language};

/// Git's line merge of the three texts, which must be clean.
fn git_merge(name: &str, base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("yonk-frozen-py-module-{}-{id}", std::process::id()));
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

/// `check_merge` on git's merge of `files`, each as [base, ours, theirs].
fn check_files(name: &str, files: &[(&str, [String; 3])]) -> Vec<Finding> {
    let merged: Vec<String> = files
        .iter()
        .map(|(_, [base, ours, theirs])| git_merge(name, base, ours, theirs))
        .collect();
    let files: Vec<FileVersions> = files
        .iter()
        .zip(&merged)
        .map(|((path, [base, ours, theirs]), merged)| FileVersions {
            path,
            base,
            ours,
            theirs,
            merged,
        })
        .collect();
    for f in &files {
        for src in [f.base, f.ours, f.theirs, f.merged] {
            let parsed = parse_entities(Language::Python, src);
            assert!(parsed.is_ok(), "{name}: {parsed:?}\n{src}");
        }
    }
    check_merge(&files)
}

/// The bead's `a.py`, before and after.
const PLAIN: &str = "from dataclasses import dataclass\n\n\n@dataclass\nclass P:\n    x: int\n";
const FROZEN: &str =
    "from dataclasses import dataclass\n\n\n@dataclass(frozen=True)\nclass P:\n    x: int\n";
/// The bead's `u.py`, before and after.
const OLD: &str = "Z = 1\n";
const WRITER: &str = "import a\n\nZ = 1\n\n\ndef g():\n    p = a.P(1)\n    p.x = 2\n\n\ng()\n";
const A: File = ("a.py", [PLAIN, FROZEN, PLAIN]);

/// A file as [base, the freezing side, the other side].
type File<'a> = (&'a str, [&'a str; 3]);

/// The findings, once with each side as the freezing one.
fn both(name: &str, files: &[File]) -> [(MergeSide, Vec<Finding>); 2] {
    [MergeSide::Ours, MergeSide::Theirs].map(|side| {
        let files: Vec<_> = files
            .iter()
            .map(|&(path, [base, x, y])| {
                let texts = match side {
                    MergeSide::Ours => [base, x, y],
                    MergeSide::Theirs => [base, y, x],
                };
                (path, texts.map(str::to_string))
            })
            .collect();
        (side, check_files(name, &files))
    })
}

/// One finding in `path`: the freezing side, then `rest` of the other one.
fn reports(name: &str, files: &[File], path: &str, rest: &str) {
    for (side, findings) in both(name, files) {
        let (this, other) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.into()),
            kind: FindingKind::MissingField,
            symbol: "P".into(),
            side: Some(side),
            message: format!("{this} made the dataclass `P` frozen, but {other} {rest}"),
        };
        assert_eq!(findings, [want], "{name}, {side:?}");
    }
}

fn silent(name: &str, files: &[File]) {
    for (side, findings) in both(name, files) {
        assert_eq!(findings, [], "{name}, {side:?}");
    }
}

/// `u.py`, which the other side changes from `before` to `after`.
fn u<'a>(before: &'a str, after: &'a str) -> File<'a> {
    ("u.py", [before, before, after])
}

/// A `u.py` with the line `import`, whose function `f` has the lines of
/// `body`, from line 5 on.
fn importing(import: &str, body: &str) -> String {
    let mut out = format!("{import}\n\n\ndef f(q):\n");
    for line in body.lines() {
        out.push_str(&format!("    {line}\n"));
    }
    out
}

fn function(body: &str) -> String {
    importing("import a", body)
}

/// [`reports`] for a new `u.py`, with the end of the message.
fn file_reports(name: &str, after: &str, write: &str) {
    let rest = format!("added the write {write}");
    reports(name, &[A, u("", after)], "u.py", &rest);
}

/// [`silent`] for a new function with each body.
fn bodies_silent(cases: &[(&str, &str)]) {
    for (name, body) in cases {
        silent(name, &[A, u("", &function(body))]);
    }
}

/// [`silent`] for each new `u.py`.
fn files_silent(cases: &[(&str, String)]) {
    for (name, after) in cases {
        silent(name, &[A, u("", after)]);
    }
}

const BODY: &str = "p = a.P(1)\np.x = 2";

// `yonk check` exits 2 on a `MissingField`, which `reports` compares.
#[test]
fn reports_the_smallest_case() {
    let rest = "added the write `p.x = 2` on line 8";
    reports("py-frozen-module", &[A, u(OLD, WRITER)], "u.py", rest);
}

#[test]
fn reports_other_writes_and_places() {
    let alias = importing("import a as m", "p = m.P(1)\np.x = 2");
    file_reports("alias", &alias, "`p.x = 2` on line 6");
    let several = importing("import os, a", BODY);
    file_reports("two modules", &several, "`p.x = 2` on line 6");
    for (body, write) in [
        ("p = a.P(1)\np.x += 1", "`p.x += 1` on line 6"),
        ("p = a.P(1)\ndel p.x", "`del p.x` on line 6"),
        ("p = a.P(1)\nif q:\n    p.x = 2", "`p.x = 2` on line 7"),
        ("p = a.P(1)\np.x = 2\np.x = 3", "`p.x = 2` on line 6 and 1 more such write"),
    ] {
        file_reports(body, &function(body), write);
    }
    let method = "import a\n\n\nclass C:\n    def f(self):\n        p = a.P(1)\n        p.x = 2\n";
    file_reports("method", method, "`p.x = 2` on line 7");
}

#[test]
fn ignores_a_guarded_write() {
    bodies_silent(&[
        ("except", "p = a.P(1)\ntry:\n    p.x = 2\nexcept AttributeError:\n    pass"),
        ("finally", "p = a.P(1)\ntry:\n    p.x = 2\nfinally:\n    q()"),
        ("raises", "p = a.P(1)\nwith pytest.raises(AttributeError):\n    p.x = 2"),
    ]);
}

#[test]
fn ignores_an_instance_name_that_is_bound_again() {
    bodies_silent(&[
        ("between", "p = a.P(1)\np = q\np.x = 2"),
        ("for", "p = a.P(1)\nfor p in q:\n    p.x = 2"),
        ("with", "p = a.P(1)\nwith q as p:\n    p.x = 2"),
    ]);
}

#[test]
fn ignores_object_setattr() {
    bodies_silent(&[("setattr", "p = a.P(1)\nobject.__setattr__(p, \"x\", 2)")]);
}

#[test]
fn ignores_a_module_name_that_is_unclear() {
    let new = function(BODY);
    files_silent(&[
        ("bound in the module", format!("{new}\n\na = 1\n")),
        ("bound in the function", function(&format!("a = q\n{BODY}"))),
        ("bound in another function", format!("{new}\n\ndef h():\n    global a\n    a = 1\n")),
        ("parameter", new.replace("f(q)", "f(a)")),
        ("twice", format!("import a\n{new}")),
        ("submodule", format!("import a.b\n{new}")),
        ("in a try", importing("try:\n    import a\nexcept ImportError:\n    pass", BODY)),
        ("in a function", importing("import os", &format!("import a\n{BODY}"))),
        ("another module", importing("import c as a", BODY)),
        ("star import", format!("from c import *\n{new}")),
        ("sys.modules", format!("import sys\n{new}\n\nsys.modules[\"a\"] = 1\n")),
    ]);
}

#[test]
fn ignores_a_class_that_is_replaced() {
    let new = function(BODY);
    files_silent(&[
        ("assigned", format!("{new}\n\na.P = 1\n")),
        ("deleted", format!("{new}\n\ndel a.P\n")),
    ]);
    let fake = "import a\n\na.P = 1\n";
    silent("another file", &[A, u("", &new), ("c.py", [fake; 3])]);
}

#[test]
fn ignores_an_unclear_receiver() {
    bodies_silent(&[
        ("factory", "p = a.make()\np.x = 2"),
        ("deeper", "p = a.b.P(1)\np.x = 2"),
        ("method of the class", "p = a.P.make()\np.x = 2"),
        ("not a call", "p = a.P\np.x = 2"),
        ("bound in if", "if q:\n    p = a.P(1)\np.x = 2"),
    ]);
    files_silent(&[
        ("annotation", "import a\n\n\ndef f(p: a.P):\n    p.x = 2\n".to_string()),
        ("module level", format!("import a\n\n{BODY}\n")),
        ("package", importing("import pkg.a", "p = pkg.a.P(1)\np.x = 2")),
    ]);
}

#[test]
fn ignores_what_was_broken_before() {
    let edited = FROZEN.replace("@dataclass(", "# frozen\n@dataclass(");
    let a = ("a.py", [FROZEN, &edited, FROZEN]);
    silent("frozen in base", &[a, u(OLD, WRITER)]);
    let grown = format!("{WRITER}\n\nB = 1\n");
    silent("old write", &[A, u(WRITER, &grown)]);
    let own = function(BODY);
    silent("own write", &[A, u(OLD, WRITER), ("c.py", ["", &own, ""])]);
    silent("one side", &[A, ("u.py", [OLD, WRITER, OLD])]);
}

#[test]
fn ignores_an_old_write_in_another_style() {
    let new = function(BODY);
    let factory = function("p = a.make()\np.x = 2");
    silent("now readable", &[A, u(&factory, &new)]);
    let from = importing("from a import P", "p = P(1)\np.x = 2");
    silent("other import", &[A, u(&from, &new)]);
}
