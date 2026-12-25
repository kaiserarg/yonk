//! A Python class or static method that lost its decorator on one side while
//! the other adds a call on the class through its module, `a.K.make(1)` (bead
//! yonk-1lp83.164). Git merges these clean.
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// A file's path and its text in base, on the side that drops the decorator,
/// and on the side that adds the call.
type File = (&'static str, [String; 3]);

const CLASS_MAKE: &str =
    "class K:\n    @classmethod\n    def make(cls, n):\n        return n\n";
const STATIC_MAKE: &str = "class K:\n    @staticmethod\n    def make(n):\n        return n\n";
const MAKE: &str = "class K:\n    def make(self, n):\n        return n\n";
const CALL: &str = "import a\n\nx = a.K.make(1)\n";
const DIRECT: &str = "from a import K\n\nx = K.make(1)\n";

fn file(path: &'static str, base: &str, changed: &str, used: &str) -> File {
    (path, [base, changed, used].map(str::to_string))
}

/// `a.py` loses the decorator on one side.
fn dropped() -> File {
    file("a.py", CLASS_MAKE, MAKE, CLASS_MAKE)
}

/// The bead's case with `user` as the new text of `main.py`.
fn with_user(user: &str) -> Vec<File> {
    vec![dropped(), file("main.py", "x = 1\n", "x = 1\n", user)]
}

/// Every finding on the line merge of `files`, which must be clean, in both
/// side orders, with the side that dropped the decorator.
fn findings(name: &str, files: &[File]) -> [(MergeSide, Vec<Finding>); 2] {
    [MergeSide::Ours, MergeSide::Theirs].map(|side| {
        let texts: Vec<_> = files
            .iter()
            .map(|(path, [base, changed, used])| {
                let (ours, theirs) = match side {
                    MergeSide::Ours => (changed, used),
                    MergeSide::Theirs => (used, changed),
                };
                let merge = merge_lines(base, ours, theirs, &Labels::default());
                assert!(merge.is_clean(), "{name}: {path} conflicts");
                for text in [base, ours, theirs, &merge.text] {
                    let parsed = parse_entities(Language::Python, text);
                    assert!(parsed.is_ok(), "{name}: {parsed:?}\n{text}");
                }
                (*path, base, ours, theirs, merge.text)
            })
            .collect();
        let versions: Vec<_> = texts
            .iter()
            .map(|(path, base, ours, theirs, merged)| FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            })
            .collect();
        (side, check_merge(&versions))
    })
}

/// Exactly one finding, in `path`, for a call on `receiver` at `line` that
/// leaves `n` without an argument.
fn assert_lacks(name: &str, files: &[File], path: &str, receiver: &str, line: usize) {
    for (side, found) in findings(name, files) {
        let (x, y) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.to_string()),
            // Any kind but `BothEdited` makes `yonk check` exit 2.
            kind: FindingKind::ArityMismatch,
            symbol: "make".to_string(),
            side: Some(side),
            message: format!(
                "{x} made `K.make` an instance method, but {y} added `{receiver}.make(..)` \
                 on the class (line {line}), which lacks the argument `n`"
            ),
        };
        assert_eq!(found, [want], "{name}, dropped by {side:?}");
    }
}

fn assert_silent(name: &str, files: &[File]) {
    for (side, found) in findings(name, files) {
        // Both sides editing one definition is a review note, not a break.
        let breaks: Vec<_> = found
            .iter()
            .filter(|f| f.kind != FindingKind::BothEdited)
            .collect();
        assert!(breaks.is_empty(), "{name}, dropped by {side:?}: {found:?}");
    }
}

#[test]
fn reports_a_call_through_the_module() {
    assert_lacks("py-classmethod-mod", &with_user(CALL), "main.py", "a.K", 3);
    let files = [
        file("a.py", STATIC_MAKE, MAKE, STATIC_MAKE),
        file("main.py", "x = 1\n", "x = 1\n", CALL),
    ];
    assert_lacks("staticmethod", &files, "main.py", "a.K", 3);

    let cases = [
        ("alias", "import a as m\n\nx = m.K.make(1)\n", "m.K", 3),
        ("import list", "import os, a\n\nx = a.K.make(1)\n", "a.K", 3),
        ("in a function", "import a\n\ndef f():\n    return a.K.make(1)\n", "a.K", 4),
        // `a.K` elsewhere in the file, or a like name, replaces nothing.
        ("other stores", "import a\n\na.KK = b.k = a.K\nx = a.K.make(1)\n", "a.K", 4),
    ];
    for (name, user, receiver, line) in cases {
        assert_lacks(name, &with_user(user), "main.py", receiver, line);
    }
}

#[test]
fn reports_a_call_through_an_aliased_submodule() {
    let user = "import p.a as m\n\nx = m.K.make(1)\n";
    let files = [
        file("p/a.py", CLASS_MAKE, MAKE, CLASS_MAKE),
        file("main.py", "x = 1\n", "x = 1\n", user),
    ];
    assert_lacks("submodule", &files, "main.py", "m.K", 3);
}

#[test]
fn reports_a_class_whose_only_base_is_object() {
    let edit = |text: &str| text.replace("class K:", "class K(object):");
    let (old, new) = (edit(CLASS_MAKE), edit(MAKE));
    let files = [file("a.py", &old, &new, &old), file("main.py", "", "", CALL)];
    assert_lacks("object", &files, "main.py", "a.K", 3);
}

/// The module docs list these as missed.
#[test]
fn misses_a_class_reached_through_a_package() {
    for (name, user) in [
        ("package", "import p.a\n\nx = p.a.K.make(1)\n"),
        ("from a package", "from p import a\n\nx = a.K.make(1)\n"),
        (
            "named twice",
            "import p.a as a\nfrom p.a import X\n\nx = a.K.make(1)\n",
        ),
    ] {
        let files = [
            file("p/a.py", CLASS_MAKE, MAKE, CLASS_MAKE),
            file("main.py", "x = 1\n", "x = 1\n", user),
        ];
        assert_silent(name, &files);
    }
}

/// A replaced `a.K` only makes calls through the module unsure.
#[test]
fn still_reports_a_direct_call_beside_a_replaced_class() {
    let mut files = with_user(DIRECT);
    let patch = "import a\n\na.K = Fake\n";
    files.push(file("c.py", patch, patch, patch));
    assert_lacks("direct", &files, "main.py", "K", 3);
}

#[test]
fn ignores_a_module_name_that_may_mean_something_else() {
    let cases = [
        ("assigned", "import a\n\na = other()\nx = a.K.make(1)\n"),
        ("parameter", "import a\n\ndef f(a):\n    return a.K.make(1)\n"),
        ("loop", "import a\n\nfor a in b:\n    a.K.make(1)\n"),
        ("with", "import a\n\nwith b as a:\n    a.K.make(1)\n"),
        ("global", "import a\n\ndef f():\n    global a\n    a = b\n\nx = a.K.make(1)\n"),
        ("twice", "import a\nimport a\n\nx = a.K.make(1)\n"),
        ("two modules", "import a\nimport b as a\n\nx = a.K.make(1)\n"),
        ("in a function", "def f():\n    import a\n    return a.K.make(1)\n"),
        ("in an if", "if b:\n    import a\n\nx = a.K.make(1)\n"),
        ("in a try", "try:\n    import a\nexcept ImportError:\n    a = None\n\nx = a.K.make(1)\n"),
        ("star import", "import a\nfrom b import *\n\nx = a.K.make(1)\n"),
        ("another module", "import c\n\nx = c.K.make(1)\n"),
        ("another module as a", "import c as a\n\nx = a.K.make(1)\n"),
        ("no import", "x = a.K.make(1)\n"),
        ("attribute of another", "import a\n\nx = b.a.K.make(1)\n"),
        ("annotation", "import a\n\ndef f(x: a.K.make(1)):\n    return x\n"),
    ];
    for (name, user) in cases {
        assert_silent(name, &with_user(user));
    }
    let mut files = with_user(CALL);
    files.push(file("a/__init__.py", "y = 1\n", "y = 1\n", "y = 1\n"));
    assert_silent("module and package", &files);
}

#[test]
fn ignores_a_class_that_may_be_replaced_in_its_module() {
    let cases = [
        ("assigned", "a.K = Fake\n"),
        ("among others", "b, a.K = c\n"),
        ("deleted", "del a.K\n"),
        ("setattr", "setattr(a, \"K\", Fake)\n"),
        ("patch", "patch(\"a.K\")\n"),
        ("__dict__", "a.__dict__[\"K\"] = Fake\n"),
    ];
    for (name, replace) in cases {
        let user = format!("import a\n\n{replace}x = a.K.make(1)\n");
        assert_silent(name, &with_user(&user));
        // In a file that never says `make`.
        let other = format!("import a\n\n{replace}");
        let mut files = with_user(CALL);
        files.push(file("c.py", &other, &other, &other));
        assert_silent(name, &files);
    }
    assert_silent("member", &with_user("import a\n\na.K.make = f\nx = a.K.make(1)\n"));
}

/// A file that the check can't read may replace the class too.
#[test]
fn ignores_a_class_that_an_unreadable_file_mentions() {
    let versions = |notes: &'static str| {
        [
            FileVersions { path: "a.py", base: CLASS_MAKE, ours: MAKE, theirs: CLASS_MAKE, merged: MAKE },
            FileVersions { path: "main.py", base: "", ours: "", theirs: CALL, merged: CALL },
            FileVersions { path: "c.pyx", base: notes, ours: notes, theirs: notes, merged: notes },
        ]
    };
    assert_eq!(check_merge(&versions("cdef other")).len(), 1);
    assert_eq!(check_merge(&versions("import a\na.K = Fake\n")), []);
}

#[test]
fn ignores_a_call_that_fits_or_is_unclear() {
    let cases = [
        ("instance", "x = a.K.make(k, 1)\n"),
        ("instance by keyword", "x = a.K.make(self=k, n=1)\n"),
        ("splat", "x = a.K.make(*xs)\n"),
        ("double splat", "x = a.K.make(**kw)\n"),
        ("argument and splat", "x = a.K.make(1, *xs)\n"),
        ("not a call", "x = a.K.make\n"),
        ("raises", "with pytest.raises(TypeError):\n    a.K.make(1)\n"),
        ("try", "try:\n    a.K.make(1)\nexcept TypeError:\n    pass\n"),
    ];
    for (name, user) in cases {
        assert_silent(name, &with_user(&format!("import a\n\n{user}")));
    }
}

#[test]
fn ignores_a_class_with_a_base() {
    for (name, head) in [("base", "class K(Base):"), ("metaclass", "class K(metaclass=M):")] {
        let edit = |text: &str| text.replace("class K:", head);
        let (old, new) = (edit(CLASS_MAKE), edit(MAKE));
        let files = [file("a.py", &old, &new, &old), file("main.py", "", "", CALL)];
        assert_silent(name, &files);
    }
    let sub = "\n\nclass L(a.K):\n    def make(self, n):\n        return 2\n";
    assert_silent("overridden", &with_user(&format!("{CALL}{sub}")));
}

#[test]
fn ignores_a_call_that_the_merge_did_not_break() {
    let u = |base: &str, changed: &str, used: &str| file("main.py", base, changed, used);
    let elsewhere = "import a\nimport m\n\nx = m.K.make(1)\n";
    let here = elsewhere.replace("m.K", "a.K");
    for (name, files) in [
        ("on the changing side only", vec![dropped(), u("", CALL, "")]),
        ("in base", vec![dropped(), u(CALL, CALL, CALL)]),
        ("in base, edited", vec![dropped(), u(CALL, CALL, &CALL.replace("(1)", "(2)"))]),
        ("on both sides", vec![dropped(), u("", CALL, CALL)]),
        ("moved", vec![dropped(), u(CALL, CALL, ""), file("v.py", "", "", CALL)]),
        ("another receiver", vec![dropped(), u(elsewhere, elsewhere, &here)]),
        ("was direct", vec![dropped(), u(DIRECT, DIRECT, CALL)]),
        ("both dropped it", vec![file("a.py", CLASS_MAKE, MAKE, MAKE), u("", "", CALL)]),
        ("only the call", vec![file("a.py", CLASS_MAKE, CLASS_MAKE, CLASS_MAKE), u("", "", CALL)]),
        ("only the decorator", vec![dropped(), u("", "", "")]),
    ] {
        assert_silent(name, &files);
    }
}
