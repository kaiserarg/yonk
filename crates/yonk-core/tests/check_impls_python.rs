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
/// that made the `a` changes, in both side orders.
fn merge_all(name: &str, files: &[File]) -> [(MergeSide, Vec<Finding>); 2] {
    [MergeSide::Ours, MergeSide::Theirs].map(|side| {
        let texts: Vec<_> = files
            .iter()
            .map(|f| {
                let (ours, theirs) = match side {
                    MergeSide::Ours => (&f.a, &f.b),
                    MergeSide::Theirs => (&f.b, &f.a),
                };
                (ours, theirs, git_merge(name, &f.base, ours, theirs))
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

/// The one finding is about `T`, in the file `path`.
fn assert_all_find(name: &str, path: &str, files: &[File]) {
    for (side, found) in merge_all(name, files) {
        let got: Vec<_> = found
            .iter()
            .map(|f| (f.path.as_deref(), f.kind, f.symbol.as_str(), f.side))
            .collect();
        let want = [(Some(path), FindingKind::MissingField, "T", Some(side))];
        assert_eq!(got, want, "{name}, {side:?}: {found:?}");
    }
}

fn assert_all_silent(name: &str, files: &[File]) {
    for (side, found) in merge_all(name, files) {
        assert_eq!(found, [], "{name}, {side:?}");
    }
}

const ABC: &str = "from abc import ABC, abstractmethod\n\n\n";
const USE: &str = "from base import I\n\nx = 1\n";

/// The file of `I`, to which one side adds the abstract method `b`.
fn base_file(path: &'static str) -> File {
    let old = format!("{ABC}{HEAD}");
    by_a(path, &old, &format!("{old}{ADD}"))
}

/// A file with the imports `head`, to which the other side adds `new`.
fn user(path: &'static str, head: &str, new: &str) -> File {
    by_b(path, head, &format!("{head}{new}"))
}

/// `NEW` with other bases.
fn new_with(bases: &str) -> String {
    NEW.replace("(I)", &format!("({bases})"))
}

#[test]
fn follows_an_imported_base_class() {
    let cases: Vec<(&str, &str, Vec<File>)> = vec![
        (
            "a new subclass in an old file",
            "t.py",
            vec![base_file("base.py"), user("t.py", USE, NEW)],
        ),
        (
            "the subclass's file first",
            "a.py",
            vec![user("a.py", USE, NEW), base_file("base.py")],
        ),
        (
            "a new file",
            "t.py",
            vec![
                base_file("base.py"),
                by_b("t.py", "", &format!("{USE}{NEW}")),
            ],
        ),
        (
            "a relative import",
            "pkg/t.py",
            vec![
                base_file("pkg/base.py"),
                user("pkg/t.py", "from .base import I\n", NEW),
            ],
        ),
        (
            "a package under src",
            "tests/t.py",
            vec![
                base_file("src/pkg/base.py"),
                user("tests/t.py", "from pkg.base import I\n", NEW),
            ],
        ),
        (
            "a class of a package's __init__.py",
            "t.py",
            vec![base_file("base/__init__.py"), user("t.py", USE, NEW)],
        ),
        (
            "an alias",
            "t.py",
            vec![
                base_file("base.py"),
                user("t.py", "from base import I as Base\n", &new_with("Base")),
            ],
        ),
        (
            "an alias, and a class with the imported name",
            "t.py",
            vec![
                base_file("base.py"),
                user(
                    "t.py",
                    "from base import I as BaseI\n\n\nclass I(BaseI):\n    y = 1\n",
                    NEW,
                ),
            ],
        ),
        (
            "one of several names",
            "t.py",
            vec![
                base_file("base.py"),
                user("t.py", "from base import (\n    H,\n    I,  # it\n)\n", NEW),
            ],
        ),
        (
            "a class in between in the subclass's file",
            "t.py",
            vec![
                base_file("base.py"),
                user(
                    "t.py",
                    &format!("{USE}\n\nclass Mid(I):\n    y = 1\n"),
                    &new_with("Mid"),
                ),
            ],
        ),
        (
            "a class in between in a third file",
            "t.py",
            vec![
                base_file("base.py"),
                user("mid.py", USE, "\n\nclass Mid(I):\n    y = 1\n"),
                user("t.py", "from mid import Mid\n", &new_with("Mid")),
            ],
        ),
        (
            "a new call of an old subclass",
            "t.py",
            vec![
                base_file("base.py"),
                user(
                    "t.py",
                    &format!("{USE}\n\nclass T(I):\n    def a(self):\n        return 1\n"),
                    "\n\nt = T()\n",
                ),
            ],
        ),
    ];
    for (name, path, files) in &cases {
        assert_all_find(name, path, files);
    }
}

#[test]
fn the_finding_names_the_file_of_an_imported_base() {
    let head = "from base import I as Base\n";
    let files = [base_file("base.py"), user("t.py", head, &new_with("Base"))];
    for (side, found) in merge_all("message", &files) {
        let (a, b) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let messages: Vec<_> = found.iter().map(|f| f.message.as_str()).collect();
        let want = format!(
            "{a} added abstract method `I.b` (in base.py), but `T` in {b} doesn't define it, \
             so `T()` raises a TypeError"
        );
        assert_eq!(messages, [want]);
    }
}

#[test]
fn silent_when_a_class_with_an_imported_base_may_be_fine() {
    let cases = [
        (
            "it has the method",
            "\n\nclass T(I):\n    def a(self):\n        return 1\n\n    def b(self):\n        return 2\n\n\nt = T()\n"
                .to_string(),
        ),
        (
            "a mixin has the method",
            format!(
                "\n\nclass M:\n    def b(self):\n        return 2\n{}",
                new_with("M, I")
            ),
        ),
        ("nobody creates it", NEW.replace("t = T()\n", "t = 1\n")),
        (
            "expected to fail",
            NEW.replace("t = T()\n", "with pytest.raises(TypeError):\n    T()\n"),
        ),
    ];
    for (name, new) in &cases {
        assert_all_silent(name, &[base_file("base.py"), user("t.py", USE, new)]);
    }
}

#[test]
fn silent_when_the_import_is_unclear() {
    let heads = [
        ("outside the merge", "from other import I\n"),
        ("above the root", "from ..base import I\n"),
        (
            "under a try",
            "try:\n    from base import I\nexcept ImportError:\n    I = object\n",
        ),
        (
            "only in a try",
            "try:\n    from base import I\nfinally:\n    x = 1\n",
        ),
        (
            "TYPE_CHECKING",
            "if TYPE_CHECKING:\n    from base import I\n",
        ),
        ("in a function", "def f():\n    from base import I\n"),
        (
            "imported twice",
            "from base import I\nfrom other import I\n",
        ),
        ("rebound", "from base import I\n\nI = fill(I)\n"),
        ("star import", "from base import I\nfrom other import *\n"),
        ("only a star import", "from base import *\n"),
        ("another name", "from base import H as I\n"),
        ("a module of that name", "import I\n"),
    ];
    for (name, head) in heads {
        assert_all_silent(name, &[base_file("base.py"), user("t.py", head, NEW)]);
    }
    assert_all_silent(
        "two files may be the module",
        &[
            base_file("base.py"),
            by_a("base/__init__.py", "x = 1\n", "x = 2\n"),
            user("t.py", USE, NEW),
        ],
    );
    assert_all_silent(
        "re-exported",
        &[
            base_file("pkg/base.py"),
            by_a(
                "pkg/__init__.py",
                "from .base import I\n",
                "from .base import I\n\nx = 1\n",
            ),
            user("t.py", "from pkg import I\n", NEW),
        ],
    );
}

#[test]
fn silent_when_the_imported_base_is_unclear() {
    let bases = [
        ("decorated", format!("{ABC}@fill\n{HEAD}")),
        ("star import", format!("from m import *\n{ABC}{HEAD}")),
        ("rebound", format!("{ABC}I = 1\n\n\n{HEAD}")),
        (
            "another ABC",
            format!("from abc import abstractmethod\nfrom m import ABC\n\n\n{HEAD}"),
        ),
        (
            "another abstractmethod",
            format!("from abc import ABC\nfrom m import abstractmethod\n\n\n{HEAD}"),
        ),
        (
            "abstractmethod under an alias",
            format!("from abc import ABC\nfrom m import x as abstractmethod\n\n\n{HEAD}"),
        ),
        ("does not parse", format!("def broken(:\n\n\n{ABC}{HEAD}")),
        ("no ABC", format!("{ABC}{}", HEAD.replace("(ABC)", ""))),
    ];
    for (name, old) in &bases {
        let base = by_a("base.py", old, &format!("{old}{ADD}"));
        assert_all_silent(name, &[base, user("t.py", USE, NEW)]);
    }
}

#[test]
fn silent_when_the_merge_did_not_break_the_imported_base() {
    let old = format!("{ABC}{HEAD}{ADD}");
    assert_all_silent(
        "abstract in base already",
        &[
            by_a("base.py", &old, &format!("{old}\n\nx = 1\n")),
            user("t.py", USE, NEW),
        ],
    );
    assert_all_silent(
        "the subclass lacked another method already",
        &[
            base_file("base.py"),
            user("t.py", USE, "\n\nclass T(I):\n    y = 1\n\n\nt = T()\n"),
        ],
    );
    assert_all_silent(
        "one side did both",
        &[
            base_file("base.py"),
            by_a("t.py", USE, &format!("{USE}{NEW}")),
            by_b("z.py", "x = 1\n", "x = 2\n"),
        ],
    );
}

#[test]
fn silent_when_abstract_methods_change_in_another_file() {
    assert_all_silent(
        "__abstractmethods__",
        &[
            base_file("base.py"),
            user("t.py", USE, NEW),
            by_b("z.py", "x = 1\n", "x = 1\nT.__abstractmethods__ = ()\n"),
        ],
    );
}

/// Such files can't be imported, but reading them has to end.
#[test]
fn an_import_cycle_ends() {
    let a = format!("{ABC}from t import T\n\n\nclass A(T, ABC):\n    x = 1\n");
    let t = "from a import A\n";
    assert_all_silent(
        "cycle",
        &[
            by_a("a.py", &a, &format!("{a}{ADD}")),
            user("t.py", t, "\n\nclass T(A):\n    y = 1\n\n\nt = T()\n"),
        ],
    );
    // The cycle is above the class: `T(A)`, `A(B)`, `B(A)`.
    let a = a.replace("from t import T", "from b import B");
    let files = [
        by_a(
            "a.py",
            &a.replace("(T,", "(B,"),
            &format!("{}{ADD}", a.replace("(T,", "(B,")),
        ),
        by_b(
            "b.py",
            "from a import A\n",
            "from a import A\n\n\nclass B(A):\n    y = 1\n",
        ),
        user("t.py", t, "\n\nclass T(A):\n    y = 1\n\n\nt = T()\n"),
    ];
    assert_all_silent("cycle above", &files);
}
