//! A Python subclass one side adds that lacks the abstract method the other
//! side adds (bead yonk-asd27). Git merges these clean.
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::{parse::parse_entities, Language};

/// Git's line merge of the three texts, which must be clean.
fn git_merge(name: &str, base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("yonk-impls-py-{}-{id}", std::process::id()));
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

/// A file: `head`, then `{A}`, which one side adds, then `pad`, then `{B}`,
/// which the other side adds.
struct Case {
    name: &'static str,
    head: &'static str,
    a: &'static str,
    b: &'static str,
}

const PAD: &str = "\n\ndef pad():\n    one()\n    two()\n";
const HEAD: &str = "class I(ABC):\n    @abstractmethod\n    def a(self): ...\n";
const ADD: &str = "\n    @abstractmethod\n    def b(self): ...\n";
const NEW: &str = "\n\nclass T(I):\n    def a(self):\n        return 1\n\n\nt = T()\n";

const fn case(name: &'static str, head: &'static str, a: &'static str, b: &'static str) -> Case {
    Case { name, head, a, b }
}

impl Case {
    fn text(&self, a: bool, b: bool) -> String {
        let a = if a { self.a } else { "" };
        let b = if b { self.b } else { "" };
        format!("{}{a}{PAD}{b}", self.head)
    }

    /// Every finding on git's merge, in both side orders: with the side that
    /// made the `a` change, and the four texts.
    fn check(&self, mut each: impl FnMut(MergeSide, [&str; 4], Vec<Finding>)) {
        let name = self.name;
        let (base, a, b) = (
            self.text(false, false),
            self.text(true, false),
            self.text(false, true),
        );
        for (side, ours, theirs) in [(MergeSide::Ours, &a, &b), (MergeSide::Theirs, &b, &a)] {
            let merged = git_merge(name, &base, ours, theirs);
            for src in [&base, ours, theirs, &merged] {
                let parsed = parse_entities(Language::Python, src);
                assert!(parsed.is_ok(), "{name}: {parsed:?}\n{src}");
            }
            let found = check(Language::Python, &base, ours, theirs, &merged);
            each(side, [&base, ours, theirs, &merged], found);
        }
    }

    fn assert_finds(&self) {
        self.check(|side, [.., merged], found| {
            let got: Vec<_> = found
                .iter()
                .map(|f| (f.kind, f.symbol.as_str(), f.side))
                .collect();
            let want = [(FindingKind::MissingField, "T", Some(side))];
            assert_eq!(got, want, "{}, {side:?}\n{merged}", self.name);
        });
    }

    fn assert_silent(&self) {
        self.check(|side, [.., merged], found| {
            assert_eq!(found, [], "{}, {side:?}\n{merged}", self.name);
        });
    }
}

const BEAD: Case = case("the bead's case", HEAD, ADD, NEW);

#[test]
fn reports_a_subclass_without_the_new_abstract_method() {
    let cases = [
        BEAD,
        case(
            "imported names",
            "from abc import ABC, abstractmethod\n\n\nclass I(ABC):\n    @abstractmethod\n    def a(self): ...\n",
            ADD,
            NEW,
        ),
        case(
            "import abc",
            "import abc\n\n\nclass I(abc.ABC):\n    @abc.abstractmethod\n    def a(self): ...\n",
            "\n    @abc.abstractmethod\n    def b(self): ...\n",
            NEW,
        ),
        case(
            "metaclass",
            "from abc import ABCMeta, abstractmethod\n\n\nclass I(metaclass=ABCMeta):\n    \"\"\"Doc.\"\"\"\n\n    @abstractmethod\n    def a(self): ...\n",
            ADD,
            NEW,
        ),
        case(
            "property",
            HEAD,
            "\n    @property\n    @abstractmethod\n    def b(self): ...\n",
            NEW,
        ),
        case(
            "through a class in between",
            "class I(ABC):\n    @abstractmethod\n    def a(self): ...\n",
            ADD,
            "\n\nclass Mid(I):\n    x = 1\n\n\nclass T(Mid, object):\n    def a(self):\n        return 1\n\n\nt = T()\n",
        ),
        case(
            "created in a function",
            HEAD,
            ADD,
            "\n\nclass T(I):\n    def a(self):\n        return 1\n\n\ndef make(x: T | None = None) -> T:\n    return x or T()\n",
        ),
        case(
            "two methods",
            HEAD,
            "\n    @abstractmethod\n    def b(self): ...\n\n    @abstractmethod\n    def c(self): ...\n",
            NEW,
        ),
    ];
    for case in &cases {
        case.assert_finds();
    }
}

#[test]
fn reports_a_new_call_of_an_old_subclass() {
    let text = |method: &str, call: &str| {
        format!(
            "class I(ABC):\n    def a(self): ...\n{method}\n\nclass T(I):\n    pass\n{PAD}{call}"
        )
    };
    let base = text("", "");
    let ours = text(ADD, "");
    let theirs = text("", "\n\nt = T()\n");
    let merged = git_merge("new call", &base, &ours, &theirs);
    let found = check(Language::Python, &base, &ours, &theirs, &merged);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].side, Some(MergeSide::Ours));
}

#[test]
fn the_finding_names_the_file_and_the_methods() {
    BEAD.check(|side, [base, ours, theirs, merged], _| {
        let found = check_merge(&[FileVersions {
            path: "x.py",
            base,
            ours,
            theirs,
            merged,
        }]);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].path.as_deref(), Some("x.py"));
        let (a, b) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        assert_eq!(
            found[0].message,
            format!(
                "{a} added abstract method `I.b`, but `T` in {b} doesn't define it, \
                 so `T()` raises a TypeError"
            )
        );
    });
}

#[test]
fn silent_when_the_class_may_be_fine() {
    let cases = [
        case(
            "nobody creates it",
            HEAD,
            ADD,
            "\n\nclass T(I):\n    def a(self):\n        return 1\n",
        ),
        case(
            "abstract methods of its own",
            HEAD,
            ADD,
            "\n\nclass T(I):\n    @abstractmethod\n    def c(self): ...\n\n\nt = T()\n",
        ),
        case(
            "a second base from elsewhere",
            "from m import Mixin\n\n\nclass I(ABC):\n    @abstractmethod\n    def a(self): ...\n",
            ADD,
            "\n\nclass T(Mixin, I):\n    def a(self):\n        return 1\n\n\nt = T()\n",
        ),
        case(
            "a decorator on the subclass",
            HEAD,
            ADD,
            "\n\n@fill\nclass T(I):\n    def a(self):\n        return 1\n\n\nt = T()\n",
        ),
        case(
            "a decorator on the base class",
            "@fill\nclass I(ABC):\n    @abstractmethod\n    def a(self): ...\n",
            ADD,
            NEW,
        ),
        case(
            "it has the method",
            HEAD,
            ADD,
            "\n\nclass T(I):\n    def a(self):\n        return 1\n\n    def b(self):\n        return 2\n\n\nt = T()\n",
        ),
        case(
            "a mixin has the method",
            HEAD,
            ADD,
            "\n\nclass M:\n    def b(self):\n        return 2\n\n\nclass T(M, I):\n    def a(self):\n        return 1\n\n\nt = T()\n",
        ),
        case(
            "assigned method",
            HEAD,
            ADD,
            "\n\nclass T(I):\n    b = helper\n\n    def a(self):\n        return 1\n\n\nt = T()\n",
        ),
        case(
            "method under an if",
            HEAD,
            ADD,
            "\n\nclass T(I):\n    def a(self):\n        return 1\n\n    if FAST:\n        def b(self):\n            return 2\n\n\nt = T()\n",
        ),
        case(
            "no ABC",
            "class I:\n    @abstractmethod\n    def a(self): ...\n",
            ADD,
            NEW,
        ),
        case(
            "another ABC",
            "from m import ABC\n\n\nclass I(ABC):\n    @abstractmethod\n    def a(self): ...\n",
            ADD,
            NEW,
        ),
        case(
            "star import",
            "from m import *\n\n\nclass I(ABC):\n    @abstractmethod\n    def a(self): ...\n",
            ADD,
            NEW,
        ),
        case(
            "rebound",
            HEAD,
            ADD,
            "\n\nclass T(I):\n    def a(self):\n        return 1\n\n\nT = fill(T)\nt = T()\n",
        ),
        case(
            "rebound by a with",
            HEAD,
            ADD,
            "\n\nclass T(I):\n    def a(self):\n        return 1\n\n\nwith fill() as (T, x):\n    t = T()\n",
        ),
        case(
            "expected to fail",
            HEAD,
            ADD,
            "\n\nclass T(I):\n    def a(self):\n        return 1\n\n\ndef test_t():\n    with pytest.raises(TypeError):\n        T()\n",
        ),
        case(
            "in a try",
            HEAD,
            ADD,
            "\n\nclass T(I):\n    def a(self):\n        return 1\n\n\ntry:\n    t = T()\nexcept TypeError:\n    t = None\n",
        ),
        case(
            "__new__",
            "class I(ABC):\n    def __new__(cls):\n        return 1\n\n    @abstractmethod\n    def a(self): ...\n",
            ADD,
            NEW,
        ),
        case(
            "__abstractmethods__",
            HEAD,
            ADD,
            "\n\nclass T(I):\n    def a(self):\n        return 1\n\n\nT.__abstractmethods__ = frozenset()\nt = T()\n",
        ),
        case(
            "__hash__, which __eq__ sets",
            HEAD,
            "\n    @abstractmethod\n    def __hash__(self): ...\n",
            "\n\nclass T(I):\n    def a(self):\n        return 1\n\n    def __eq__(self, other):\n        return True\n\n\nt = T()\n",
        ),
        case(
            "bases in a cycle",
            HEAD,
            ADD,
            "\n\nclass A(T, I):\n    pass\n\n\nclass T(A):\n    def a(self):\n        return 1\n\n\nt = T()\n",
        ),
    ];
    for case in &cases {
        case.assert_silent();
    }
}

/// The same class twice is a finding of its own, so only this check's kind
/// is looked at.
#[test]
fn silent_on_a_class_defined_twice() {
    let twice = case(
        "defined twice",
        HEAD,
        ADD,
        "\n\nclass T(I):\n    def a(self):\n        return 1\n\n\nclass T(I):\n    def b(self):\n        return 1\n\n\nt = T()\n",
    );
    twice.check(|_, _, found| {
        assert!(
            found.iter().all(|f| f.kind != FindingKind::MissingField),
            "{found:?}"
        );
    });
}

#[test]
fn silent_when_base_has_the_problem() {
    case(
        "already in base",
        "class I(ABC):\n    @abstractmethod\n    def a(self): ...\n\n    @abstractmethod\n    def b(self): ...\n\n\nclass T(I):\n    def a(self):\n        return 1\n\n\nt = T()\n",
        "x = 1\n",
        "\n\ny = 2\n",
    )
    .assert_silent();
}

#[test]
fn silent_when_the_merged_text_does_not_parse() {
    let base = BEAD.text(false, false);
    let (a, b) = (BEAD.text(true, false), BEAD.text(false, true));
    let merged = format!("{}\ndef broken(:\n", BEAD.text(true, true));
    assert_eq!(check(Language::Python, &base, &a, &b, &merged), []);
    assert_eq!(check(Language::Python, &base, &b, &a, &merged), []);
}
