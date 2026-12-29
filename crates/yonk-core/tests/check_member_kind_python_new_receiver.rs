//! A Python method that one side turns into a property while the other side
//! adds a call of it directly on a new instance, `K().size()` or
//! `a.K().size()` (bead yonk-1lp83.247). Git merges these clean.
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// A file's path and its text in base, on the side that changes the member,
/// and on the side that uses it.
type File = (&'static str, [String; 3]);

const METHOD: &str = "class K:\n    def size(self):\n        return 1\n";
const NO_USE: &str = "def z():\n    return 0\n";
/// Both ways to reach the class: the import, and the new instance.
const BOTH: [(&str, &str); 2] = [("from a import K", "K()"), ("import a", "a.K()")];

fn file(path: &'static str, base: &str, changed: &str, used: &str) -> File {
    (path, [base, changed, used].map(str::to_string))
}

/// Every finding on the line merge of `files`, which must be clean, in both
/// side orders, with the side that changed the member.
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

/// Exactly one finding, in `path`, for a new call written as `call`.
fn assert_finds(name: &str, files: &[File], path: &str, call: &str) {
    for (side, found) in findings(name, files) {
        let (x, y) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.to_string()),
            // Any kind but `BothEdited` makes `yonk check` exit 2.
            kind: FindingKind::ArityMismatch,
            symbol: "size".to_string(),
            side: Some(side),
            message: format!("{x} made `K.size` a property, but {y} added {call}"),
        };
        assert_eq!(found, [want], "{name}, changed by {side:?}");
    }
}

fn assert_silent(name: &str, files: &[File]) {
    for (side, found) in findings(name, files) {
        // Both sides editing one definition is a review note, not a break.
        let breaks: Vec<_> = found
            .iter()
            .filter(|f| f.kind != FindingKind::BothEdited)
            .collect();
        assert!(breaks.is_empty(), "{name}, changed by {side:?}: {found:?}");
    }
}

/// `text` with `size` as a property.
fn property(text: &str) -> String {
    let new = text.replacen("    def size(", "    @property\n    def size(", 1);
    assert_ne!(text, new);
    new
}

/// One side makes `size` of `class` a property; the other writes `user`.
fn with_user(class: &str, user: &str) -> Vec<File> {
    vec![
        file("a.py", class, &property(class), class),
        file("b.py", NO_USE, NO_USE, user),
    ]
}

/// [`with_user`], and a file `c.py` that no side changes.
fn with_other(class: &str, user: &str, other: &str) -> Vec<File> {
    let mut files = with_user(class, user);
    files.push(file("c.py", other, other, other));
    files
}

/// A file with `import` and a function that calls `size` on `new`.
fn calling(import: &str, new: &str) -> String {
    format!("{import}\n\n\ndef z():\n    return {new}.size()\n")
}

/// `template` with `{I}` as the import and `{K}` as the new instance.
fn fill(template: &str, (import, new): (&str, &str)) -> String {
    template.replace("{I}", import).replace("{K}", new)
}

/// Silent for both receivers, with [`METHOD`] and the user file `template`.
fn assert_user_silent(name: &str, template: &str) {
    for way in BOTH {
        assert_silent(name, &with_user(METHOD, &fill(template, way)));
    }
}

/// Silent for both receivers when `size` is in `class`, though the same call
/// on [`METHOD`] is reported.
fn assert_class_silent(name: &str, class: &str) {
    for (import, new) in BOTH {
        assert_silent(name, &with_user(class, &calling(import, new)));
    }
}

#[test]
fn reports_the_smallest_cases() {
    let user = "import a\n\n\ndef z():\n    return a.K().size()\n";
    let files = with_user(METHOD, user);
    assert_finds("py-prop-ctor-call", &files, "b.py", "`a.K().size()`");
    let user = "from a import K\n\n\ndef z():\n    return K().size()\n";
    let files = with_user(METHOD, user);
    assert_finds("py-prop-from-new", &files, "b.py", "`K().size()`");
}

#[test]
fn reports_other_names_places_and_arguments() {
    let cases = [
        ("alias", calling("import a as m", "m.K()"), "`m.K().size()`"),
        (
            "class alias",
            calling("from a import K as J", "J()"),
            "`J().size()`",
        ),
        (
            "top level",
            "import a\n\nx = a.K().size()\n".to_string(),
            "`a.K().size()`",
        ),
        (
            "top level, by name",
            "from a import K\n\nx = K().size()\n".to_string(),
            "`K().size()`",
        ),
        (
            "arguments",
            calling("from a import K", "K(1, 2)"),
            "`K(..).size()`",
        ),
        (
            "lines",
            calling("import a", "a.K(\n        f(1),\n        2,\n    )"),
            "`a.K(..).size()`",
        ),
        (
            "two uses",
            "from a import K\n\n\ndef z():\n    return K().size() + K().size()\n".to_string(),
            "`K().size()` (2 such uses)",
        ),
    ];
    for (name, user, call) in cases {
        assert_finds(name, &with_user(METHOD, &user), "b.py", call);
    }
    let object = METHOD.replace("class K:", "class K(object):");
    for (import, new) in BOTH {
        let files = with_user(&object, &calling(import, new));
        assert_finds("object", &files, "b.py", &format!("`{new}.size()`"));
    }
}

#[test]
fn reports_a_call_in_the_file_of_the_class() {
    let base = format!("{METHOD}\n\ndef pad():\n    return 0\n\n\n{NO_USE}");
    let used = base.replace(NO_USE, "def z():\n    return K().size()\n");
    let files = [file("a.py", &base, &property(&base), &used)];
    assert_finds("same file", &files, "a.py", "`K().size()`");
}

#[test]
fn silent_when_the_property_may_be_callable() {
    let annotated = METHOD.replace("(self):", "(self) -> Callable:");
    let imported = format!("from typing import Callable\n\n\n{annotated}");
    assert_class_silent("annotation", &imported);
    for value in ["lambda: 1", "make()", "self.x"] {
        assert_class_silent(value, &METHOD.replace("return 1", &format!("return {value}")));
    }
}

#[test]
fn silent_for_a_class_that_may_make_something_else() {
    let method = |def: &str| format!("{METHOD}\n    def {def}:\n        return make(cls)\n");
    let cases = [
        ("base", METHOD.replace("K:", "K(Base):")),
        ("metaclass", METHOD.replace("K:", "K(metaclass=M):")),
        ("dataclass", format!("@dataclass\n{METHOD}")),
        ("decorator", format!("@wrap\n{METHOD}")),
        ("__getattr__", method("__getattr__(cls, name)")),
        ("__new__", method("__new__(cls)")),
    ];
    for (name, class) in cases {
        assert_class_silent(name, &class);
    }
}

/// The user's side adds a base or a decorator, so only some versions have it.
#[test]
fn silent_when_one_version_has_a_base_or_a_decorator() {
    let padded = format!("X = 1\n\n\nclass K:\n    A = 1\n    B = 2\n\n{}", &METHOD[9..]);
    for (name, used) in [
        ("base", padded.replace("K:", "K(Base):")),
        ("decorator", padded.replace("class K:", "@dataclass\nclass K:")),
    ] {
        for (import, new) in BOTH {
            let user = calling(import, new);
            let files = [
                file("a.py", &padded, &property(&padded), &used),
                file("b.py", NO_USE, NO_USE, &user),
            ];
            assert_silent(name, &files);
        }
    }
}

#[test]
fn silent_when_a_name_may_mean_something_else() {
    for (name, user) in [
        ("K again", "from a import K\n\nK = wrap(K)\n\n\ndef z():\n    return K().size()\n"),
        ("a again", "import a\n\na = other()\n\n\ndef z():\n    return a.K().size()\n"),
        ("parameter K", "from a import K\n\n\ndef z(K):\n    return K().size()\n"),
        ("parameter a", "import a\n\n\ndef z(a):\n    return a.K().size()\n"),
        ("local K", "def z():\n    from a import K\n    return K().size()\n"),
        ("local a", "def z():\n    import a\n    return a.K().size()\n"),
        ("K in an if", "if X:\n    from a import K\n\n\ndef z():\n    return K().size()\n"),
        ("a in an if", "if X:\n    import a\n\n\ndef z():\n    return a.K().size()\n"),
        ("star", "from a import *\n\n\ndef z():\n    return K().size()\n"),
        ("star too", "import a\nfrom q import *\n\n\ndef z():\n    return a.K().size()\n"),
        ("other module", "from q import K\n\n\ndef z():\n    return K().size()\n"),
        ("other module a", "import q\n\n\ndef z():\n    return q.K().size()\n"),
        ("store", "import a\n\na.K = Fake\n\n\ndef z():\n    return a.K().size()\n"),
    ] {
        assert_silent(name, &with_user(METHOD, user));
    }
    let files = with_other(METHOD, &calling("import a", "a.K()"), "import a\n\na.K = Fake\n");
    assert_silent("store elsewhere", &files);
}

#[test]
fn silent_when_the_call_is_expected_to_fail() {
    for (name, user) in [
        (
            "raises",
            "import pytest\n{I}\n\n\ndef test_z():\n    with pytest.raises(TypeError):\n        {K}.size()\n",
        ),
        (
            "try",
            "{I}\n\n\ndef z():\n    try:\n        return {K}.size()\n    except TypeError:\n        return 0\n",
        ),
        (
            "assertRaises",
            "{I}\n\n\ndef test_z(self):\n    self.assertRaises(TypeError, lambda: {K}.size())\n",
        ),
        (
            "xfail",
            "import pytest\n{I}\n\n\n@pytest.mark.xfail\ndef test_z():\n    {K}.size()\n",
        ),
        (
            "tested",
            "{I}\n\n\ndef z():\n    return {K}.size() if callable({K}.size) else {K}.size\n",
        ),
        (
            "tested at the top level",
            "{I}\n\nx = callable({K}.size) and {K}.size()\n",
        ),
    ] {
        assert_user_silent(name, user);
    }
}

#[test]
fn silent_for_other_receivers() {
    for (name, user) in [
        ("annotation", "{I}\n\n\ndef z(x: {K}.size()):\n    return 0\n"),
        ("result", "{I}\n\n\ndef z():\n    return {K}.other().size()\n"),
        ("other class", "{I}\n\n\ndef z():\n    return L().size()\n"),
        ("other class of a module", "import a\n\n\ndef z():\n    return a.L().size()\n"),
    ] {
        assert_user_silent(name, user);
    }
    for (import, class) in [("from a import K", "K"), ("import a", "a.K")] {
        assert_silent("the class", &with_user(METHOD, &calling(import, class)));
    }
}

#[test]
fn silent_when_the_merge_does_not_break_it() {
    let changed = property(METHOD);
    for (import, new) in BOTH {
        let user = calling(import, new);
        let a = |base: &str, x: &str, y: &str| file("a.py", base, x, y);
        let b = |base: &str, x: &str, y: &str| file("b.py", base, x, y);
        for (name, files) in [
            (
                "one side",
                [a(METHOD, &changed, METHOD), b(NO_USE, &user, NO_USE)],
            ),
            (
                "call in base",
                [
                    a(METHOD, &changed, METHOD),
                    b(&user, &user, &format!("{user}\n\nX = 1\n")),
                ],
            ),
            (
                "call on both sides",
                [a(METHOD, &changed, METHOD), b(NO_USE, &user, &user)],
            ),
            (
                "property in base",
                [a(&changed, &changed, &changed), b(NO_USE, NO_USE, &user)],
            ),
            (
                "property on both sides",
                [a(METHOD, &changed, &changed), b(NO_USE, NO_USE, &user)],
            ),
        ] {
            assert_silent(name, &files);
        }
        let moved = [
            a(METHOD, &changed, METHOD),
            b(&user, &user, NO_USE),
            file("c.py", "", "", &user),
        ];
        assert_silent("moved", &moved);
    }
    let held = "from a import K\n\n\ndef z():\n    k = K()\n    return k.size()\n";
    let direct = calling("from a import K", "K()");
    let files = [
        file("a.py", METHOD, &changed, METHOD),
        file("b.py", held, held, &direct),
    ];
    assert_silent("rewritten", &files);
}

/// What the module docs list as missed.
#[test]
fn silent_for_the_documented_misses() {
    for (import, new) in BOTH {
        let read = format!("{import}\n\n\ndef z():\n    return {new}.size\n");
        let files = [
            file("a.py", &property(METHOD), METHOD, &property(METHOD)),
            file("b.py", NO_USE, NO_USE, &read),
        ];
        assert_silent("read", &files);
        let user = calling(import, &format!("({new})"));
        assert_silent("parentheses", &with_user(METHOD, &user));
    }
    let held = "import a\n\n\ndef z():\n    k = a.K()\n    return k.size()\n";
    assert_silent("held", &with_user(METHOD, held));
    let package = [
        file("p/a.py", METHOD, &property(METHOD), METHOD),
        file("b.py", NO_USE, NO_USE, &calling("import p.a", "p.a.K()")),
    ];
    assert_silent("package", &package);
}
