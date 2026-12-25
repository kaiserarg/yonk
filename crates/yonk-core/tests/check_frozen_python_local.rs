//! A Python dataclass that one side makes `frozen=True` while the other side
//! adds a write to a field of a local `p = P(..)` in a function (bead
//! yonk-1lp83.279). Git merges these clean.
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::{parse::parse_entities, Language};

/// Git's line merge of the three texts, which must be clean.
fn git_merge(name: &str, base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("yonk-frozen-py-local-{}-{id}", std::process::id()));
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

const PLAIN: &str = "from dataclasses import dataclass\n\n@dataclass\nclass P:\n    x: int\n";
const FROZEN: &str =
    "from dataclasses import dataclass\n\n@dataclass(frozen=True)\nclass P:\n    x: int\n";
/// The bead's `b.py`, before and after.
const OLD: &str = "def z():\n    return 0\n";
const WRITER: &str = "from a import P\n\ndef z():\n    p = P(1)\n    p.x = 2\n    return p.x\n";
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

/// `b.py`, which the other side changes from `before` to `after`.
fn b<'a>(before: &'a str, after: &'a str) -> File<'a> {
    ("b.py", [before, before, after])
}

/// A `b.py` whose function `f` has the lines of `body`.
fn function(body: &str) -> String {
    let mut out = "from a import P\n\n\ndef f(q):\n".to_string();
    for line in body.lines() {
        out.push_str(&format!("    {line}\n"));
    }
    out
}

/// [`reports`] for a new function with `body`, whose write is `write`.
fn body_reports(name: &str, body: &str, write: &str) {
    let rest = format!("added the write `{write}`");
    reports(name, &[A, b(OLD, &function(body))], "b.py", &rest);
}

/// [`silent`] for a new function with each body.
fn bodies_silent(cases: &[(&str, &str)]) {
    for (name, body) in cases {
        silent(name, &[A, b(OLD, &function(body))]);
    }
}

// `yonk check` exits 2 on a `MissingField`, which `reports` compares.
#[test]
fn reports_the_smallest_case() {
    let main = ("main.py", ["import b\nb.z()\n"; 3]);
    let files = [A, b(OLD, WRITER), main];
    reports("py-frozen-local", &files, "b.py", "added the write `p.x = 2`");
}

#[test]
fn reports_other_writes_and_places() {
    for write in ["p.x += 1", "del p.x"] {
        body_reports(write, &format!("p = P(1)\n{write}"), write);
    }
    for (name, body) in [
        ("one line", "p = P(1); p.x = 2"),
        ("if after the binding", "p = P(1)\nif q:\n    p.x = 2"),
        ("both in a loop", "for i in q:\n    p = P(i)\n    p.x = 2"),
        ("both in an if", "if q:\n    p = P(1)\n    p.x = 2"),
        ("harmless with", "p = P(1)\nwith q:\n    p.x = 2"),
        ("nested function", "def g():\n    p = P(1)\n    p.x = 2\ng()"),
    ] {
        body_reports(name, body, "p.x = 2");
    }
    let alias = WRITER.replace("import P", "import P as R").replace("P(1)", "R(1)");
    reports("alias", &[A, b(OLD, &alias)], "b.py", "added the write `p.x = 2`");
    let method = "from a import P\n\n\nclass C:\n    def f(self):\n        p = P(1)\n        p.x = 2\n";
    reports("method", &[A, b(OLD, method)], "b.py", "added the write `p.x = 2`");
}

#[test]
fn reports_a_function_in_the_file_of_the_class() {
    let gap = "\n\nA = 1\nB = 2\nC = 3\n";
    let [old, frozen] = [PLAIN, FROZEN].map(|t| format!("{t}{gap}"));
    let new = format!("{old}\n\ndef f():\n    p = P(1)\n    p.x = 2\n");
    let file = ("a.py", [old.as_str(), &frozen, &new]);
    reports("one file", &[file], "a.py", "added the write `p.x = 2`");
}

#[test]
fn ignores_a_name_that_is_bound_again() {
    bodies_silent(&[
        ("before the write", "p = P(1)\np = q\np.x = 2"),
        ("after the write", "p = P(1)\np.x = 2\np = q"),
        ("twice the class", "p = P(1)\np = P(2)\np.x = 2"),
        ("for", "p = P(1)\nfor p in q:\n    p.x = 2"),
        ("with", "p = P(1)\nwith q as p:\n    p.x = 2"),
        ("walrus", "p = P(1)\nprint(p := q)\np.x = 2"),
        ("del", "p = P(1)\ndel p\np.x = 2"),
        ("global", "global p\np = P(1)\np.x = 2"),
        ("nonlocal", "p = P(1)\ndef g():\n    nonlocal p\n    p = q\ng()\np.x = 2"),
        ("parameter", "q = P(1)\nq.x = 2"),
    ]);
}

#[test]
fn ignores_a_guarded_write() {
    bodies_silent(&[
        ("except", "p = P(1)\ntry:\n    p.x = 2\nexcept AttributeError:\n    pass"),
        ("finally", "p = P(1)\ntry:\n    p.x = 2\nfinally:\n    q()"),
        ("all in try", "try:\n    p = P(1)\n    p.x = 2\nexcept AttributeError:\n    pass"),
        ("raises", "p = P(1)\nwith pytest.raises(AttributeError):\n    p.x = 2"),
    ]);
    let xfail = function("p = P(1)\np.x = 2").replace("def f", "@pytest.mark.xfail\ndef f");
    silent("xfail", &[A, b(OLD, &xfail)]);
}

#[test]
fn ignores_a_class_that_may_be_writable() {
    let own = "\n    def __setattr__(self, name, value):\n        self.__dict__[name] = value\n";
    let [plain, frozen] = [PLAIN, FROZEN].map(|t| format!("{t}{own}"));
    silent("__setattr__", &[("a.py", [&plain, &frozen, &plain]), b(OLD, WRITER)]);
    let heir = "from a import P\n\n\nclass Q(P):\n    pass\n";
    silent("subclass", &[A, b(OLD, WRITER), ("c.py", [heir; 3])]);
}

#[test]
fn ignores_an_unclear_receiver() {
    bodies_silent(&[
        ("factory", "p = make()\np.x = 2"),
        ("method of the class", "p = P.make()\np.x = 2"),
        ("chained", "r = p = P(1)\np.x = 2"),
        ("chained first", "p = r = P(1)\np.x = 2"),
        ("tuple", "p, r = P(1), 2\np.x = 2"),
        ("conditional", "p = P(1) if q else q\np.x = 2"),
        ("await", "p = await P(1)\np.x = 2"),
        ("other annotation", "p: Any = P(1)\np.x = 2"),
        ("before the binding", "p.x = 2\np = P(1)"),
        ("bound in if", "if q:\n    p = P(1)\np.x = 2"),
        ("other branch", "if q:\n    p = P(1)\nelse:\n    p.x = 2"),
        ("bound in a class", "class C:\n    p = P(1)\np.x = 2"),
        ("written in a nested function", "p = P(1)\ndef g():\n    p.x = 2\ng()"),
        ("object.__setattr__", "p = P(1)\nobject.__setattr__(p, 'x', 2)"),
    ]);
    let dotted = WRITER.replace("from a import P", "import a").replace("P(1)", "a.P(1)");
    for (name, after) in [
        ("a.P", dotted),
        ("class bound twice", format!("{WRITER}\nP = 1\n")),
        ("star import", format!("from c import *\n{WRITER}")),
        ("another module", WRITER.replace("from a", "from c")),
    ] {
        silent(name, &[A, b(OLD, &after)]);
    }
}

#[test]
fn ignores_both_changes_on_one_side() {
    silent("one side", &[A, ("b.py", [OLD, WRITER, OLD])]);
}

#[test]
fn ignores_what_was_broken_before() {
    let edited = FROZEN.replace("@dataclass(", "# frozen\n@dataclass(");
    let a = ("a.py", [FROZEN, &edited, FROZEN]);
    silent("frozen in base", &[a, b(OLD, WRITER)]);
    let grown = format!("{WRITER}\n\nB = 1\n");
    silent("old write", &[A, b(WRITER, &grown)]);
    let own = function("p = P(1)\np.x = 1");
    silent("own write", &[A, b(OLD, WRITER), ("c.py", ["", &own, ""])]);
}

#[test]
fn ignores_an_old_write_that_became_readable() {
    let old = function("p = make()\np.x = 2");
    let new = function("p = P(1)\np.x = 2");
    silent("new binding", &[A, b(&old, &new)]);
}
