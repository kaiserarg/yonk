//! A Python dataclass that one side makes `frozen=True` while the other side
//! adds a write to one of its fields (bead yonk-1lp83.106). Git merges these
//! clean.
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::{parse::parse_entities, Language};

/// Git's line merge of the three texts, which must be clean.
fn git_merge(name: &str, base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("yonk-frozen-py-{}-{id}", std::process::id()));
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

    /// One finding in `path` that blames the side that changed `a.py`, and
    /// names the write `write`, with `more` after it.
    fn reports_in(&self, path: &str, write: &str, more: &str) {
        for (side, findings) in self.findings() {
            let (this, other) = match side {
                MergeSide::Ours => ("ours", "theirs"),
                MergeSide::Theirs => ("theirs", "ours"),
            };
            let want = Finding {
                path: Some(path.into()),
                kind: FindingKind::MissingField,
                symbol: "P".into(),
                side: Some(side),
                message: format!(
                    "{this} made the dataclass `P` frozen, but {other} added the write `{write}`{more}"
                ),
            };
            assert_eq!(findings, [want], "{}, {side:?}", self.name);
        }
    }

    fn reports(&self, write: &str) {
        self.reports_in("b.py", write, "");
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

const PLAIN: &str = "from dataclasses import dataclass\n\n\n@dataclass\nclass P:\n    x: int\n";
const FROZEN: &str =
    "from dataclasses import dataclass\n\n\n@dataclass(frozen=True)\nclass P:\n    x: int\n";
const WRITER: &str = "from a import P\n\n\ndef f(p: P):\n    p.x = 2\n";

/// `a.py` goes from `old` to `new`, and `b.py` from `before` to `after`.
fn case(name: &'static str, [old, new]: [&str; 2], [before, after]: [&str; 2]) -> Case {
    Case {
        name,
        a: (old.to_string(), new.to_string()),
        b: (before.to_string(), after.to_string()),
        extra: Vec::new(),
    }
}

/// The bead's class, and a `b.py` that the other side fills with `after`.
fn writer(name: &'static str, after: &str) -> Case {
    case(name, [PLAIN, FROZEN], ["B = 0\n", after])
}

/// The bead's class, and a function with `body` that the other side adds.
fn body(name: &'static str, body: &str) -> Case {
    let lines: String = body.lines().map(|l| format!("    {l}\n")).collect();
    writer(
        name,
        &format!("import pytest\n\nfrom a import P\n\n\ndef f(p: P, q=None):\n{lines}"),
    )
}

/// The bead's write, and a class that goes from `old` to `new`.
fn class(name: &'static str, old: &str, new: &str) -> Case {
    case(name, [old, new], ["B = 0\n", WRITER])
}

/// As [`class`], with `from` replaced by `to` in both versions.
fn class_with(name: &'static str, from: &str, to: &str) -> Case {
    assert!(PLAIN.contains(from) && FROZEN.contains(from), "{name}");
    class(name, &PLAIN.replace(from, to), &FROZEN.replace(from, to))
}

#[test]
fn reports_a_write_to_a_newly_frozen_dataclass() {
    writer("py-dataclass-frozen", WRITER).reports("p.x = 2");
}

#[test]
fn reports_every_kind_of_write() {
    for (name, write) in [
        ("augmented", "p.x += 1"),
        ("del", "del p.x"),
        ("tuple", "p.x, q = 1, 2"),
        ("annotated", "p.x: int = 2"),
    ] {
        body(name, write).reports(write);
    }
    body("for", "for p.x in q:\n    pass").reports("p.x");
    let long = format!("p.x = {}", "1 + ".repeat(20) + "1");
    body("long", &long).reports("p.x");
    body("backtick", "p.x = '`'").reports("p.x");
    body("plain with", "with q:\n    p.x = 2").reports("p.x = 2");
    body("object's own", "object.__setattr__(p, 'x', 1)\np.x = 2").reports("p.x = 2");
    body("two", "p.x = 2\np.x = 3").reports_in("b.py", "p.x = 2", " and 1 more such write");
    body("three", "p.x = 2\np.x = 3\ndel p.x").reports_in(
        "b.py",
        "p.x = 2",
        " and 2 more such writes",
    );
}

#[test]
fn reports_every_sure_receiver() {
    let local = "from a import P\n\n\ndef f():\n    p: P = P(1)\n    p.x = 2\n";
    writer("local", local).reports("p.x = 2");
    writer("default", &WRITER.replace("p: P", "p: P = P(1)")).reports("p.x = 2");
    let alias = WRITER
        .replace("import P", "import P as Q")
        .replace("p: P", "p: Q");
    writer("alias", &alias).reports("p.x = 2");
}

#[test]
fn reports_every_way_to_freeze() {
    class_with(
        "module",
        "from dataclasses import dataclass\n\n\n@dataclass",
        "import dataclasses\n\n\n@dataclasses.dataclass",
    )
    .reports("p.x = 2");
    let not_frozen = FROZEN.replace("True", "False");
    class("frozen=False", &not_frozen, FROZEN).reports("p.x = 2");
    let more = "    y: int = 0\n\n    def get(self):\n        return self.x\n";
    class(
        "other arguments",
        &(PLAIN.replace("@dataclass", "@dataclass(eq=True)") + more),
        &(FROZEN.replace("frozen", "eq=True, frozen") + more),
    )
    .reports("p.x = 2");
}

#[test]
fn reports_a_class_and_a_write_in_one_file() {
    let gap = "\n\nA = 1\nB = 2\nC = 3\n";
    let old = format!("{PLAIN}{gap}");
    let frozen = format!("{FROZEN}{gap}");
    let written = format!("{old}\n\ndef f(p: P):\n    p.x = 2\n");
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (ours, theirs, this, other) = match side {
            MergeSide::Ours => (&frozen, &written, "ours", "theirs"),
            MergeSide::Theirs => (&written, &frozen, "theirs", "ours"),
        };
        let merged = git_merge("one file", &old, ours, theirs);
        let findings = check(Language::Python, &old, ours, theirs, &merged);
        let want = Finding {
            path: None,
            kind: FindingKind::MissingField,
            symbol: "P".into(),
            side: Some(side),
            message: format!(
                "{this} made the dataclass `P` frozen, but {other} added the write `p.x = 2`"
            ),
        };
        assert_eq!(findings, [want], "{side:?}");
    }
}

#[test]
fn ignores_a_receiver_without_an_annotation() {
    writer("parameter", &WRITER.replace("p: P", "p")).silent();
    let local = "from a import P\n\n\ndef f():\n    p = P(1)\n    p.x = 2\n";
    writer("local", local).silent();
}

#[test]
fn ignores_a_rebound_receiver() {
    for (name, rebind) in [
        ("assignment", "p = q\np.x = 2"),
        ("for", "for p in q:\n    p.x = 2"),
        ("with", "with q as p:\n    p.x = 2"),
        ("nested def", "def p():\n    pass\np.x = 2"),
        ("walrus", "print(p := q)\np.x = 2"),
        ("nested parameter", "def g(p):\n    p.x = 2"),
    ] {
        body(name, rebind).silent();
    }
}

#[test]
fn ignores_a_class_with_a_base() {
    class_with("base", "class P:", "class P(Base):").silent();
    class_with("object", "class P:", "class P(object):").silent();
}

#[test]
fn ignores_a_class_with_another_decorator() {
    class_with("above", "@dataclass", "@thaw\n@dataclass").silent();
    class_with("below", "class P:", "@thaw\nclass P:").silent();
}

#[test]
fn ignores_a_class_with_its_own_setattr() {
    let own = "    x: int\n\n    def __setattr__(self, k, v):\n        self.__dict__[k] = v\n";
    class_with("def", "    x: int\n", own).silent();
    let assigned = "    x: int\n    __setattr__ = object.__setattr__\n";
    class_with("assigned", "    x: int\n", assigned).silent();
}

#[test]
fn ignores_a_class_with_its_own_delattr() {
    let own = "    x: int\n\n    def __delattr__(self, k):\n        del self.__dict__[k]\n";
    class_with("def", "    x: int\n", own).silent();
}

#[test]
fn ignores_object_setattr() {
    body("set", "object.__setattr__(p, \"x\", 2)").silent();
    body("del", "object.__delattr__(p, \"x\")").silent();
}

#[test]
fn ignores_a_write_in_a_try() {
    body("except", "try:\n    p.x = 2\nexcept AttributeError:\n    pass").silent();
    body("finally", "try:\n    p.x = 2\nfinally:\n    pass").silent();
}

#[test]
fn ignores_a_write_that_is_expected_to_fail() {
    for (name, with) in [
        ("raises", "with pytest.raises(AttributeError):"),
        ("assertRaises", "with q.assertRaises(AttributeError):"),
        ("suppress", "with suppress(AttributeError):"),
        ("own helper", "with expect_error():"),
    ] {
        body(name, &format!("{with}\n    p.x = 2")).silent();
    }
    let xfail = WRITER.replace("def f", "@pytest.mark.xfail\ndef f");
    writer("xfail", &xfail).silent();
    let error = format!("from dataclasses import FrozenInstanceError\n{WRITER}");
    writer("names the error", &error).silent();
}

#[test]
fn ignores_an_unsure_receiver() {
    for annotation in ["Optional[P]", "\"P\"", "P | None", "a.P", "list[P]"] {
        writer("annotation", &WRITER.replace("p: P", &format!("p: {annotation}"))).silent();
    }
    writer("splat", &WRITER.replace("p: P", "*p: P")).silent();
    writer("star import", &format!("from c import *\n{WRITER}")).silent();
    writer("setattr", &format!("{WRITER}    setattr(p, 'x', 1)\n")).silent();
    writer("bound twice", &format!("{WRITER}\n\nP = 1\n")).silent();
    writer("another module", &WRITER.replace("from a", "from c")).silent();
    writer("closure", &WRITER.replace("    p.x = 2\n", "    def g():\n        p.x = 2\n")).silent();
    body("isinstance", "if isinstance(p, Other):\n    p.x = 2").silent();
    let mock = "from a import P\n\n\ndef f():\n    p: P = Mock()\n    p.x = 2\n";
    writer("mock", mock).silent();
}

#[test]
fn ignores_a_class_it_cannot_read() {
    for argument in ["frozen=flag", "**opts", "None, frozen=True"] {
        let new = FROZEN.replace("frozen=True", argument);
        class("argument", PLAIN, &new).silent();
    }
    let import = "from dataclasses import dataclass";
    class_with("pydantic", import, "from pydantic.dataclasses import dataclass").silent();
    class_with("alias", import, "from x import y as dataclass").silent();
    class_with("star import", import, &format!("{import}\nfrom c import *")).silent();
    let twice = "    x: int\n\n\nP = P\n";
    class_with("bound twice", "    x: int\n", twice).silent();
    class_with("body", "    x: int\n", "    x: int\n    if A:\n        y: int\n").silent();
}

#[test]
fn ignores_a_class_that_may_be_writable_again() {
    writer("subclass", &format!("{WRITER}\n\nclass R(P):\n    pass\n")).silent();
    let extra = |name, text| {
        let mut case = writer(name, WRITER);
        case.extra.push(("c.py", text));
        case
    };
    extra("aliased subclass", "from a import P as Q\n\n\nclass R(Q):\n    pass\n").silent();
    extra("replaced", "from a import P\n\nP.__setattr__ = object.__setattr__\n").silent();
    // A file that only uses the class changes nothing.
    extra("user", "from a import P\n\nO = P(1)\n").reports("p.x = 2");
}

#[test]
fn ignores_what_is_no_write_to_a_field() {
    for (name, code) in [
        ("annotation", "p.x: int"),
        ("item", "p.x[0] = 1"),
        ("nested", "p.x.y = 1"),
        ("read", "q = p.x"),
        ("other attribute", "p.z = 1"),
        ("other receiver", "q.x = 1"),
    ] {
        body(name, code).silent();
    }
    let field = |to| class_with("no field", "    x: int\n", to);
    field("    x: ClassVar[int] = 1\n").silent();
    field("    x: InitVar[int]\n").silent();
    field("    x = 1\n").silent();
}

#[test]
fn ignores_both_changes_on_one_side() {
    let texts = |old: &str, new: &str| [old, new, old].map(str::to_string);
    let files = [("a.py", texts(PLAIN, FROZEN)), ("b.py", texts("B = 0\n", WRITER))];
    assert_eq!(check_files("ours", &files), []);
    let files = files.map(|(path, [old, new, _])| (path, [old.clone(), old, new]));
    assert_eq!(check_files("theirs", &files), []);
}

#[test]
fn ignores_what_was_broken_before() {
    let grown = format!("{WRITER}\n\ndef g():\n    pass\n");
    case("old write", [PLAIN, FROZEN], [WRITER, &grown]).silent();
    let commented = FROZEN.replace("@dataclass(", "# frozen\n@dataclass(");
    class("frozen in base", FROZEN, &commented).silent();
    // The side that froze the class kept a write of its own.
    let own = format!("{FROZEN}\n\ndef g(p: P):\n    p.x = 1\n");
    class("own write", PLAIN, &own).silent();
}

#[test]
fn ignores_an_old_write_that_moved_or_became_readable() {
    let unsure = "from a import P\n\n\ndef f(p):\n    p.x = 2\n";
    case("annotated", [PLAIN, FROZEN], [unsure, WRITER]).silent();
    let renamed = WRITER.replace("def f", "def g");
    case("moved", [PLAIN, FROZEN], [unsure, &renamed]).silent();
    case("moved, sure", [PLAIN, FROZEN], [WRITER, &renamed]).silent();
}

#[test]
fn reports_a_new_write_beside_one_that_was_removed() {
    // The freezing side dropped the old write; the other added another.
    let gap = "\n\nA = 1\nB = 2\nC = 3\n";
    let old = format!("{WRITER}{gap}");
    let fixed = old.replace("    p.x = 2\n", "    return P(2)\n");
    let new = format!("{old}\n\ndef g(p: P):\n    p.x = 3\n");
    let files = [
        ("a.py", [PLAIN, FROZEN, PLAIN].map(str::to_string)),
        ("b.py", [old, fixed, new]),
    ];
    let findings = check_files("removed", &files);
    let messages: Vec<_> = findings.iter().map(|f| f.message.as_str()).collect();
    let want = "ours made the dataclass `P` frozen, but theirs added the write `p.x = 3`";
    assert_eq!(messages, [want]);
}
