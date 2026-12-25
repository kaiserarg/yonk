//! A call of a Python dataclass through `import a as m`,
//! `from a import P as Q` or `from p import a`, added by one side while the
//! other side makes a field of the class required (bead yonk-1lp83.163). Git
//! merges these clean.
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::{parse::parse_entities, Language};

/// Git's line merge of the three texts, which must be clean.
fn git_merge(name: &str, [base, ours, theirs]: [&str; 3]) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("yonk-dataclass-alias-{}-{id}", std::process::id()));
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

/// A file as [base, the side that changes the class, the other side].
type File<'a> = (&'a str, [&'a str; 3]);

/// The findings of `check_merge` on git's merge, with each side as the one
/// that changes the class.
fn findings(name: &str, files: &[File]) -> [(MergeSide, Vec<Finding>); 2] {
    [MergeSide::Ours, MergeSide::Theirs].map(|side| {
        let texts: Vec<(&str, [&str; 3], String)> = files
            .iter()
            .map(|&(path, [base, changer, other])| {
                let texts = match side {
                    MergeSide::Ours => [base, changer, other],
                    MergeSide::Theirs => [base, other, changer],
                };
                (path, texts, git_merge(name, texts))
            })
            .collect();
        let versions: Vec<FileVersions> = texts
            .iter()
            .map(|(path, [base, ours, theirs], merged)| FileVersions {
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
        (side, check_merge(&versions))
    })
}

/// One [`FindingKind::MissingField`] in `path`, with this message after the name of the side that
/// changed the class; `{other}` is the side that added the call.
fn reports(name: &str, files: &[File], path: &str, message: &str) {
    for (side, found) in findings(name, files) {
        let (this, other) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.into()),
            kind: FindingKind::MissingField,
            symbol: "P".into(),
            side: Some(side),
            message: format!("{this} {}", message.replace("{other}", other)),
        };
        assert_eq!(found, [want], "{name}, {side:?}");
    }
}

fn silent(name: &str, files: &[File]) {
    for (side, found) in findings(name, files) {
        assert_eq!(found, [], "{name}, {side:?}");
    }
}

const OLD: &str = "from dataclasses import dataclass\n\n\n@dataclass\nclass P:\n    x: int\n";
const NEW: &str =
    "from dataclasses import dataclass\n\n\n@dataclass\nclass P:\n    x: int\n    y: int\n";
const NONE: &str = "x = 1\n";

/// The three imports that are followed, each with the path of the class, the
/// name the import binds, and the call.
const FORMS: [(&str, &str, &str, &str); 3] = [
    ("a.py", "import a as m", "m", "m.P(1)"),
    ("a.py", "from a import P as Q", "Q", "Q(1)"),
    ("p/a.py", "from p import a", "a", "a.P(1)"),
];

/// One side adds the field `y` in `home`, the other adds `caller` as `main.py`.
fn case<'a>(home: &'a str, caller: &'a str) -> Vec<File<'a>> {
    vec![(home, [OLD, NEW, OLD]), ("main.py", [NONE, NONE, caller])]
}

fn added(call: &str) -> String {
    format!("added the required field `y` to `P`, but {{other}} added `{call}`")
}

#[test]
fn reports_the_beads_cases() {
    for (name, home, caller, call) in [
        ("py-dataclass-alias", "a.py", "import a as m\n\nx = m.P(1)\n", "m.P(1)"),
        ("py-dataclass-from-as", "a.py", "from a import P as Q\n\nx = Q(1)\n", "Q(1)"),
        ("py-dataclass-package", "p/a.py", "from p import a\n\nx = a.P(1)\n", "a.P(1)"),
    ] {
        let mut files = case(home, caller);
        if home.starts_with("p/") {
            files.push(("p/__init__.py", ["", "", ""]));
        }
        reports(name, &files, "main.py", &added(call));
    }
}

#[rustfmt::skip]
#[test]
fn reports_other_ways_to_write_them() {
    for (name, home, caller, call) in [
        ("src", "src/p/a.py", "from p import a\n\nx = a.P(1)\n", "a.P(1)"),
        ("a package as the module", "p/a/__init__.py", "from p import a\n\nx = a.P(1)\n", "a.P(1)"),
        ("a nested package", "p/q/a.py", "from p.q import a\n\nx = a.P(1)\n", "a.P(1)"),
        ("a class in a package", "p/a.py", "from p.a import P as Q\n\nx = Q(1)\n", "Q(1)"),
        ("the same name", "a.py", "from a import P as P\n\nx = P(1)\n", "P(1)"),
        ("in parentheses", "a.py", "from a import (\n    P as Q,\n)\n\nx = Q(1)\n", "Q(1)"),
        ("another P as well", "a.py", "from a import P as Q\nfrom z import P\n\nx = [P(1), Q(1)]\n", "Q(1)"),
        ("an unrelated P()", "a.py", "import a as m\n\n\ndef f(self):\n    self.P()\n    b.P()\n    return m.P(1)\n", "m.P(1)"),
        ("in a function", "p/a.py", "from p import a\n\n\ndef f():\n    return a.P(1)\n", "a.P(1)"),
        ("beside other aliases", "a.py", "import numpy as np, a as m\n\nx = m.P(1)\n", "m.P(1)"),
    ] {
        reports(name, &case(home, caller), "main.py", &added(call));
    }
    let both = "from a import P, P as Q\n\nx = [P(1), Q(1)]\n";
    reports("both names", &case("a.py", both), "main.py",
        "added the required field `y` to `P`, but {other} added `P(1)` and 1 more such call");
}

#[test]
fn reports_an_init_that_binds_other_names() {
    let mut files = case("p/a.py", "from p import a\n\nx = a.P(1)\n");
    let init = "from .b import c\n\nd = 1\n";
    files.push(("p/__init__.py", [init; 3]));
    // Another package with a module of that name, and an unreadable file.
    files.push(("q/a.py", ["P = str\n"; 3]));
    files.push(("notes.ipynb", ["nothing\n"; 3]));
    reports("other names", &files, "main.py", &added("a.P(1)"));
}

#[test]
fn reports_a_keyword_only_field() {
    let new = OLD.replace("@dataclass", "@dataclass(kw_only=True)");
    for (home, import, _, call) in FORMS {
        let caller = format!("{import}\n\nx = {call}\n");
        let files = [(home, [OLD, &new, OLD]), ("main.py", [NONE, NONE, &caller])];
        for (side, found) in findings(import, &files) {
            assert_eq!(found.len(), 1, "{import}: {found:?}");
            assert_eq!(found[0].kind, FindingKind::ArityMismatch, "{import}");
            assert_eq!(found[0].side, Some(side), "{import}");
            assert!(found[0].message.contains(&format!("`{call}`")), "{found:?}");
        }
    }
}

/// `{i}` is the import, `{n}` the name it binds and `{c}` the call.
#[rustfmt::skip]
#[test]
fn quiet_when_the_name_or_the_call_is_unsure() {
    for (name, template) in [
        // The name is bound again.
        ("rebound", "{i}\n\n{n} = f({n})\nx = {c}\n"),
        ("rebound in a function", "{i}\n\n\ndef f():\n    {n} = g()\n    return {c}\n"),
        ("imported twice", "{i}\n{i}\n\nx = {c}\n"),
        ("imported from elsewhere too", "{i}\nfrom z import {n}\n\nx = {c}\n"),
        ("aliased from elsewhere too", "{i}\nimport z as {n}\n\nx = {c}\n"),
        ("parameter", "{i}\n\n\ndef f({n}):\n    return {c}\n"),
        ("for target", "{i}\n\nfor {n} in A:\n    {c}\n"),
        ("with target", "{i}\n\nwith f() as {n}:\n    {c}\n"),
        ("walrus", "{i}\n\nif ({n} := f()):\n    {c}\n"),
        ("deleted", "{i}\n\ndel {n}\nx = {c}\n"),
        ("global", "{i}\n\n\ndef f():\n    global {n}\n    return {c}\n"),
        ("own class", "{i}\n\n\nclass {n}:\n    pass\n\n\nx = {c}\n"),
        ("star import", "{i}\nfrom z import *\n\nx = {c}\n"),
        // The import is not certain.
        ("import in try", "try:\n    {i}\nexcept ImportError:\n    pass\n\nx = {c}\n"),
        ("import under if", "if A:\n    {i}\n\nx = {c}\n"),
        ("import in a function", "def f():\n    {i}\n    return {c}\n"),
        // The call itself.
        ("in try", "{i}\n\ntry:\n    x = {c}\nexcept TypeError:\n    x = None\n"),
        ("pytest.raises", "{i}\n\n\ndef test():\n    with pytest.raises(TypeError):\n        {c}\n"),
        ("setattr", "{i}\n\nsetattr({n}, NAME, A)\nx = {c}\n"),
        ("*args", "{i}\n\nx = {*}\n"),
        ("**kwargs", "{i}\n\nx = {**}\n"),
        ("all fields set", "{i}\n\nx = {2}\n"),
    ] {
        for (home, import, bound, call) in FORMS {
            let caller = template
                .replace("{i}", import)
                .replace("{n}", bound)
                .replace("{c}", call)
                .replace("{*}", &call.replace("(1)", "(*A)"))
                .replace("{**}", &call.replace("(1)", "(1, **A)"))
                .replace("{2}", &call.replace("(1)", "(1, 2)"));
            silent(&format!("{name}: {import}"), &case(home, &caller));
        }
    }
}

#[test]
fn quiet_for_a_class_with_a_base() {
    let [old, new] = [OLD, NEW].map(|t| t.replace("class P:", "class P(Base):"));
    for (home, import, _, call) in FORMS {
        let caller = format!("{import}\n\nx = {call}\n");
        let files = [(home, [&*old, &new, &old]), ("main.py", [NONE, NONE, &caller])];
        silent(import, &files);
    }
}

#[rustfmt::skip]
#[test]
fn quiet_when_something_is_replaced() {
    for (name, home, caller) in [
        ("Q.__init__", "a.py", "from a import P as Q\n\nQ.__init__ = f\nx = Q(1)\n"),
        ("Q.__new__", "a.py", "from a import P as Q\n\nQ.__new__.__defaults__ = f\nx = Q(1)\n"),
        ("m.P.__init__", "a.py", "import a as m\n\nm.P.__init__ = f\nx = m.P(1)\n"),
        ("m.P", "a.py", "import a as m\n\nm.P = f\nx = m.P(1)\n"),
        ("a.P", "p/a.py", "from p import a\n\na.P = f\nx = a.P(1)\n"),
        ("sys.modules, alias", "a.py", "import sys\nimport a as m\n\nsys.modules[\"a\"] = f\nx = m.P(1)\n"),
        ("sys.modules, package", "p/a.py", "import sys\nfrom p import a\n\nsys.modules[\"p.a\"] = f\nx = a.P(1)\n"),
    ] {
        silent(name, &case(home, caller));
    }
    for (home, import, _, call) in FORMS {
        let caller = format!("{import}\n\nx = {call}\n");
        for (path, text) in [
            ("third.py", "from a import P as R\n\nR.__init__ = f\n"),
            ("third.py", "from a import P as \\\n    Ré\n\nRé.__new__ = f\n"),
            ("third.ipynb", "é = 1\nfrom a import P  as  R\nR.__init__ = f\n"),
        ] {
            let mut files = case(home, &caller);
            files.push((path, [text; 3]));
            silent(&format!("{import}, {text}"), &files);
        }
    }
}

#[test]
fn quiet_when_the_package_may_bind_the_name() {
    let caller = "from p import a\n\nx = a.P(1)\n";
    for init in [
        "a = 1\n",
        "from .b import a\n",
        "from .a import P\n",
        "from z import *\n",
        "def __getattr__(name):\n    return f(name)\n",
        "globals().update(A)\n",
        "__path__ = f()\n",
    ] {
        for init in [[init; 3], ["", init, ""], ["", "", init]] {
            let mut files = case("p/a.py", caller);
            files.push(("p/__init__.py", init));
            silent(init[2], &files);
        }
    }
    // It may be the `__init__.py`: the path of an unreadable file is unknown.
    let mut files = case("p/a.py", caller);
    files.push(("other.ipynb", ["a = 1\n"; 3]));
    silent("unreadable", &files);
}

#[test]
fn quiet_when_two_files_may_be_the_module() {
    let package = "from p import a\n\nx = a.P(1)\n";
    let alias = "import a as m\n\nx = m.P(1)\n";
    let renamed = "from a import P as Q\n\nx = Q(1)\n";
    for (home, path, caller) in [
        ("p/a.py", "p/a/__init__.py", package),
        ("p/a/__init__.py", "p/a.py", package),
        ("p/a.py", "src/p/a.py", package),
        ("p/a.py", "tools/p/a.py", package),
        ("p/a.py", "p.py", package),
        ("p/a.py", "tools/p.py", package),
        ("p/a.py", "tools/p/__init__.py", package),
        ("a.py", "a/__init__.py", alias),
        ("a.py", "tools/a.py", alias),
    ] {
        for text in ["", "P = str\n"] {
            let mut files = case(home, caller);
            files.push((path, [text; 3]));
            silent(path, &files);
        }
    }
    let mut files = case("a.py", renamed);
    files.push(("src/a.py", ["P = str\n"; 3]));
    silent("src/a.py", &files);
}

#[rustfmt::skip]
#[test]
fn quiet_for_what_is_not_followed() {
    for (name, home, caller) in [
        ("import p.a", "p/a.py", "import p.a\n\nx = p.a.P(1)\n"),
        ("import p.a as m", "p/a.py", "import p.a as m\n\nx = m.P(1)\n"),
        ("from p import a as m", "p/a.py", "from p import a as m\n\nx = m.P(1)\n"),
        ("from . import a", "a.py", "from . import a\n\nx = a.P(1)\n"),
        ("import a in a package", "p/a.py", "import a\n\nx = a.P(1)\n"),
        ("another module as m", "a.py", "import z as m\n\nx = m.P(1)\n"),
        ("another a as m", "a.py", "import z.a as m\n\nx = m.P(1)\n"),
        ("P of another module", "a.py", "from z import P as Q\n\nx = Q(1)\n"),
        ("another class as P", "a.py", "from a import R as P\n\nx = P(1)\n"),
        ("a of another package", "p/a.py", "from q import a\n\nx = a.P(1)\n"),
        ("a top-level module", "a.py", "from p import a\n\nx = a.P(1)\n"),
        ("a deeper module", "p/q/a.py", "from q import a\n\nx = a.P(1)\n"),
    ] {
        silent(name, &case(home, caller));
    }
}

#[test]
fn quiet_when_the_merge_is_not_the_cause() {
    for (home, import, _, call) in FORMS {
        let caller = format!("{import}\n\nx = {call}\n");
        let broken = caller.replace("(1)", "()");
        let [edited, broken_edited] = [&caller, &broken].map(|t| format!("{t}z = 1\n"));
        let (caller, broken) = (&*caller, &*broken);
        let class = [OLD, NEW, OLD];
        for (name, class, main) in [
            ("both changes on one side", class, [NONE, caller, NONE]),
            ("only the call was added", [OLD; 3], [NONE, NONE, caller]),
            ("only the class changed", class, [caller; 3]),
            ("broken in base", class, [broken, broken, &broken_edited]),
            ("broken on the calling side", class, [NONE, NONE, broken]),
            ("an old call", class, [caller, caller, &edited]),
            ("both sides changed the class", [OLD, NEW, NEW], [NONE, NONE, caller]),
        ] {
            silent(&format!("{name}: {import}"), &[(home, class), ("main.py", main)]);
        }
    }
}

/// The changing side already breaks the old call, which the other side writes
/// in another way.
#[test]
fn quiet_for_a_rewritten_call() {
    let new = "from p import a\n\nx = a.P(1)\n";
    for old in [
        "import p.a\n\nx = p.a.P(1)\n",
        "import p.a as m\n\nx = m.P(1)\n",
        "from p import a as m\n\nx = m.P(1)\n",
        "from p.a import P\n\nx = P(1)\n",
        "from p.a import P as Q\n\nx = Q(1)\n",
    ] {
        silent(old, &[("p/a.py", [OLD, NEW, OLD]), ("main.py", [old, old, new])]);
    }
    let old = "import a\n\nx = a.P(1)\n";
    for new in ["import a as m\n\nx = m.P(1)\n", "from a import P as Q\n\nx = Q(1)\n"] {
        silent(new, &[("a.py", [OLD, NEW, OLD]), ("main.py", [old, old, new])]);
    }
}
