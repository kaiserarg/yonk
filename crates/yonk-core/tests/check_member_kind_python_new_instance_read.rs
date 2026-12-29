//! A Python property that one side turns into a method while the other side
//! adds a read of it directly on a new instance, `K().size + 1` or
//! `a.K().size + 1` (bead yonk-1lp83.300). Git merges these clean.
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// A file's path and its text in base, on the side that changes the member,
/// and on the side that uses it.
type File = (&'static str, [String; 3]);

const PROPERTY: &str = "class K:\n    @property\n    def size(self):\n        return 1\n";
const NO_USE: &str = "U = 0\n";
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

/// What a finding says of the read it names: its text, its line, and how many
/// more there are.
type Read = (&'static str, usize, &'static str);

/// Exactly one finding, in `path`, for a new read written as `read` on `line`.
fn assert_finds(name: &str, files: &[File], path: &str, (read, line, times): Read) {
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
            message: format!(
                "{x} made `K.size` a method, but {y} added a read of `{read}` (line {line}) \
                 without calling it{times}"
            ),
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

/// `text` with the property `size` as a method.
fn method(text: &str) -> String {
    let new = text
        .replace("    @property\n    def size(", "    def size(")
        .replace("    @cached_property\n    def size(", "    def size(");
    assert_ne!(text, new);
    new
}

/// One side makes `size` of `class` a method; the other writes `user`.
fn with_user(class: &str, user: &str) -> Vec<File> {
    vec![
        file("a.py", class, &method(class), class),
        file("u.py", NO_USE, NO_USE, user),
    ]
}

/// One side makes `size` a method; the other turns `before` into `after`.
fn with_edit(before: &str, after: &str) -> Vec<File> {
    vec![
        file("a.py", PROPERTY, &method(PROPERTY), PROPERTY),
        file("u.py", before, before, after),
    ]
}

/// A file with `import` and a function with the statement `body`, on line 5.
fn stating(import: &str, body: &str) -> String {
    format!("{import}\n\n\ndef f():\n    {body}\n")
}

/// A file with `import` and a function that adds to the `size` of `new`.
fn adding(import: &str, new: &str) -> String {
    stating(import, &format!("return {new}.size + 1"))
}

/// `template` with `{I}` as the import and `{K}` as the new instance.
fn fill(template: &str, (import, new): (&str, &str)) -> String {
    template.replace("{I}", import).replace("{K}", new)
}

/// Silent for both receivers, with [`PROPERTY`] and the user file `template`.
fn assert_user_silent(name: &str, template: &str) {
    for way in BOTH {
        assert_silent(name, &with_user(PROPERTY, &fill(template, way)));
    }
}

/// Silent for both receivers when `size` is in `class`, though the same read
/// on [`PROPERTY`] is reported.
fn assert_class_silent(name: &str, class: &str) {
    for (import, new) in BOTH {
        assert_silent(name, &with_user(class, &adding(import, new)));
    }
}

#[test]
fn reports_the_smallest_case() {
    let user = "from a import K\n\n\ndef f():\n    return K().size + 1\n";
    let files = with_user(PROPERTY, user);
    assert_finds("py-property-to-method", &files, "u.py", ("K().size", 5, ""));
    let user = "import a\n\n\ndef f():\n    return a.K().size + 1\n";
    let files = with_user(PROPERTY, user);
    assert_finds("through the module", &files, "u.py", ("a.K().size", 5, ""));
}

#[test]
fn reports_other_names_places_and_arguments() {
    let from = "from a import K";
    let cases: [(&str, String, Read); 7] = [
        (
            "alias",
            adding("import a as m", "m.K()"),
            ("m.K().size", 5, ""),
        ),
        (
            "class alias",
            adding("from a import K as J", "J()"),
            ("J().size", 5, ""),
        ),
        (
            "top level",
            "import a\n\nx = a.K().size + 1\n".to_string(),
            ("a.K().size", 3, ""),
        ),
        (
            "top level, by name",
            "from a import K\n\nx = K().size + 1\n".to_string(),
            ("K().size", 3, ""),
        ),
        ("arguments", adding(from, "K(1, 2)"), ("K(..).size", 5, "")),
        (
            "lines",
            adding("import a", "a.K(\n        f(1),\n        2,\n    )"),
            ("a.K(..).size", 5, ""),
        ),
        (
            "two uses",
            stating(from, "return K().size + K().size"),
            ("K().size", 5, " (2 such uses)"),
        ),
    ];
    for (name, user, read) in cases {
        assert_finds(name, &with_user(PROPERTY, &user), "u.py", read);
    }
    let cached = PROPERTY.replace("@property", "@cached_property");
    for (name, class) in [
        ("object", PROPERTY.replace("K:", "K(object):")),
        (
            "cached",
            format!("from functools import cached_property\n\n\n{cached}"),
        ),
    ] {
        let files = with_user(&class, &adding(from, "K()"));
        assert_finds(name, &files, "u.py", ("K().size", 5, ""));
    }
}

#[test]
fn reports_a_read_in_the_file_of_the_class() {
    let base = format!("{PROPERTY}\n\ndef pad():\n    return 0\n\n\ndef f():\n    return 0\n");
    let used = base.replace("def f():\n    return 0", "def f():\n    return K().size + 1");
    let files = [file("a.py", &base, &method(&base), &used)];
    // On line 12 of the user's side, and on line 11 once `@property` is gone.
    assert_finds("same file", &files, "a.py", ("K().size", 11, ""));
}

#[test]
fn reports_each_operator_that_a_method_lacks() {
    for body in [
        "return 1 + {K}.size",
        "return 1 - {K}.size * 2",
        "return -{K}.size",
        "return ~{K}.size",
        "return {K}.size % 2",
        "return ({K}.size) + 1",
        "return (({K}.size)) + 1",
        "return {K}.size < 1",
        "return 1 >= {K}.size",
        "return 1 in {K}.size",
        "return 1 not in {K}.size",
        "return {K}.size[0]",
        "return {K}.size[1:]",
        "{K}.size[0] = 1",
        "return 1 | {K}.size",
        "x += {K}.size",
        "return g({K}.size + 1)",
        "return not {K}.size > 1",
        "{K}.size + 1",
    ] {
        for (import, new) in BOTH {
            let read = match new {
                "K()" => "K().size",
                _ => "a.K().size",
            };
            let user = stating(import, &body.replace("{K}", new));
            let files = with_user(PROPERTY, &user);
            assert_finds(body, &files, "u.py", (read, 5, ""));
        }
    }
}

#[test]
fn silent_for_a_method_used_as_a_value() {
    for body in [
        "return {K}.size",
        "n = {K}.size",
        "g({K}.size)",
        "g(n={K}.size)",
        "return [{K}.size]",
        "return f\"{{K}.size}\"",
        "return not {K}.size",
        "return {K}.size and 1",
        "return 1 or {K}.size",
        "return 1 if {K}.size else 2",
        "return {K}.size == 1",
        "return {K}.size != 1",
        "return {K}.size is None",
        "return {K}.size is not None",
        "return {K}.size in xs",
        "return {K}.size not in xs",
        "return 0 == {K}.size < 3",
        "return 0 < 1 < {K}.size",
        "return \"%s\" % {K}.size",
        "return \"%s\" % ({K}.size)",
        "s %= {K}.size",
        "return d[{K}.size]",
        "return d[{K}.size:]",
        "{K}.size",
        "return {K}.size() + 1",
    ] {
        assert_user_silent(body, &stating("{I}", body));
    }
}

#[test]
fn silent_for_a_class_that_may_make_something_else() {
    let with = |def: &str| format!("{PROPERTY}\n    def {def}:\n        return make(cls)\n");
    let cases = [
        ("base", PROPERTY.replace("K:", "K(Base):")),
        ("metaclass", PROPERTY.replace("K:", "K(metaclass=M):")),
        ("dataclass", format!("@dataclass\n{PROPERTY}")),
        ("decorator", format!("@wrap\n{PROPERTY}")),
        ("other decorator", PROPERTY.replace("@property", "@wrap\n    @property")),
        ("__getattr__", with("__getattr__(cls, name)")),
        ("__new__", with("__new__(cls)")),
    ];
    for (name, class) in cases {
        assert_class_silent(name, &class);
    }
}

/// The user's side adds a base, a decorator or `__getattr__`, so only some
/// versions have it.
#[test]
fn silent_when_one_version_has_a_base_or_a_decorator() {
    let padded = format!(
        "X = 1\n\n\nclass K:\n    A = 1\n    B = 2\n\n{}",
        &PROPERTY[9..]
    );
    let hook = "class K:\n    def __getattr__(self, name):\n        return 1\n\n";
    for (name, used) in [
        ("base", padded.replace("K:", "K(Base):")),
        (
            "decorator",
            padded.replace("class K:", "@dataclass\nclass K:"),
        ),
        ("__getattr__", padded.replace("class K:\n", hook)),
    ] {
        for (import, new) in BOTH {
            let user = adding(import, new);
            let files = |used: &str| {
                [
                    file("a.py", &padded, &method(&padded), used),
                    file("u.py", NO_USE, NO_USE, &user),
                ]
            };
            assert_silent(name, &files(&used));
            // Nothing else about the class is in doubt.
            let read = if new == "K()" { "K().size" } else { "a.K().size" };
            assert_finds(name, &files(&padded), "u.py", (read, 5, ""));
        }
    }
}

#[test]
fn silent_when_the_property_may_be_callable() {
    let annotated = PROPERTY.replace("(self):", "(self) -> Callable:");
    let imported = format!("from typing import Callable\n\n\n{annotated}");
    assert_class_silent("annotation", &imported);
    for value in ["lambda: 1", "make()", "self.x"] {
        let class = PROPERTY.replace("return 1", &format!("return {value}"));
        assert_class_silent(value, &class);
    }
}

#[test]
fn silent_when_a_name_may_mean_something_else() {
    for (name, user) in [
        ("K again", "from a import K\n\nK = wrap(K)\n\n\ndef f():\n    return K().size + 1\n"),
        ("a again", "import a\n\na = other()\n\n\ndef f():\n    return a.K().size + 1\n"),
        ("parameter K", "from a import K\n\n\ndef f(K):\n    return K().size + 1\n"),
        ("parameter a", "import a\n\n\ndef f(a):\n    return a.K().size + 1\n"),
        ("star", "from a import *\n\n\ndef f():\n    return K().size + 1\n"),
        ("star too", "import a\nfrom q import *\n\n\ndef f():\n    return a.K().size + 1\n"),
        ("other module", "from q import K\n\n\ndef f():\n    return K().size + 1\n"),
        ("store", "import a\n\na.K = Fake\n\n\ndef f():\n    return a.K().size + 1\n"),
        ("member store", "import a\n\na.K.size = 1\n\n\ndef f():\n    return a.K().size + 1\n"),
        ("other class", "import a\n\n\ndef f():\n    return a.L().size + 1\n"),
        ("result", "import a\n\n\ndef f():\n    return a.K().other().size + 1\n"),
        ("the class", "import a\n\n\ndef f():\n    return a.K.size + 1\n"),
    ] {
        assert_silent(name, &with_user(PROPERTY, user));
    }
    let sub = "from a import K\n\n\nclass S(K):\n    size = 1\n";
    for (import, new) in BOTH {
        let mut files = with_user(PROPERTY, &adding(import, new));
        files.push(file("c.py", sub, sub, sub));
        assert_silent("subclass", &files);
    }
}

#[test]
fn silent_when_the_read_is_expected_to_fail() {
    for (name, user) in [
        (
            "raises",
            "import pytest\n{I}\n\n\ndef test_f():\n    with pytest.raises(TypeError):\n        {K}.size + 1\n",
        ),
        (
            "try",
            "{I}\n\n\ndef f():\n    try:\n        return {K}.size + 1\n    except TypeError:\n        return 0\n",
        ),
        (
            "assertRaises",
            "{I}\n\n\ndef test_f(self):\n    self.assertRaises(TypeError, lambda: {K}.size + 1)\n",
        ),
        (
            "xfail",
            "import pytest\n{I}\n\n\n@pytest.mark.xfail\ndef test_f():\n    {K}.size + 1\n",
        ),
        (
            "tested",
            "{I}\n\n\ndef f():\n    return 0 if callable({K}.size) else {K}.size + 1\n",
        ),
        (
            "tested at the top level",
            "{I}\n\nx = callable({K}.size) or {K}.size + 1\n",
        ),
        (
            "annotation",
            "{I}\n\n\ndef f(x: {K}.size + 1):\n    return 0\n",
        ),
    ] {
        assert_user_silent(name, user);
    }
}

#[test]
fn silent_when_the_merge_does_not_break_it() {
    let changed = method(PROPERTY);
    for (import, new) in BOTH {
        let user = adding(import, new);
        let a = |base: &str, x: &str, y: &str| file("a.py", base, x, y);
        let u = |base: &str, x: &str, y: &str| file("u.py", base, x, y);
        for (name, files) in [
            (
                "one side",
                [a(PROPERTY, &changed, PROPERTY), u(NO_USE, &user, NO_USE)],
            ),
            (
                "read in base",
                [
                    a(PROPERTY, &changed, PROPERTY),
                    u(&user, &user, &format!("{user}\n\nX = 1\n")),
                ],
            ),
            (
                "read on both sides",
                [a(PROPERTY, &changed, PROPERTY), u(NO_USE, &user, &user)],
            ),
            (
                "method in base",
                [a(&changed, &changed, &changed), u(NO_USE, NO_USE, &user)],
            ),
            (
                "method on both sides",
                [a(PROPERTY, &changed, &changed), u(NO_USE, NO_USE, &user)],
            ),
        ] {
            assert_silent(name, &files);
        }
        let moved = [
            a(PROPERTY, &changed, PROPERTY),
            u(&user, &user, NO_USE),
            file("c.py", "", "", &user),
        ];
        assert_silent("moved", &moved);
    }
    let from = "from a import K";
    let held = stating(from, "k = K()\n    return k.size + 1");
    assert_silent("rewritten", &with_edit(&held, &adding(from, "K()")));
}

/// Reads in one function on the same receiver, of which only some break.
#[test]
fn an_old_read_is_not_taken_for_a_new_one() {
    let from = "from a import K";
    let old = stating(from, "x = K().size + 1");
    let with = |more: &str| format!("{old}{more}");
    for (name, more) in [
        ("value", "    n = K().size\n"),
        ("two values", "    n = K().size\n    g(K().size)\n"),
        (
            "guarded",
            "    try:\n        K().size + 2\n    except TypeError:\n        pass\n",
        ),
        ("annotation", "    n: K().size = 1\n"),
        ("operand in an annotation", "    n: K().size + 1 = 1\n"),
    ] {
        assert_silent(name, &with_edit(&old, &with(more)));
    }
    // A value that was there, and is now an operand.
    let value = stating(from, "x = K().size");
    assert_silent("same read", &with_edit(&value, &old));

    let both = with("    y = K().size + 2\n");
    let files = with_edit(&old, &both);
    assert_finds("second", &files, "u.py", ("K().size", 6, ""));
    let first = stating(from, "y = K().size + 2\n    x = K().size + 1");
    let files = with_edit(&old, &first);
    assert_finds("before the old one", &files, "u.py", ("K().size", 5, ""));
    let files = with_edit(&old, &with("    n = K().size\n    y = K().size + 2\n"));
    assert_finds("after a value", &files, "u.py", ("K().size", 7, ""));
    let files = with_edit(&value, &format!("{value}    y = K().size + 2\n"));
    assert_finds("beside an old value", &files, "u.py", ("K().size", 6, ""));
}

/// An old read on another call stays an old one when the other side adds the
/// import, or edits that read too, beside a new read that breaks.
#[test]
fn an_unrelated_old_read_does_not_hide_a_new_one() {
    let guard = "try:\n        return foo(x).size\n    except TypeError:\n        return 0";
    let news: [(&str, &str, &'static str); 3] = [
        ("from a import K", "k: K", "k.size"),
        ("from a import K", "", "K().size"),
        ("import a", "", "a.K().size"),
    ];
    for (old, edited) in [
        ("return foo(x).size", "return foo(x).size"),
        ("return foo(x).size + 1", "return foo(x).size + 1"),
        ("return foo(x).size", "return foo(x).size + 1"),
        ("return foo(x).size + 1", "return foo(x).size"),
        ("return foo(x).size + 1", guard),
        (guard, "return foo(x).size + 1"),
    ] {
        for (import, parameter, new) in news {
            for imported in [false, true] {
                let top = format!("{import}\n\n\n");
                let g = |body: &str| format!("def g(x):\n    {body}\n");
                let base = format!("{}{}", if imported { &top } else { "" }, g(old));
                let used = format!(
                    "{top}{}\n\ndef f({parameter}):\n    return {new} + 1\n",
                    g(edited)
                );
                let name = format!("{old} -> {edited}, {new}, imported: {imported}");
                let files = with_edit(&base, &used);
                if new == "k.size" {
                    // This message has no line.
                    for (side, found) in findings(&name, &files) {
                        let [found] = found.as_slice() else {
                            panic!("{name}, changed by {side:?}: {found:?}");
                        };
                        assert_eq!(found.path.as_deref(), Some("u.py"), "{name}");
                        assert_eq!(found.side, Some(side), "{name}");
                        let says = "added a read of `k.size` without calling it";
                        assert!(found.message.contains(says), "{name}: {}", found.message);
                    }
                } else {
                    let line = used.lines().count();
                    assert_finds(&name, &files, "u.py", (new, line, ""));
                }
            }
        }
        // Without a new read there is nothing to report.
        let used = format!("from a import K\n\n\ndef g(x):\n    {edited}\n");
        let base = format!("def g(x):\n    {old}\n");
        assert_silent(edited, &with_edit(&base, &used));
    }
}

/// The old read had an unsure receiver, but is still not the new one.
#[test]
fn names_the_new_read_when_a_star_import_goes_away() {
    let body = "def f():\n    return K().size + 1\n";
    let old = format!("from a import K\nfrom q import *\n\n\n{body}");
    let new = format!("from a import K\n\n\n{body}\n\ndef g():\n    return K().size + 2\n");
    let files = with_edit(&old, &new);
    assert_finds("star", &files, "u.py", ("K().size", 9, ""));
}

/// What the module docs list as missed, but for the values above.
#[test]
fn silent_for_the_documented_misses() {
    for (import, new) in BOTH {
        let user = adding(import, &format!("({new})"));
        assert_silent("parentheses", &with_user(PROPERTY, &user));
    }
    let held = stating("import a", "k = a.K()\n    return k.size + 1");
    assert_silent("held", &with_user(PROPERTY, &held));
    let package = [
        file("p/a.py", PROPERTY, &method(PROPERTY), PROPERTY),
        file("u.py", NO_USE, NO_USE, &adding("import p.a", "p.a.K()")),
    ];
    assert_silent("package", &package);
}
