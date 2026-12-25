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

// A new `K()` in another file, after the other side made `K` abstract.

const PLAIN_K: &str =
    "from abc import ABC, abstractmethod\n\nclass K:\n    def run(self):\n        return 1\n";
const ABSTRACT_K: &str =
    "from abc import ABC, abstractmethod\n\nclass K(ABC):\n    @abstractmethod\n    def run(self):\n        ...\n";
const USE_K: &str = "from a import K\n\ndef f():\n    return K()\n";

/// `a.py`, where one side makes `K` abstract.
fn made_abstract() -> File {
    by_a("a.py", PLAIN_K, ABSTRACT_K)
}

/// `u.py`, which the other side changes to `new`.
fn uses(new: &str) -> File {
    by_b("u.py", "U = 0\n", new)
}

/// The one finding is about `K`, in the file `path`. `at` is how the message
/// gives the lines.
fn assert_creation(name: &str, path: &str, methods: &str, at: &str, files: &[File]) {
    for (side, found) in merge_all(name, files) {
        let (a, b) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let message =
            format!("{a} made {methods} abstract, but {b} added `K()` at {at}, which raises a TypeError");
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::MissingField,
            symbol: "K".to_string(),
            side: Some(side),
            message,
        };
        assert_eq!(found, [want], "{name}, {side:?}");
    }
}

#[test]
fn reports_a_new_call_of_a_class_made_abstract() {
    let run = "`K.run` (in a.py)";
    assert_creation(
        "py-made-abstract",
        "u.py",
        run,
        "line 4",
        &[made_abstract(), uses(USE_K)],
    );
    assert_creation(
        "py-new-abstract-method",
        "u.py",
        run,
        "line 4",
        &[
            by_a(
                "a.py",
                "from abc import ABC\n\nclass K(ABC):\n    pass\n",
                "from abc import ABC, abstractmethod\n\nclass K(ABC):\n    @abstractmethod\n    def run(self): ...\n",
            ),
            uses(USE_K),
        ],
    );
    assert_creation(
        "an alias",
        "u.py",
        run,
        "line 4",
        &[
            made_abstract(),
            uses("from a import K as L\n\ndef f():\n    return L()\n"),
        ],
    );
    assert_creation(
        "a relative import",
        "pkg/u.py",
        "`K.run` (in pkg/a.py)",
        "line 4",
        &[
            by_a("pkg/a.py", PLAIN_K, ABSTRACT_K),
            by_b("pkg/u.py", "U = 0\n", &USE_K.replace("from a", "from .a")),
        ],
    );
    assert_creation(
        "only the ABC base is new",
        "u.py",
        run,
        "line 4",
        &[
            by_a("a.py", &ABSTRACT_K.replace("(ABC)", ""), ABSTRACT_K),
            uses(USE_K),
        ],
    );
    assert_creation(
        "two methods and two calls",
        "u.py",
        "`K.run` (in a.py), `K.stop` (in a.py)",
        "lines 4, 7",
        &[
            by_a(
                "a.py",
                PLAIN_K,
                &format!("{ABSTRACT_K}\n    @abstractmethod\n    def stop(self): ...\n"),
            ),
            uses(&format!("{USE_K}\ndef g():\n    return [K(), K()]\n")),
        ],
    );
    assert_creation(
        "the abstract side tests that it fails",
        "u.py",
        run,
        "line 4",
        &[
            made_abstract(),
            uses(USE_K),
            by_a(
                "test_a.py",
                "",
                "import pytest\nfrom a import K\n\ndef test_k():\n    with pytest.raises(TypeError):\n        K()\n",
            ),
        ],
    );
}

#[test]
fn silent_when_the_new_call_may_be_fine() {
    let cases = [
        (
            "in a try",
            "from a import K\n\ntry:\n    k = K()\nexcept TypeError:\n    k = None\n",
        ),
        (
            "expected to fail",
            "from a import K\n\ndef test_k():\n    with pytest.raises(TypeError):\n        K()\n",
        ),
        ("in a lambda", "from a import K\n\nf = lambda: K()\n"),
        ("rebound", "from a import K\n\nK = fill(K)\nk = K()\n"),
        ("a parameter", "from a import K\n\ndef f(K):\n    return K()\n"),
        ("star import", "from a import K\nfrom m import *\n\nk = K()\n"),
        (
            "TYPE_CHECKING",
            "if TYPE_CHECKING:\n    from a import K\n\ndef f():\n    return K()\n",
        ),
        ("another module", "from b import K\n\nk = K()\n"),
        ("never called", "from a import K\n\nk = [K]\n"),
        (
            "xfail",
            "from a import K\n\n@pytest.mark.xfail\ndef test_k():\n    K()\n",
        ),
        (
            "patched",
            "from a import K\n\n@patch.multiple(K, run=1)\ndef test_k():\n    K()\n",
        ),
        ("does not parse", "from a import K\n\nk = K()\ndef broken(:\n"),
    ];
    for (name, new) in cases {
        assert_all_silent(name, &[made_abstract(), uses(new)]);
    }
    assert_all_silent(
        "two files may be the module",
        &[
            made_abstract(),
            by_a("a/__init__.py", "x = 1\n", "x = 2\n"),
            uses(USE_K),
        ],
    );
    assert_all_silent(
        "__abstractmethods__",
        &[
            made_abstract(),
            uses(USE_K),
            by_b("z.py", "x = 1\n", "x = 1\nT.__abstractmethods__ = ()\n"),
        ],
    );
}

#[test]
fn silent_when_the_class_made_abstract_may_be_created() {
    let new = "\n    def __new__(cls):\n        return object()\n";
    let cases = [
        ("__new__", format!("{PLAIN_K}{new}"), format!("{ABSTRACT_K}{new}")),
        (
            "another metaclass",
            PLAIN_K.replace("K:", "K(metaclass=Other):"),
            ABSTRACT_K.replace("(ABC)", "(metaclass=Other)"),
        ),
        (
            "no ABC",
            PLAIN_K.to_string(),
            ABSTRACT_K.replace("(ABC)", ""),
        ),
        (
            "abstract in base already",
            ABSTRACT_K.to_string(),
            format!("{ABSTRACT_K}\nx = 1\n"),
        ),
        (
            "another abstract method in base",
            ABSTRACT_K.to_string(),
            format!("{ABSTRACT_K}\n    @abstractmethod\n    def stop(self): ...\n"),
        ),
    ];
    for (name, base, a) in &cases {
        assert_all_silent(name, &[by_a("a.py", base, a), uses(USE_K)]);
    }
}

/// `a.py` as both sides change it: the head of the class, and its end.
fn both(base: [&str; 2], a: [&str; 2], b: [&str; 2]) -> File {
    let text = |[class, end]: [&str; 2]| {
        format!(
            "from abc import ABC, abstractmethod\n\n{class}\n    x = 1\n    y = 2\n    z = 3\n\n{end}"
        )
    };
    File {
        path: "a.py",
        base: text(base),
        a: text(a),
        b: text(b),
    }
}

#[test]
fn silent_when_no_side_alone_made_the_class_abstract() {
    let run = "    def run(self): ...\n";
    let marked = "    @abstractmethod\n    def run(self): ...\n";
    assert_all_silent(
        "half the change each",
        &[
            both(["class K:", run], ["class K(ABC):", run], ["class K:", marked]),
            uses(USE_K),
        ],
    );
    // The merged class binds `run` twice, which is a finding of its own, so only
    // this check's kind is looked at.
    let files = [
        both(
            ["class K(ABC):", ""],
            ["class K(ABC):", marked],
            ["class K(ABC):\n    run = helper\n", ""],
        ),
        uses(USE_K),
    ];
    for (side, found) in merge_all("the other side defines the method", &files) {
        assert!(
            found.iter().all(|f| f.kind != FindingKind::MissingField),
            "{side:?}: {found:?}"
        );
    }
}

#[test]
fn silent_when_the_abstract_side_has_the_call() {
    assert_all_silent(
        "it keeps the call",
        &[
            made_abstract(),
            by_b("u.py", USE_K, &format!("{USE_K}\n\nx = 1\n")),
        ],
    );
    assert_all_silent(
        "it adds a call too",
        &[
            made_abstract(),
            uses(USE_K),
            by_a("v.py", "V = 0\n", "from a import K\n\nk = K()\n"),
        ],
    );
    assert_all_silent(
        "it adds a call under an alias",
        &[
            made_abstract(),
            uses(USE_K),
            by_a("v.py", "V = 0\n", "from a import K as M\n\nk = M()\n"),
        ],
    );
    assert_all_silent(
        "it has a call in the file of the class",
        &[
            by_a(
                "a.py",
                &format!("{PLAIN_K}\ndef make():\n    return K()\n"),
                &format!("{ABSTRACT_K}\ndef make():\n    return K()\n"),
            ),
            uses(USE_K),
        ],
    );
    assert_all_silent(
        "it has a call in a file that does not parse",
        &[
            made_abstract(),
            uses(USE_K),
            by_a("v.py", "V = 0\n", "from a import K\nk = K()\ndef broken(:\n"),
        ],
    );
    assert_all_silent(
        "the call moved to a new file",
        &[
            made_abstract(),
            by_b("u.py", USE_K, "U = 0\n"),
            by_b("v.py", "", USE_K),
        ],
    );
    // What `u.py` had in base, and still has on the abstract side.
    let old = [
        (
            "an import in a function",
            "def f():\n    from a import K\n    return K()\n",
        ),
        ("a call through the module", "import a\n\ndef f():\n    return a.K()\n"),
        ("a star import", "from a import *\n\ndef f():\n    return K()\n"),
        (
            "another alias",
            "from a import K as L\n\ndef f():\n    return L()\n",
        ),
        (
            "a try",
            "from a import K\n\ndef f():\n    try:\n        return K()\n    finally:\n        pass\n",
        ),
        ("a lambda", "from a import K\n\nf = lambda: K()\n"),
    ];
    for (name, base) in old {
        assert_all_silent(name, &[made_abstract(), by_b("u.py", base, USE_K)]);
    }
}
