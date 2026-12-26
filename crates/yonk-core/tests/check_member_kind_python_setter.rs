//! An assignment `k.x = 2` that one side adds in Python while the other removes
//! the `@x.setter` of the property `x` and keeps the getter (bead
//! yonk-1lp83.402). Git merges these clean.
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// A file's path and its text in base, on the side that removes the setter,
/// and on the side that uses it.
type File = (&'static str, [String; 3]);

const GETTER: &str = "class K:
    @property
    def x(self):
        return 1
";
const SETTER: &str = "
    @x.setter
    def x(self, v):
        pass
";
const BEFORE: &str = "from a import K\n\nz = 1\n";
const STORE: &str = "from a import K\n\nz = 1\nk = K()\nk.x = 2\n";
const STORED: &str = "{X} removed the setter of `K.x`, but {Y} added an assignment to `k.x`";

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

/// Exactly one finding, in `path`; `message` has `{X}` for the side that
/// changed the member and `{Y}` for the other.
fn assert_finds(name: &str, files: &[File], path: &str, message: &str) {
    for (side, found) in findings(name, files) {
        let (x, y) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.to_string()),
            // Any kind but `BothEdited` makes `yonk check` exit 2.
            kind: FindingKind::MissingField,
            symbol: "x".to_string(),
            side: Some(side),
            message: message.replace("{X}", x).replace("{Y}", y),
        };
        // Both sides editing one definition is a review note, not a break.
        let breaks: Vec<_> = found
            .into_iter()
            .filter(|f| f.kind != FindingKind::BothEdited)
            .collect();
        assert_eq!(breaks, [want], "{name}, changed by {side:?}");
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

/// The class with its setter.
fn with_setter() -> String {
    format!("{GETTER}{SETTER}")
}

/// One side goes from `old` to `new` in `a.py`; the other rewrites `b.py`.
fn change(old: &str, new: &str, user: &str) -> Vec<File> {
    vec![file("a.py", old, new, old), file("b.py", BEFORE, BEFORE, user)]
}

/// One side removes the setter; the other adds `body` to `b.py`.
fn with_body(body: &str) -> Vec<File> {
    change(&with_setter(), GETTER, &format!("{BEFORE}{body}"))
}

/// [`STORE`] against the removed setter, and a file `c.py` that no side
/// changes.
fn with_other(other: &str) -> Vec<File> {
    let mut files = change(&with_setter(), GETTER, STORE);
    files.push(file("c.py", other, other, other));
    files
}

#[test]
fn reports_the_smallest_case() {
    assert_finds("setter", &change(&with_setter(), GETTER, STORE), "b.py", STORED);
}

#[test]
fn reports_other_stores_and_receivers() {
    for (name, body) in [
        ("in a function", "\n\ndef f():\n    k = K()\n    k.x = 2\n"),
        ("annotated parameter", "\n\ndef f(k: K):\n    k.x = 2\n"),
        ("+=", "k = K()\nk.x += 1\n"),
        ("annotated store", "k = K()\nk.x: int = 2\n"),
        ("unpacking", "k = K()\nk.x, y = 1, 2\n"),
        ("for", "k = K()\nfor k.x in [1]:\n    pass\n"),
        ("try without except", "k = K()\ntry:\n    k.x = 2\nfinally:\n    pass\n"),
    ] {
        assert_finds(name, &with_body(body), "b.py", STORED);
    }
    let twice = format!("{STORED} (2 such uses)");
    assert_finds("twice", &with_body("k = K()\nk.x = 2\nk.x = 3\n"), "b.py", &twice);
    let direct = STORED.replace("`k.x`", "`K().x`");
    assert_finds("new instance", &with_body("K().x = 2\n"), "b.py", &direct);
    let object = |t: &str| t.replace("class K:", "class K(object):");
    let files = change(&object(&with_setter()), &object(GETTER), STORE);
    assert_finds("object", &files, "b.py", STORED);
}

#[test]
fn reports_self_in_a_method_of_the_class() {
    let rest = "\n    def a(self):\n        return 1\n\n    def b(self):\n        return 2\n";
    let old = format!("{GETTER}{SETTER}{rest}");
    let used = format!("{old}\n    def c(self):\n        self.x = 2\n");
    let files = [file("a.py", &old, &format!("{GETTER}{rest}"), &used)];
    let message = STORED.replace("`k.x`", "`self.x`");
    assert_finds("self", &files, "a.py", &message);
}

#[test]
fn ignores_a_class_that_may_take_the_store() {
    let (old, new) = (with_setter(), GETTER);
    for head in [
        "from b0 import Base\n\n\nclass K(Base):",
        "class K(metaclass=M):",
        "@wrap\nclass K:",
        "from dataclasses import dataclass\n\n\n@dataclass\nclass K:",
    ] {
        let head = |t: &str| t.replace("class K:", head);
        assert_silent(&head("class K:"), &change(&head(&old), &head(new), STORE));
    }
    let setattr = "class K:\n    def __setattr__(self, name, value):\n        pass\n\n";
    let with = |t: &str| t.replace("class K:\n", setattr);
    assert_silent("__setattr__", &change(&with(&old), &with(new), STORE));
}

#[test]
fn ignores_a_receiver_that_is_unsure() {
    for (name, body) in [
        ("parameter", "\n\ndef f(k):\n    k.x = 2\n"),
        ("another call", "k = make()\nk.x = 2\n"),
        ("bound twice", "k = K()\nk = make()\nk.x = 2\n"),
        ("bound twice in a function", "\n\ndef f():\n    k = K()\n    k = make()\n    k.x = 2\n"),
        ("one of two", "k = K()\nk.x = 2\nmake().x = 2\n"),
    ] {
        assert_silent(name, &with_body(body));
    }
}

#[test]
fn ignores_a_property_built_by_a_call() {
    let methods = "class K:\n    def get(self):\n        return 1\n\n    def set(self, v):\n        pass\n\n";
    let both = format!("{methods}    x = property(get, set)\n");
    let getter = format!("{methods}    x = property(get)\n");
    assert_silent("unchanged", &change(&both, &both, STORE));
    assert_silent("without set", &change(&both, &getter, STORE));
    assert_silent("switched to it", &change(&with_setter(), &both, STORE));
}

#[test]
fn ignores_a_store_that_is_expected_to_fail() {
    for (name, body) in [
        ("try", "k = K()\ntry:\n    k.x = 2\nexcept AttributeError:\n    pass\n"),
        ("raises", "k = K()\nwith pytest.raises(AttributeError):\n    k.x = 2\n"),
        ("suppress", "k = K()\nwith suppress(AttributeError):\n    k.x = 2\n"),
    ] {
        assert_silent(name, &with_body(body));
    }
}

#[test]
fn ignores_a_use_that_was_already_broken() {
    let old = with_setter();
    let a = || file("a.py", &old, GETTER, &old);
    assert_silent("in base", &[a(), file("b.py", STORE, STORE, STORE)]);
    assert_silent("on both sides", &[a(), file("b.py", BEFORE, STORE, STORE)]);
    let raising = old.replace("pass", "raise AttributeError('x')");
    assert_silent("the setter raises", &change(&raising, GETTER, STORE));
    let logging = old.replace("pass", "print(v)\n        raise AttributeError('x')");
    assert_silent("it logs and raises", &change(&logging, GETTER, STORE));
}

#[test]
fn ignores_a_change_on_one_side_only() {
    let old = with_setter();
    let a = |changed: &str, used: &str| file("a.py", &old, changed, used);
    let b = |changed: &str, used: &str| file("b.py", BEFORE, changed, used);
    for (name, files) in [
        ("both by one side", [a(GETTER, &old), b(STORE, BEFORE)]),
        ("only the setter", [a(GETTER, &old), b(BEFORE, BEFORE)]),
        ("only the store", [a(&old, &old), b(BEFORE, STORE)]),
        ("removed by both", [a(GETTER, GETTER), b(BEFORE, STORE)]),
    ] {
        assert_silent(name, &files);
    }
}

#[test]
fn ignores_a_property_that_is_unclear() {
    let old = with_setter();
    let cached = GETTER.replace("@property", "@cached_property");
    let cached = format!("from functools import cached_property\n\n\n{cached}");
    let head = "from functools import cached_property\n\n\n";
    let deleter = "\n    @x.deleter\n    def x(self):\n        pass\n";
    let mangled = |t: &str| t.replace("def x", "def __x").replace("@x.", "@__x.");
    for (name, old, new) in [
        ("cached_property", format!("{head}{old}"), cached),
        ("a method", old.clone(), GETTER.replace("    @property\n", "")),
        ("a deleter", format!("{old}{deleter}"), format!("{GETTER}{deleter}")),
        ("another setter", old.clone(), old.replace("def x(self, v)", "def y(self, v)")),
    ] {
        assert_silent(name, &change(&old, &new, STORE));
    }
    let store = STORE.replace("k.x", "k.__x");
    assert_silent("mangled", &change(&mangled(&old), &mangled(GETTER), &store));
}

#[test]
fn ignores_a_property_that_something_may_replace() {
    let import = "from a import K\n\n";
    for (name, other) in [
        ("stored on the class", "K.x = 1\n"),
        ("deleted", "del K.x\n"),
        ("setattr", "setattr(K, 'x', 1)\n"),
        ("patch", "patch.object(K, 'x', 1)\n"),
        ("type.__setattr__", "type.__setattr__(K, 'x', 1)\n"),
        ("subclass", "\nclass L(K):\n    x = 1\n"),
    ] {
        assert_silent(name, &with_other(&format!("{import}{other}")));
    }
    assert_silent("class replaced", &with_other("import a\n\na.K = make\n"));
    let harmless = with_other("from a import K\n\nprint(K().x)\n");
    assert_finds("only read", &harmless, "b.py", STORED);
}

#[test]
fn ignores_what_stores_nothing() {
    for body in ["del k.x\n", "k.x: int\n", "y = k.x\n", "k.x[0] = 1\n", "k.x.y = 1\n"] {
        assert_silent(body, &with_body(&format!("k = K()\n{body}")));
    }
}

/// The other side's edit of the setter conflicts with its removal; whoever
/// resolves that by keeping the setter breaks nothing.
#[test]
fn ignores_a_setter_that_survives_the_merge() {
    let old = with_setter();
    let edited = old.replace("pass", "self.y = v");
    for (ours, theirs) in [(GETTER, edited.as_str()), (edited.as_str(), GETTER)] {
        let (b_ours, b_theirs) = if ours == GETTER { (BEFORE, STORE) } else { (STORE, BEFORE) };
        let found = check_merge(&[
            FileVersions { path: "a.py", base: &old, ours, theirs, merged: &edited },
            FileVersions { path: "b.py", base: BEFORE, ours: b_ours, theirs: b_theirs, merged: STORE },
        ]);
        let breaks: Vec<_> = found.iter().filter(|f| f.kind != FindingKind::BothEdited).collect();
        assert!(breaks.is_empty(), "{found:?}");
    }
}
