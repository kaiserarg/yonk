//! A call `p.a.P(1)` after `import p.a`, and a call `Q(1)` of a plain subclass
//! `class Q(P)`, added by one side while the other side makes a field of the
//! Python dataclass `P` required (bead yonk-1lp83.281). Git merges these clean.
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::{parse::parse_entities, Language};

/// Git's line merge of the three texts, which must be clean.
fn git_merge(name: &str, [base, ours, theirs]: [&str; 3]) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("yonk-dataclass-dotted-sub-{}-{id}", std::process::id()));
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

/// One finding of this kind for `P` in `path`, with this message after the name of the side that
/// changed the class; `{other}` is the side that added the call. Both kinds
/// used here make `yonk check` exit 2.
fn reports_kind(name: &str, files: &[File], path: &str, kind: FindingKind, message: &str) {
    for (side, found) in findings(name, files) {
        let (this, other) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.into()),
            kind,
            symbol: "P".into(),
            side: Some(side),
            message: format!("{this} {}", message.replace("{other}", other)),
        };
        assert_eq!(found, [want], "{name}, {side:?}");
    }
}

fn reports(name: &str, files: &[File], path: &str, message: &str) {
    reports_kind(name, files, path, FindingKind::MissingField, message);
}

fn silent(name: &str, files: &[File]) {
    for (side, found) in findings(name, files) {
        assert_eq!(found, [], "{name}, {side:?}");
    }
}

const OLD: &str = "from dataclasses import dataclass\n\n@dataclass\nclass P:\n    x: int\n";
const NEW: &str =
    "from dataclasses import dataclass\n\n@dataclass\nclass P:\n    x: int\n    y: int\n";
const NONE: &str = "def z():\n    return 0\n";
const DOTTED: &str = "added the required field `y` to `P`, but {other} added `p.a.P(1)`";
const SUB: &str =
    "added the required field `y` to `P`, but {other} added `Q(1)` of the subclass `Q(P)`";

/// Both forms: the path of `P`, the code before the call, and the call.
const FORMS: [(&str, &str, &str); 2] = [
    ("p/a.py", "import p.a\n", "p.a.P(1)"),
    ("a.py", "from a import P\n\nclass Q(P):\n    pass\n", "Q(1)"),
];

/// One side adds the field `y` in `home`, the other changes `b.py` to `caller`.
fn case<'a>(home: &'a str, caller: &'a str) -> Vec<File<'a>> {
    vec![(home, [OLD, NEW, OLD]), ("b.py", [NONE, NONE, caller])]
}

#[rustfmt::skip]
#[test]
fn reports_the_beads_cases() {
    let main = "import b\nb.z()\n";
    let dotted = "import p.a\n\ndef z():\n    return p.a.P(1)\n";
    reports("py-dataclass-dotted", &[
        ("p/__init__.py", ["", "", ""]),
        ("p/a.py", [OLD, NEW, OLD]),
        ("b.py", [NONE, NONE, dotted]),
        ("main.py", [main; 3]),
    ], "b.py", DOTTED);
    let sub = "from a import P\n\nclass Q(P):\n    pass\n\ndef z():\n    return Q(1)\n";
    reports("py-dataclass-subclass-call", &[
        ("a.py", [OLD, NEW, OLD]),
        ("b.py", [NONE, NONE, sub]),
        ("main.py", [main; 3]),
    ], "b.py", SUB);
}

#[rustfmt::skip]
#[test]
fn reports_other_ways_to_write_the_module() {
    for (name, home, caller) in [
        ("src", "src/p/a.py", "import p.a\n\nx = p.a.P(1)\n"),
        ("a package as the module", "p/a/__init__.py", "import p.a\n\nx = p.a.P(1)\n"),
        ("two imports in one", "p/a.py", "import os, p.a\n\nx = p.a.P(1)\n"),
        ("beside import p.b", "p/a.py", "import p.a\nimport p.b\n\nx = p.a.P(1)\n"),
        ("beside import p", "p/a.py", "import p\nimport p.a\n\nx = p.a.P(1)\n"),
        ("a local a", "p/a.py", "import p.a\n\ndef f(a):\n    a = g(a)\n    return p.a.P(1)\n"),
    ] {
        reports(name, &case(home, caller), "b.py", DOTTED);
    }
    let mut files = case("p/q/a.py", "import p.q.a\n\nx = p.q.a.P(1)\n");
    files.push(("p/__init__.py", ["from .b import c\n"; 3]));
    files.push(("p/q/__init__.py", ["d = 1\n"; 3]));
    // Another package with a module of that name.
    files.push(("r/a.py", ["P = str\n"; 3]));
    reports("a nested package", &files, "b.py", &DOTTED.replace("p.a.P", "p.q.a.P"));
}

#[rustfmt::skip]
#[test]
fn reports_other_ways_to_write_the_subclass() {
    for (name, caller) in [
        ("one line", "from a import P\n\nclass Q(P): pass\n\nx = Q(1)\n"),
        ("a docstring and a method", "from a import P\n\nclass Q(P):\n    \"\"\"Text.\"\"\"\n\n    def m(self):\n        return self.x\n\nx = Q(1)\n"),
        ("an attribute", "from a import P\n\nclass Q(P):\n    y = 1\n    z: int\n\nx = Q(1)\n"),
        ("an unrelated class", "from a import P\n\nclass Q(P):\n    pass\n\n@f\nclass R(P):\n    pass\n\nx = [Q(1), R(1)]\n"),
    ] {
        reports(name, &case("a.py", caller), "b.py", SUB);
    }
    let two = "from a import P\n\nclass Q(P):\n    pass\n\nx = Q(1)\ny = Q(2)\n";
    let message = "added the required field `y` to `P`, but {other} added `Q(1)` and 1 more such call of the subclass `Q(P)`";
    reports("two calls", &case("a.py", two), "b.py", message);
    let long = format!("from a import P\n\nclass Q(P):\n    pass\n\nx = Q({})\n", "1".repeat(60));
    reports("a long call", &case("a.py", &long), "b.py", &SUB.replace("Q(1)", "Q(..)"));

    let old = "from a import P\n\nclass Q(P):\n    pass\n";
    let new = format!("{old}\nx = Q(1)\n");
    let files = [("a.py", [OLD, NEW, OLD]), ("b.py", [old, old, &new])];
    reports("Q in base", &files, "b.py", SUB);

    let rest = "\nA = 1\nB = 2\nC = 3\nD = 4\n";
    let [old, new] = [OLD, NEW].map(|t| format!("{t}{rest}"));
    let added = format!("{old}\nclass Q(P):\n    pass\n\nx = Q(1)\n");
    reports("Q in the file of P", &[("a.py", [&old, &new, &added])], "a.py", SUB);

    let old = "from typing import NamedTuple\n\nclass P(NamedTuple):\n    x: int\n";
    let new = format!("{old}    y: int\n");
    let caller = "from a import P\n\nclass Q(P):\n    pass\n\nx = Q(1)\n";
    let files = [("a.py", [old, &new, old]), ("b.py", [NONE, NONE, caller])];
    reports("NamedTuple", &files, "b.py", SUB);
}

/// What is unsure about `Q` says nothing about `P(1)` beside it.
#[rustfmt::skip]
#[test]
fn reports_the_class_beside_an_unclear_subclass() {
    let message = SUB.replace("`Q(1)` of the subclass `Q(P)`", "`P(1)`");
    for q in [
        "@f\nclass Q(P):\n    pass\n\nx = [P(1), Q(1)]\n",
        "class Q(P):\n    pass\n\nQ = f(Q)\nx = [P(1), Q(1)]\n",
        // Broken on the calling side.
        "class Q(P):\n    pass\n\nx = [P(1), Q()]\n",
    ] {
        let caller = format!("from a import P\n\n{q}");
        reports(q, &case("a.py", &caller), "b.py", &message);
    }
}

#[rustfmt::skip]
#[test]
fn reports_a_keyword_only_field() {
    let new = OLD.replace("@dataclass", "@dataclass(kw_only=True)");
    for ((home, before, call), message) in FORMS.into_iter().zip([DOTTED, SUB]) {
        let caller = format!("{before}\nx = {call}\n");
        let files = [(home, [OLD, &new, OLD]), ("b.py", [NONE, NONE, &caller])];
        let message = message.replace(
            "added the required field `y` to `P`",
            "made the field `x` of `P` keyword-only",
        );
        reports_kind(call, &files, "b.py", FindingKind::ArityMismatch, &message);
    }
}

#[rustfmt::skip]
#[test]
fn quiet_when_the_subclass_is_unclear() {
    for (name, code) in [
        ("own __init__", "class Q(P):\n    def __init__(self, x):\n        self.x = x\n"),
        ("__init__ = f", "class Q(P):\n    __init__ = f\n"),
        ("own __new__", "class Q(P):\n    def __new__(cls, x):\n        return f(x)\n"),
        ("exec", "class Q(P):\n    exec(A)\n"),
        ("decorator", "@f\nclass Q(P):\n    pass\n"),
        ("@dataclass", "from dataclasses import dataclass\n\n@dataclass\nclass Q(P):\n    pass\n"),
        ("metaclass", "class Q(P, metaclass=M):\n    pass\n"),
        ("second base", "class Q(P, R):\n    pass\n"),
        ("second base first", "class Q(R, P):\n    pass\n"),
        ("type parameters", "class Q[T](P):\n    pass\n"),
        ("Q.__init__ = f", "class Q(P):\n    pass\n\nQ.__init__ = f\n"),
        ("Q.__new__ = f", "class Q(P):\n    pass\n\nQ.__new__ = f\n"),
        ("setattr", "class Q(P):\n    pass\n\nsetattr(Q, NAME, f)\n"),
        ("rebound", "class Q(P):\n    pass\n\nQ = f(Q)\n"),
        ("defined twice", "class Q(P):\n    pass\n\nclass Q(R):\n    pass\n"),
        ("under if", "if A:\n    class Q(P):\n        pass\n"),
        ("P rebound", "P = f(P)\n\nclass Q(P):\n    pass\n"),
        ("star import", "from r import *\n\nclass Q(P):\n    pass\n"),
        ("subclass of a subclass", "class R(P):\n    pass\n\nclass Q(R):\n    pass\n"),
        ("xfail", "class Q(P):\n    pass\n\npytestmark = pytest.mark.xfail\n"),
    ] {
        let caller = format!("from a import P\n\n{code}\nx = Q(1)\n");
        silent(name, &case("a.py", &caller));
    }
    for (name, caller) in [
        ("parameter", "from a import P\n\nclass Q(P):\n    pass\n\ndef f(Q):\n    return Q(1)\n"),
        ("P of another module", "from r import P\n\nclass Q(P):\n    pass\n\nx = Q(1)\n"),
        ("Q(a.P)", "import a\n\nclass Q(a.P):\n    pass\n\nx = Q(1)\n"),
        ("an aliased P", "from a import P as R\n\nclass Q(R):\n    pass\n\nx = Q(1)\n"),
    ] {
        silent(name, &case("a.py", caller));
    }
    let hook = "\n    def __init_subclass__(cls):\n        cls.__init__ = f\n";
    let [old, new] = [OLD, NEW].map(|t| format!("{t}{hook}"));
    let caller = "from a import P\n\nclass Q(P):\n    pass\n\nx = Q(1)\n";
    silent("__init_subclass__", &[
        ("a.py", [&old, &new, &old]),
        ("b.py", [NONE, NONE, caller]),
    ]);
    let mut files = case("a.py", caller);
    files.push(("c.py", ["from b import Q as R\n\nR.__init__ = f\n"; 3]));
    silent("patched from another file", &files);
}

#[rustfmt::skip]
#[test]
fn quiet_when_the_module_is_unclear() {
    for (name, caller) in [
        ("p rebound", "import p.a\n\np = f(p)\nx = p.a.P(1)\n"),
        ("parameter p", "import p.a\n\ndef f(p):\n    return p.a.P(1)\n"),
        ("for p", "import p.a\n\nfor p in A:\n    p.a.P(1)\n"),
        ("p imported from elsewhere", "import p.a\nfrom r import p\n\nx = p.a.P(1)\n"),
        ("another module as p", "import p.a\nimport r as p\n\nx = p.a.P(1)\n"),
        ("p.a = f", "import p.a\n\np.a = f\nx = p.a.P(1)\n"),
        ("del p.a", "import p.a\n\ndel p.a\nx = p.a.P(1)\n"),
        ("p.a.P = f", "import p.a\n\np.a.P = f\nx = p.a.P(1)\n"),
        ("m = p.a", "import p.a\n\nm = p.a\nx = p.a.P(1)\n"),
        ("only import p", "import p\n\nx = p.a.P(1)\n"),
        ("only import p.b", "import p.b\n\nx = p.a.P(1)\n"),
        ("no import", "x = p.a.P(1)\n"),
        ("import in a function", "def f():\n    import p.a\n    return p.a.P(1)\n"),
        ("another import in a function", "import p.a\n\ndef f():\n    import p.b\n    return p.a.P(1)\n"),
        ("import in try", "try:\n    import p.a\nexcept ImportError:\n    pass\n\nx = p.a.P(1)\n"),
        ("import under if", "if A:\n    import p.a\n\nx = p.a.P(1)\n"),
        ("sys.modules", "import sys\nimport p.a\n\nsys.modules[\"p.a\"] = f\nx = p.a.P(1)\n"),
        ("setattr", "import p.a\n\nsetattr(p, NAME, f)\nx = p.a.P(1)\n"),
        ("import p.a as m", "import p.a as m\n\nx = m.P(1)\n"),
        ("self.a", "import p.a\n\ndef f(self):\n    return self.a.P(1)\n"),
        ("a of another package", "import q.a\n\nx = q.a.P(1)\n"),
        ("a call before the dot", "import p.a\n\nx = p().a.P(1)\n"),
    ] {
        silent(name, &case("p/a.py", caller));
    }
}

#[rustfmt::skip]
#[test]
fn quiet_when_a_package_may_bind_the_name() {
    let caller = "import p.a\n\nx = p.a.P(1)\n";
    for init in ["a = 1\n", "from .a import P\n", "from r import *\n", "def __getattr__(name):\n    return f(name)\n"] {
        for init in [[init; 3], ["", init, ""], ["", "", init]] {
            let mut files = case("p/a.py", caller);
            files.push(("p/__init__.py", init));
            silent(init[2], &files);
        }
    }
    let nested = "import p.q.a\n\nx = p.q.a.P(1)\n";
    for (path, text) in [
        ("p/__init__.py", "q = 1\n"),
        ("p/q/__init__.py", "a = 1\n"),
        // The path of an unreadable file is unknown.
        ("other.ipynb", "q = 1\n"),
        ("p/q.py", ""),
        ("tools/p/__init__.py", ""),
    ] {
        let mut files = case("p/q/a.py", nested);
        files.push((path, [text; 3]));
        silent(path, &files);
    }
    for path in ["tools/p/a.py", "src/p/a.py", "p/a/__init__.py", "p.py", "tools/p.py"] {
        let mut files = case("p/a.py", caller);
        files.push((path, ["P = str\n"; 3]));
        silent(path, &files);
    }
}

/// `{b}` is the code before the call and `{c}` the call.
#[rustfmt::skip]
#[test]
fn quiet_when_the_call_may_fail_or_is_unknown() {
    for (name, template) in [
        ("in try", "{b}\ntry:\n    x = {c}\nexcept TypeError:\n    x = None\n"),
        ("pytest.raises", "{b}\ndef test():\n    with pytest.raises(TypeError):\n        {c}\n"),
        ("*args", "{b}\nx = {*}\n"),
        ("**kwargs", "{b}\nx = {**}\n"),
        ("all fields set", "{b}\nx = {2}\n"),
    ] {
        for (home, before, call) in FORMS {
            let caller = template
                .replace("{b}", before)
                .replace("{c}", call)
                .replace("{*}", &call.replace("(1)", "(*A)"))
                .replace("{**}", &call.replace("(1)", "(1, **A)"))
                .replace("{2}", &call.replace("(1)", "(1, 2)"));
            silent(&format!("{name}: {call}"), &case(home, &caller));
        }
    }
}

#[rustfmt::skip]
#[test]
fn quiet_when_the_new_fields_allow_the_call() {
    let old = OLD.replace("import dataclass", "import dataclass, field");
    let default = format!("{old}    y: int = 0\n");
    let no_init = format!("{old}    y: int = field(init=False)\n");
    let kw_only = old.replace("x: int", "x: int = field(kw_only=True)");
    for (name, new, args) in [
        ("a default", &default, "(1)"),
        ("init=False", &no_init, "(1)"),
        ("kw_only, set by keyword", &kw_only, "(x=1)"),
    ] {
        for (home, before, call) in FORMS {
            let caller = format!("{before}\nx = {}\n", call.replace("(1)", args));
            let files = [(home, [&*old, new, &old]), ("b.py", [NONE, NONE, &caller])];
            silent(&format!("{name}: {call}"), &files);
        }
    }
}

#[rustfmt::skip]
#[test]
fn quiet_when_the_merge_is_not_the_cause() {
    for (home, before, call) in FORMS {
        let caller = format!("{before}\nx = {call}\n");
        let broken = caller.replace("(1)", "()");
        let [edited, broken_edited] = [&caller, &broken].map(|t| format!("{t}z = 1\n"));
        let (caller, broken) = (&*caller, &*broken);
        let class = [OLD, NEW, OLD];
        for (name, class, b) in [
            ("both changes on one side", class, [NONE, caller, NONE]),
            ("only the call was added", [OLD; 3], [NONE, NONE, caller]),
            ("only the class changed", class, [caller; 3]),
            ("broken in base", class, [broken, broken, &broken_edited]),
            ("broken on the calling side", class, [NONE, NONE, broken]),
            ("an old call", class, [caller, caller, &edited]),
            ("both sides changed the class", [OLD, NEW, NEW], [NONE, NONE, caller]),
        ] {
            silent(&format!("{name}: {call}"), &[(home, class), ("b.py", b)]);
        }
    }
}

/// The side that changed `P` already breaks the call, which the other side
/// moved or wrote in another way.
#[rustfmt::skip]
#[test]
fn quiet_for_a_renamed_or_moved_subclass() {
    let class = ("a.py", [OLD, NEW, OLD]);
    let q = "from a import P\n\nclass Q(P):\n    pass\n\nx = Q(1)\n";
    let renamed = q.replace('Q', "Q2");
    silent("renamed", &[class, ("b.py", [q, q, &renamed])]);
    let direct = "from a import P\n\nx = P(1)\n";
    silent("P(1) before", &[class, ("b.py", [direct, direct, q])]);
    silent("moved", &[class, ("b.py", [q, q, NONE]), ("c.py", ["", "", q])]);
    // An unclear old class, so only its name shows the move.
    let unclear = q.replace("class Q", "@f\nclass Q");
    silent("moved, unclear", &[class, ("b.py", [&unclear, &unclear, NONE]), ("c.py", ["", "", q])]);
    // The old call is in a file that is not followed.
    let alone = "from a import P\n\nclass Q(P):\n    pass\n";
    let user = "from b import Q\n\nx = Q(1)\n";
    silent("only the call moved", &[class, ("b.py", [alone, alone, q]), ("c.py", [user, user, NONE])]);
}
