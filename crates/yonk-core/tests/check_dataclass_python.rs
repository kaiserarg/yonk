//! A Python dataclass or `NamedTuple` that one side gives a new required
//! field while the other side adds a call that doesn't set it (bead
//! yonk-bl37a). Git merges these clean.
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::{parse::parse_entities, Language};

/// Git's line merge of the three texts, which must be clean.
fn git_merge(name: &str, base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("yonk-dataclass-py-{}-{id}", std::process::id()));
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

/// `a.py`, which one side changes, and `b.py`, which the other side does,
/// each as (old, new).
struct Case {
    name: &'static str,
    a: (String, String),
    b: (String, String),
    /// Files neither side changes.
    extra: Vec<(&'static str, &'static str)>,
}

impl Case {
    /// The findings of `check_merge`, once with each side changing `a.py`.
    fn findings(&self) -> [(MergeSide, Vec<Finding>); 2] {
        [MergeSide::Ours, MergeSide::Theirs].map(|side| {
            let versions = |(old, new): &(String, String), changer: MergeSide| match changer {
                MergeSide::Ours => [old.clone(), new.clone(), old.clone()],
                MergeSide::Theirs => [old.clone(), old.clone(), new.clone()],
            };
            let other = match side {
                MergeSide::Ours => MergeSide::Theirs,
                MergeSide::Theirs => MergeSide::Ours,
            };
            let mut files = vec![
                ("a.py", versions(&self.a, side)),
                ("b.py", versions(&self.b, other)),
            ];
            for &(path, text) in &self.extra {
                files.push((path, [text; 3].map(str::to_string)));
            }
            (side, check_files(self.name, &files))
        })
    }

    /// One finding in `b.py` that blames the side that changed `a.py`, with
    /// this message after its name; `{other}` is the side that added the call.
    fn reports(&self, message: &str) {
        for (side, findings) in self.findings() {
            let (this, other) = match side {
                MergeSide::Ours => ("ours", "theirs"),
                MergeSide::Theirs => ("theirs", "ours"),
            };
            let want = Finding {
                path: Some("b.py".into()),
                kind: FindingKind::MissingField,
                symbol: "P".into(),
                side: Some(side),
                message: format!("{this} {}", message.replace("{other}", other)),
            };
            assert_eq!(findings, [want], "{}, {side:?}", self.name);
        }
    }

    fn silent(&self) {
        for (side, findings) in self.findings() {
            assert_eq!(findings, [], "{}, {side:?}", self.name);
        }
    }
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

const HEAD: &str = "from dataclasses import dataclass\n\n\n@dataclass\nclass P:\n";
const CALLER: &str = "from a import P\n\nO = P(1)\n";
const ADDED: &str = "added the required field `y` to `P`, but {other} added `P(1)`";

/// `head` with the class body `old`, changed to `new`, and a `b.py` that the
/// other side adds.
fn case(name: &'static str, head: &str, [old, new]: [&str; 2], caller: &str) -> Case {
    let class = |body: &str| {
        let lines: String = body.lines().map(|l| format!("    {l}\n")).collect();
        format!("{head}{lines}")
    };
    Case {
        name,
        a: (class(old), class(new)),
        b: (String::new(), caller.to_string()),
        extra: Vec::new(),
    }
}

/// The body change of the bead's case.
const Y: [&str; 2] = ["x: int", "x: int\ny: int"];

#[test]
fn reports_a_call_without_the_new_required_field() {
    case("the bead's case", HEAD, Y, CALLER).reports(ADDED);
}

#[rustfmt::skip]
#[test]
fn reports_every_kind_of_class_and_field() {
    let tuple = "from typing import NamedTuple\n\n\nclass P(NamedTuple):\n";
    let typing = "import typing\n\n\nclass P(typing.NamedTuple):\n";
    let module = "import dataclasses\n\n\n@dataclasses.dataclass\nclass P:\n";
    let frozen = "from dataclasses import dataclass\n\n\n@dataclass(frozen=True)\nclass P:\n";
    let object = "from dataclasses import dataclass\n\n\n@dataclass()\nclass P(object):\n";
    let field = "from dataclasses import dataclass, field\n\n\n@dataclass\nclass P:\n";
    let class_var = "from dataclasses import dataclass\nfrom typing import ClassVar\n\n\n@dataclass\nclass P:\n";
    for (name, head, change) in [
        ("NamedTuple", tuple, Y),
        ("typing.NamedTuple", typing, Y),
        ("dataclasses.dataclass", module, Y),
        ("arguments that keep __init__", frozen, Y),
        ("object as base", object, Y),
        ("field() without a default", field, ["x: int", "x: int\ny: int = field(repr=False)"]),
        ("inserted first", HEAD, ["x: int", "y: int\nx: int"]),
        ("before an optional field", HEAD, ["x: int\nz: int = 0", "x: int\ny: int\nz: int = 0"]),
        ("beside a ClassVar", class_var, ["n: ClassVar[int] = 0\nx: int", "n: ClassVar[int] = 0\nx: int\ny: int"]),
        ("beside a method", HEAD, ["\"\"\"Doc.\"\"\"\nx: int\ndef m(self):\n    return 1", "\"\"\"Doc.\"\"\"\nx: int\ny: int\ndef m(self):\n    return 1"]),
        ("init=False removed", field, ["x: int\ny: int = field(init=False)", "x: int\ny: int"]),
    ] {
        case(name, head, change, CALLER).reports(ADDED);
    }
}

#[rustfmt::skip]
#[test]
fn message_names_the_fields_and_the_call() {
    let call = |text: &str| format!("from a import P\n\nO = {text}\n");
    for (name, change, caller, message) in [
        ("default removed", ["x: int = 0", "x: int"], call("P()"),
         "made the field `x` of `P` required, but {other} added `P()`"),
        ("keyword call", Y, call("P(x=1)"),
         "added the required field `y` to `P`, but {other} added `P(x=1)`"),
        ("two fields", ["x: int", "x: int\ny: int\nz: int"], call("P(1)"),
         "added the required fields `y`, `z` to `P`, but {other} added `P(1)`"),
        ("added and changed", ["x: int = 0", "x: int\ny: int"], call("P()"),
         "added the required field `y` to `P` and made its field `x` required, but {other} added `P()`"),
        ("a changed field the call sets", ["x: int = 0", "x: int\ny: int"], call("P(1)"), ADDED),
        ("multi-line call", Y, call("P(\n    1,\n)"),
         "added the required field `y` to `P`, but {other} added `P(..)`"),
        ("long call that is not ASCII", Y, call(&format!("P('{}')", "é".repeat(60))),
         "added the required field `y` to `P`, but {other} added `P(..)`"),
        ("two calls", Y, call("[P(1), P(2)]"),
         "added the required field `y` to `P`, but {other} added `P(1)` and 1 more such call"),
        ("in an annotated function", Y, "from a import P\n\n\ndef f(p: P, q: list[P]) -> P:\n    match p:\n        case P(x=1):\n            return P(1)\n    return p\n".into(), ADDED),
    ] {
        case(name, HEAD, change, &caller).reports(message);
    }
}

#[test]
fn reports_a_call_in_the_same_file() {
    let class = |fields: &str| format!("{HEAD}{fields}\n\ndef pad():\n    one()\n    two()\n");
    let base = class("    x: int\n");
    let changed = class("    x: int\n    y: int\n");
    let called = format!("{base}\n\nO = P(1)\n");
    for (ours, theirs, side) in [
        (&changed, &called, MergeSide::Ours),
        (&called, &changed, MergeSide::Theirs),
    ] {
        let merged = git_merge("same file", &base, ours, theirs);
        let found = check(Language::Python, &base, ours, theirs, &merged);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].kind, FindingKind::MissingField);
        assert_eq!((found[0].side, &*found[0].symbol), (Some(side), "P"));
    }
}

/// The side that adds the field updates the calls it knows of.
#[test]
fn reports_a_call_added_beside_one_that_was_updated() {
    let class = |fields: &str| format!("{HEAD}{fields}");
    let (old, new) = (class("    x: int\n"), class("    x: int\n    y: int\n"));
    let updated = CALLER.replace("P(1)", "P(1, 2)");
    let changer = |old: &str, new: &str| [old, new, old].map(str::to_string);
    let files = [
        ("a.py", changer(&old, &new)),
        ("c.py", changer(CALLER, &updated)),
        ("b.py", ["", "", CALLER].map(str::to_string)),
    ];
    let paths: Vec<_> = check_files("updated", &files)
        .into_iter()
        .map(|f| (f.path, f.kind))
        .collect();
    assert_eq!(
        paths,
        [(Some("b.py".to_string()), FindingKind::MissingField)]
    );
}

#[rustfmt::skip]
#[test]
fn quiet_for_a_field_the_call_may_leave_out() {
    let field = "from dataclasses import dataclass, field\n\n\n@dataclass\nclass P:\n";
    let class_var = "from dataclasses import dataclass\nfrom typing import ClassVar\n\n\n@dataclass\nclass P:\n";
    let kw_only = "from dataclasses import KW_ONLY, dataclass\n\n\n@dataclass\nclass P:\n";
    let kw_class = "from dataclasses import dataclass\n\n\n@dataclass(kw_only=True)\nclass P:\n";
    let no_init = "from dataclasses import dataclass\n\n\n@dataclass(init=False)\nclass P:\n";
    let base = "from dataclasses import dataclass\nfrom other import Base\n\n\n@dataclass\nclass P(Base):\n";
    let tuple = "from typing import NamedTuple\n\n\nclass P(NamedTuple):\n";
    let init = |f: &str| format!("{f}\ndef __init__(self, x):\n    self.x = x");
    let new = |f: &str| format!("{f}\ndef __new__(cls, x):\n    return x");
    let (init, new) = ([init(Y[0]), init(Y[1])], [new(Y[0]), new(Y[1])]);
    for (name, head, change) in [
        ("default", HEAD, ["x: int", "x: int\ny: int = 0"]),
        ("field(default=..)", field, ["x: int", "x: int\ny: int = field(default=0)"]),
        ("field(default_factory=..)", field, ["x: int", "x: int\ny: list = field(default_factory=list)"]),
        ("init=False", field, ["x: int", "x: int\ny: int = field(init=False)"]),
        ("ClassVar", class_var, ["x: int", "x: int\ny: ClassVar[int]"]),
        ("ClassVar in quotes", class_var, ["x: int", "x: int\ny: \"ClassVar[int]\""]),
        ("kw_only on the field", field, ["x: int", "x: int\ny: int = field(kw_only=True)"]),
        ("kw_only on the class", kw_class, Y),
        ("KW_ONLY", kw_only, ["x: int\n_: KW_ONLY", "x: int\n_: KW_ONLY\ny: int"]),
        ("init=False on the class", no_init, Y),
        ("own __init__", HEAD, [&*init[0], &*init[1]]),
        ("own __new__", HEAD, [&*new[0], &*new[1]]),
        ("a base outside the merge", base, Y),
        ("NamedTuple default", tuple, ["x: int", "x: int\ny: int = 0"]),
        ("no annotation", HEAD, ["x: int", "x: int\ny = 0"]),
    ] {
        case(name, head, change, CALLER).silent();
    }
}

#[rustfmt::skip]
#[test]
fn quiet_when_the_class_is_unsure() {
    let dataclass = |rest: &str| format!("from dataclasses import dataclass\n{rest}");
    for (name, head) in [
        ("pydantic", "from pydantic.dataclasses import dataclass\n\n\n@dataclass\nclass P:\n".to_string()),
        ("no import", "@dataclass\nclass P:\n".into()),
        ("no decorator", dataclass("\n\nclass P:\n")),
        ("second decorator", dataclass("from other import reg\n\n\n@reg\n@dataclass\nclass P:\n")),
        ("star import", dataclass("from other import *\n\n\n@dataclass\nclass P:\n")),
        ("rebound", dataclass("\nP = None\n\n\n@dataclass\nclass P:\n")),
        ("rebound decorator", dataclass("\ndataclass = str\n\n\n@dataclass\nclass P:\n")),
        ("two classes", dataclass("\n\nclass P:\n    pass\n\n\n@dataclass\nclass P:\n")),
        ("generic", dataclass("\n\n@dataclass\nclass P[T]:\n")),
        ("splat argument", dataclass("\n\n@dataclass(**OPTIONS)\nclass P:\n")),
        ("patched defaults", dataclass("\n\ndef f():\n    P.__init__.__defaults__ = (1,)\n\n\n@dataclass\nclass P:\n")),
    ] {
        case(name, &head, Y, CALLER).silent();
    }
    let aliased = "import dataclasses as dc\nfrom dataclasses import dataclass, field as f\nfrom typing import ClassVar as V\n\n\n@dataclass\nclass P:\n";
    for (name, head, change) in [
        ("aliased field", aliased, ["x: int", "x: int\ny: int = f()"]),
        ("dc.field", aliased, ["x: int", "x: int\ny: int = dc.field()"]),
        ("aliased ClassVar", aliased, ["x: int", "x: int\ny: V[int]"]),
        ("private name", HEAD, ["x: int", "x: int\n__y: int"]),
        ("bound twice", HEAD, ["x: int\ny = 0", "x: int\ny: int\ny = 0"]),
        ("statement in the body", HEAD, ["x: int\nif A:\n    y = 0", "x: int\ny: int\nif A:\n    y = 0"]),
        ("the class raises", HEAD, ["x: int = 0", "x: int = 0\ny: int"]),
    ] {
        case(name, head, change, CALLER).silent();
    }
}

#[rustfmt::skip]
#[test]
fn quiet_when_the_call_is_unsure() {
    for (name, caller) in [
        ("*args", "from a import P\n\nO = P(*A)\n"),
        ("*args after one", "from a import P\n\nO = P(1, *A)\n"),
        ("**kwargs", "from a import P\n\nO = P(1, **A)\n"),
        ("generator", "from a import P\n\nO = P(i for i in A)\n"),
        ("pytest.raises", "from a import P\n\n\ndef test():\n    with pytest.raises(TypeError):\n        P(1)\n"),
        ("try", "from a import P\n\ntry:\n    O = P(1)\nexcept TypeError:\n    O = None\n"),
        ("lambda", "from a import P\n\nO = lambda: P(1)\n"),
        ("xfail", "from a import P\n\n\n@pytest.mark.xfail\ndef test():\n    P(1)\n"),
        ("expectedFailure", "import unittest\nfrom a import P\n\n\nclass T(unittest.TestCase):\n    @unittest.expectedFailure\n    def test(self):\n        P(1)\n"),
        ("pytestmark xfail", "import pytest\nfrom a import P\n\npytestmark = pytest.mark.xfail\n\n\ndef test():\n    P(1)\n"),
        ("another module", "from c import P\n\nO = P(1)\n"),
        ("no import", "O = P(1)\n"),
        ("star import", "from a import *\n\nO = P(1)\n"),
        ("import not at the top", "if A:\n    from a import P\nelse:\n    P = str\n\nO = P(1)\n"),
        ("own class", "class P:\n    def __init__(self, x):\n        pass\n\n\nO = P(1)\n"),
        ("rebound", "from a import P\n\nP = wrap(P)\nO = P(1)\n"),
        ("parameter", "from a import P\n\n\ndef f(P):\n    return P(1)\n"),
        ("typed parameter", "from a import P\n\n\ndef f(P: type):\n    return P(1)\n"),
        ("type parameter", "from a import P\n\n\ndef f[P](x):\n    return P(1)\n"),
        ("for target", "from a import P\n\nfor P in A:\n    P(1)\n"),
        ("with target", "from a import P\n\nwith A as (P, Q):\n    P(1)\n"),
        ("deleted", "from a import P\n\ndel P\nO = P(1)\n"),
        ("global", "from a import P\n\n\ndef f():\n    global P\n    return P(1)\n"),
        ("case capture", "from a import P\n\nmatch A:\n    case P:\n        P(1)\n"),
        ("patched", "from a import P\n\nsetattr(P, NAME, A)\nO = P(1)\n"),
        ("patched __init__", "from a import P\n\nP.__init__ = A\nO = P(1)\n"),
        // Doesn't fit the old fields, so its own side was broken already.
        ("all fields set", "from a import P\n\nO = P(1, y=2)\n"),
    ] {
        case(name, HEAD, Y, caller).silent();
    }
    let mut two = case("two files may be the module", HEAD, Y, CALLER);
    two.extra = vec![("src/a.py", "P = str\n")];
    two.silent();
    // A file Yonk can't read may patch the constructor; a mention is no patch.
    let mut unread = case("an unreadable file names P.__init__", HEAD, Y, CALLER);
    unread.extra = vec![("patch.ipynb", "P.__init__ = A\n")];
    unread.silent();
    unread.extra = vec![("notes.ipynb", "# P is a class\n")];
    unread.reports(ADDED);
}

#[test]
fn quiet_when_the_merge_is_not_the_cause() {
    let text = |body: &str| format!("{HEAD}{body}");
    let (old, new) = (text("    x: int\n"), text("    x: int\n    y: int\n"));
    let s = str::to_string;
    let none = String::new();
    let already = s("from a import P\n\nO = P()\n");
    let grown = s("from a import P\n\nO = P(1)\n\n\ndef f():\n    return 1\n");
    let updated = s("from a import P\n\nO = P(1, 2)\n");
    let other_field = text("    x: int\n    z: int\n");
    let used = s(CALLER);
    let cases: [(&str, [String; 3], [String; 3]); 6] = [
        (
            "both changes on one side",
            [old.clone(), new.clone(), old.clone()],
            [none.clone(), used.clone(), none.clone()],
        ),
        (
            "broken in base",
            [old.clone(), new.clone(), old.clone()],
            [already.clone(), already.clone(), format!("{already}Q = 1\n")],
        ),
        (
            "broken on the calling side",
            [old.clone(), new.clone(), old.clone()],
            [none.clone(), none.clone(), already.clone()],
        ),
        (
            "the changing side did not update an old call",
            [old.clone(), new.clone(), old.clone()],
            [used.clone(), used.clone(), grown],
        ),
        (
            "the call was updated",
            [old.clone(), new.clone(), old.clone()],
            [used.clone(), updated, used.clone()],
        ),
        (
            "both sides changed the class alike",
            [old.clone(), new.clone(), new.clone()],
            [none.clone(), none.clone(), used.clone()],
        ),
    ];
    let swap = |[base, ours, theirs]: &[String; 3]| [base.clone(), theirs.clone(), ours.clone()];
    for (name, a, b) in &cases {
        for (a, b) in [(a.clone(), b.clone()), (swap(a), swap(b))] {
            assert_eq!(check_files(name, &[("a.py", a), ("b.py", b)]), [], "{name}");
        }
    }
    // Both sides add a field; the merge, resolved by hand, has both.
    let both = text("    x: int\n    y: int\n    z: int\n");
    for (ours, theirs) in [(&new, &other_field), (&other_field, &new)] {
        let files = [
            FileVersions {
                path: "a.py",
                base: &old,
                ours,
                theirs,
                merged: &both,
            },
            FileVersions {
                path: "b.py",
                base: "",
                ours: "",
                theirs: CALLER,
                merged: CALLER,
            },
        ];
        assert_eq!(check_merge(&files), []);
    }
}

const MODULE_CALLER: &str = "import a\n\nO = a.P(1)\n";
const MODULE_ADDED: &str = "added the required field `y` to `P`, but {other} added `a.P(1)`";

#[rustfmt::skip]
#[test]
fn reports_a_call_through_the_module() {
    let mut bead = case("the bead's case", HEAD, Y, "import a\n\nu = a.P(1)\n");
    bead.b.0 = "u = 0\n".into();
    bead.reports(MODULE_ADDED);
    for (name, caller) in [
        ("in a function", "import a\n\n\ndef f():\n    return a.P(1)\n"),
        ("two modules in one import", "import os, a\n\nO = a.P(1)\n"),
        ("both kinds of import", "import a\nfrom a import P\n\nO = a.P(1)\n"),
        ("the module is also read", "import a\n\nprint(a.z, x.P(1))\nO = a.P(1)\n"),
    ] {
        case(name, HEAD, Y, caller).reports(MODULE_ADDED);
    }
    case("keyword call", HEAD, Y, "import a\n\nO = a.P(x=1)\n")
        .reports("added the required field `y` to `P`, but {other} added `a.P(x=1)`");
    case("both kinds of call", HEAD, Y, "import a\nfrom a import P\n\nO = [P(1), a.P(1)]\n")
        .reports("added the required field `y` to `P`, but {other} added `P(1)` and 1 more such call");
}

#[test]
fn reports_a_call_through_a_module_elsewhere() {
    let (old, new) = case("", HEAD, Y, "").a;
    for home in ["src/a.py", "a/__init__.py"] {
        for (class, call, side) in [
            (
                [&old, &new, &old],
                ["", "", MODULE_CALLER],
                MergeSide::Ours,
            ),
            (
                [&old, &old, &new],
                ["", MODULE_CALLER, ""],
                MergeSide::Theirs,
            ),
        ] {
            let files = [(home, class.map(String::clone)), ("b.py", call.map(str::to_string))];
            let found = check_files(home, &files);
            assert_eq!(found.len(), 1, "{home}: {found:?}");
            assert_eq!(found[0].path.as_deref(), Some("b.py"), "{home}");
            assert_eq!(found[0].kind, FindingKind::MissingField, "{home}");
            assert_eq!(found[0].side, Some(side), "{home}");
        }
    }
}

#[rustfmt::skip]
#[test]
fn quiet_when_the_module_call_is_unsure() {
    for (name, caller) in [
        // `a` is bound again, or to something else.
        ("rebound", "import a\n\na = f()\nO = a.P(1)\n"),
        ("imported twice", "import a\nimport a\n\nO = a.P(1)\n"),
        ("from import too", "import a\nfrom z import a\n\nO = a.P(1)\n"),
        ("only a from import", "from z import a\n\nO = a.P(1)\n"),
        ("alias too", "import a\nimport z as a\n\nO = a.P(1)\n"),
        ("submodule", "import a.b\n\nO = a.P(1)\n"),
        ("parameter", "import a\n\n\ndef f(a):\n    return a.P(1)\n"),
        ("for target", "import a\n\nfor a in A:\n    a.P(1)\n"),
        ("comprehension target", "import a\n\nO = [a.P(1) for a in A]\n"),
        ("with target", "import a\n\nwith f() as a:\n    a.P(1)\n"),
        ("walrus", "import a\n\nif (a := f()):\n    a.P(1)\n"),
        ("global", "import a\n\n\ndef f():\n    global a\n    return a.P(1)\n"),
        ("deleted", "import a\n\ndel a\nO = a.P(1)\n"),
        // The import is not certain.
        ("import in a function", "def f():\n    import a\n    return a.P(1)\n"),
        ("import in try", "try:\n    import a\nexcept ImportError:\n    a = None\n\nO = a.P(1)\n"),
        ("import under if", "if A:\n    import a\n\nO = a.P(1)\n"),
        ("no import", "O = a.P(1)\n"),
        ("star import", "import a\nfrom z import *\n\nO = a.P(1)\n"),
        // Not followed.
        ("aliased module", "import a as m\n\nO = m.P(1)\n"),
        ("relative import", "from . import a\n\nO = a.P(1)\n"),
        ("another module", "import other\n\nO = other.P(1)\n"),
        ("attribute of self", "import a\n\n\ndef f(self):\n    return self.a.P(1)\n"),
        ("result of a call", "import a\n\nO = a().P(1)\n"),
        // The class or the module is replaced.
        ("class replaced", "import a\n\na.P = f\nO = a.P(1)\n"),
        ("class deleted", "import a\n\ndel a.P\nO = a.P(1)\n"),
        ("setattr", "import a\n\nsetattr(a, \"P\", f)\nO = a.P(1)\n"),
        ("patch", "import a\n\n\n@patch(\"a.P\")\ndef test(p):\n    a.P(1)\n"),
        ("sys.modules", "import sys\nimport a\n\nsys.modules[\"a\"] = f\nO = a.P(1)\n"),
        // The call itself.
        ("*args", "import a\n\nO = a.P(*A)\n"),
        ("**kwargs", "import a\n\nO = a.P(1, **A)\n"),
        ("in try", "import a\n\ntry:\n    O = a.P(1)\nexcept TypeError:\n    O = None\n"),
        ("pytest.raises", "import a\n\n\ndef test():\n    with pytest.raises(TypeError):\n        a.P(1)\n"),
        ("all fields set", "import a\n\nO = a.P(1, y=2)\n"),
    ] {
        case(name, HEAD, Y, caller).silent();
    }
    for path in ["a/__init__.py", "src/a.py", "tools/a.py", "tools/a/__init__.py"] {
        for text in ["", "P = str\n"] {
            let mut two = case("two files may be the module", HEAD, Y, MODULE_CALLER);
            two.extra = vec![(path, text)];
            two.silent();
        }
    }
    let mut other = case("a file with another name", HEAD, Y, MODULE_CALLER);
    other.extra = vec![("tools/aa.py", "P = str\n")];
    other.reports(MODULE_ADDED);
}

#[test]
fn quiet_for_a_module_call_the_class_allows() {
    let field = "from dataclasses import dataclass, field\n\n\n@dataclass\nclass P:\n";
    let base = "from dataclasses import dataclass\nfrom other import Base\n\n\n@dataclass\nclass P(Base):\n";
    for (name, head, change) in [
        ("default", HEAD, ["x: int", "x: int\ny: int = 0"]),
        (
            "field(default=..)",
            field,
            ["x: int", "x: int\ny: int = field(default=0)"],
        ),
        ("a base class", base, Y),
    ] {
        case(name, head, change, MODULE_CALLER).silent();
    }
}

#[test]
fn quiet_when_the_merge_did_not_break_the_module_call() {
    let (old, new) = case("", HEAD, Y, "").a;
    let broken = "import a\n\nO = a.P()\n";
    let broken_edited = format!("{broken}Q = 1\n");
    let edited = format!("{MODULE_CALLER}Q = 1\n");
    // The versions of `b.py` when ours adds the field.
    for (name, [base, ours, theirs]) in [
        ("both changes on one side", ["", MODULE_CALLER, ""]),
        ("broken in base", [broken, broken, &broken_edited]),
        ("broken on the calling side", ["", "", broken]),
        ("an old call", [MODULE_CALLER, MODULE_CALLER, &edited]),
    ] {
        for (a, b) in [
            ([&old, &new, &old], [base, ours, theirs]),
            ([&old, &old, &new], [base, theirs, ours]),
        ] {
            let files = [("a.py", a.map(String::clone)), ("b.py", b.map(str::to_string))];
            assert_eq!(check_files(name, &files), [], "{name}");
        }
    }
}
