//! Bead yonk-1lp83.375: one side renames or removes a name of the Python module
//! `a`, the other adds `monkeypatch.setattr(a, "load", ..)`, `patch("a.K.run")`
//! or `patch.dict("a.CFG", ..)`. Git merges both cleanly and the mock raises.
//! Every case checks git's own merged text, with the removing side on either
//! side. `check_patch_python.rs` has the rules that all forms share.

use std::fs;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::parse::parse_entities;
use yonk_core::Language;

const LOAD: &str = "def load():\n    return 1\n";
const K: &str = "class K:\n    def run(self):\n        return 1\n";
const CFG: &str = "CFG = {\"x\": 1}\n";
const Z: &str = "Z = 0\n";
const IMPORT: &str = "from unittest.mock import patch\n";

const OBJECT: &str = "\
import a


def test_f(monkeypatch):
    monkeypatch.setattr(a, \"load\", lambda: 2)
";
const METHOD: &str = "\
from unittest.mock import patch


def f():
    with patch(\"a.K.run\"):
        return 1
";
const DICT: &str = "\
from unittest.mock import patch


@patch.dict(\"a.CFG\", {\"x\": 2})
def f():
    return 1
";

/// `git merge-file -p`, which must merge cleanly.
fn git_merge(base: &str, ours: &str, theirs: &str) -> String {
    if base == ours || ours == theirs {
        return theirs.to_string();
    }
    if base == theirs {
        return ours.to_string();
    }
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "yonk-patch-python-object-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&dir).unwrap();
    for (name, text) in [("base", base), ("ours", ours), ("theirs", theirs)] {
        fs::write(dir.join(name), text).unwrap();
    }
    let output = Command::new("git")
        .current_dir(&dir)
        .args(["merge-file", "-p", "ours", "base", "theirs"])
        .output()
        .unwrap();
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!(output.status.code(), Some(0), "git conflicts:\n{base}");
    String::from_utf8(output.stdout).unwrap()
}

/// One file: base, the side that removes the name, the side that mocks it.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    removing: String,
    mocking: String,
}

fn file(path: &'static str, base: &str, removing: &str, mocking: &str) -> File {
    File {
        path,
        base: base.to_string(),
        removing: removing.to_string(),
        mocking: mocking.to_string(),
    }
}

/// `text` with one replacement.
fn with(text: &str, from: &str, to: &str) -> String {
    assert!(text.contains(from), "{from}");
    text.replacen(from, to, 1)
}

fn check_files(files: &[File], side: MergeSide) -> Vec<Finding> {
    let sides: Vec<[&str; 2]> = files
        .iter()
        .map(|f| match side {
            MergeSide::Ours => [f.removing.as_str(), &f.mocking],
            MergeSide::Theirs => [f.mocking.as_str(), &f.removing],
        })
        .collect();
    let merged: Vec<String> = files
        .iter()
        .zip(&sides)
        .map(|(f, [ours, theirs])| git_merge(&f.base, ours, theirs))
        .collect();
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(&sides)
        .zip(&merged)
        .map(|((f, [ours, theirs]), merged)| FileVersions {
            path: f.path,
            base: &f.base,
            ours,
            theirs,
            merged,
        })
        .collect();
    for v in versions.iter().filter(|v| v.path.ends_with(".py")) {
        for text in [v.base, v.ours, v.theirs, v.merged] {
            assert!(parse_entities(Language::Python, text).is_ok(), "{text}");
        }
    }
    check_merge(&versions)
}

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

fn assert_silent(what: &str, files: &[File]) {
    for side in SIDES {
        let found = check_files(files, side);
        assert!(found.is_empty(), "{what} ({side:?}): {found:?}");
    }
}

/// Exactly one finding, in `u.py`, with this message after the two sides.
fn assert_finding(what: &str, files: &[File], symbol: &str, of: &str, mock: &str) {
    for side in SIDES {
        let found = check_files(files, side);
        assert_eq!(found.len(), 1, "{what} ({side:?}): {found:?}");
        let f = &found[0];
        // Any kind but `BothEdited` makes `yonk check` exit 2.
        assert_eq!(f.kind, FindingKind::BrokenReference, "{what}");
        assert_eq!(f.symbol, symbol, "{what}");
        assert_eq!(f.side, Some(side), "{what}");
        assert_eq!(f.path.as_deref(), Some("u.py"), "{what}");
        let (remover, adder) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let message = format!(
            "{remover} renamed or removed `{symbol}` of {of}, but {adder} added `{mock}` that \
             the merge kept"
        );
        assert_eq!(f.message, message, "{what}");
    }
}

fn assert_object(what: &str, files: &[File]) {
    let mock = "monkeypatch.setattr(a, \"load\")";
    assert_finding(what, files, "load", "module `a`", mock);
}

fn assert_method(what: &str, files: &[File], mock: &str) {
    assert_finding(what, files, "run", "class `K` in module `a`", mock);
}

fn assert_dict(what: &str, files: &[File], mock: &str) {
    assert_finding(what, files, "CFG", "module `a`", mock);
}

/// `a.py` goes from `base` to `removing`, `u.py` becomes `test`.
fn case(base: &str, removing: &str, test: &str) -> Vec<File> {
    vec![file("a.py", base, removing, base), file("u.py", Z, Z, test)]
}

/// `load` is renamed.
fn object(test: &str) -> Vec<File> {
    case(LOAD, &with(LOAD, "load", "fetch"), test)
}

/// `run` is renamed in the class `k`.
fn method_of(k: &str) -> Vec<File> {
    case(k, &with(k, "def run(", "def go("), METHOD)
}

fn method(test: &str) -> Vec<File> {
    case(K, &with(K, "run", "go"), test)
}

/// `CFG` is renamed.
fn dict(test: &str) -> Vec<File> {
    case(CFG, &with(CFG, "CFG", "CONF"), test)
}

/// `files` and one that no side changed.
fn beside(mut files: Vec<File>, text: &str) -> Vec<File> {
    files.push(file("c.py", text, text, text));
    files
}

/// The three cases of the bead.
fn all() -> [(&'static str, Vec<File>); 3] {
    [
        ("object", object(OBJECT)),
        ("method", method(METHOD)),
        ("dict", dict(DICT)),
    ]
}

#[test]
fn the_cases_of_the_bead_are_reported() {
    assert_object("py-monkeypatch-obj", &object(OBJECT));
    assert_method("py-patch-method", &method(METHOD), "patch(\"a.K.run\")");
    assert_dict("py-patch-dict", &dict(DICT), "patch.dict(\"a.CFG\")");
}

#[test]
fn other_mocks_of_a_module_object_are_reported() {
    for (what, from, to) in [
        ("two imports", "import a\n", "import a, os\n"),
        ("read", "    monkey", "    a.z()\n    monkey"),
        ("stored", "    monkey", "    a.z = 1\n    monkey"),
        ("attribute", "    monkey", "    z.a = 1\n    monkey"),
        ("keyword", "    monkey", "    z(a=1)\n    monkey"),
        ("from import", "import a\n", "import a\nfrom a import z\n"),
        ("twice", "    monkey", "    monkeypatch.setattr(a, \"load\", 3)\n    monkey"),
        ("string too", "    monkey", "    monkeypatch.setattr(\"os.x\", 3)\n    monkey"),
        ("single quotes", "\"load\"", "'load'"),
    ] {
        assert_object(what, &object(&with(OBJECT, from, to)));
    }
    let removed = format!("{LOAD}\n\ndef save():\n    return 2\n");
    let left = "def save():\n    return 2\n";
    assert_object("removed", &case(&removed, left, OBJECT));
    // Two forms of one target are one finding.
    let both = with(OBJECT, "2)\n", "2)\n    monkeypatch.setattr(\"a.load\", 3)\n");
    assert_object("both forms", &object(&both));
}

#[test]
fn other_mocks_of_a_member_are_reported() {
    let patch = "patch(\"a.K.run\")";
    for (what, add) in [
        ("decorator", "@patch(\"a.K.run\", autospec=True)\ndef test_f(m):\n    pass\n"),
        ("start", "patch(\"a.K.run\").start()\n"),
        ("with", "with patch(\"a.K.run\", return_value=1) as m:\n    pass\n"),
    ] {
        assert_method(what, &method(&format!("{IMPORT}\n\n{add}")), patch);
    }
    for (what, k) in [
        ("empty brackets", with(K, "K:", "K():")),
        ("decorated method", with(K, "    def run", "    @z\n    def run")),
        ("async", with(K, "def run", "async def run")),
        ("called", format!("{K}\n\nk = K()\n")),
        ("read", format!("{K}\n\nk = K.z\n")),
        ("types", format!("{K}\n\ndef f(k: K, j: list[K]) -> K | None:\n    pass\n")),
        ("other class", format!("{K}\n\nclass J:\n    def run(self):\n        pass\n")),
    ] {
        assert_method(what, &method_of(&k), patch);
    }
    let constant = "class K:\n    run = 1\n    x = 2\n";
    let removed = "class K:\n    x = 2\n";
    assert_method("attribute", &case(constant, removed, METHOD), patch);
}

#[test]
fn other_mocks_of_a_dict_are_reported() {
    for (what, add, mock) in [
        ("with", "with patch.dict(\"a.CFG\", x=2):\n    pass\n", "patch.dict(\"a.CFG\")"),
        ("clear", "with patch.dict(\"a.CFG\", {}, True):\n    pass\n", "patch.dict(\"a.CFG\")"),
        ("target is a key", "with patch.dict(\"a.CFG\", target=1):\n    pass\n", "patch.dict(\"a.CFG\")"),
        ("start", "patch.dict(\"a.CFG\").start()\n", "patch.dict(\"a.CFG\")"),
        ("started later", "p = patch.dict(\"a.CFG\")\np.start()\n", "patch.dict(\"a.CFG\")"),
        ("path only", "with patch(\"a.CFG\", {}):\n    pass\n", "patch(\"a.CFG\")"),
    ] {
        assert_dict(what, &dict(&format!("{IMPORT}\n\n{add}")), mock);
    }
    for (import, call) in [
        ("from unittest import mock", "mock.patch.dict"),
        ("import unittest.mock", "unittest.mock.patch.dict"),
    ] {
        let text = with(&with(DICT, "patch.dict", call), IMPORT, &format!("{import}\n"));
        assert_dict(import, &dict(&text), &format!("{call}(\"a.CFG\")"));
    }
    for base in ["CFG = load()\n", "CFG: dict = {}\n", "# x = 1\nCFG = {}\n", "CFG = Dict(z)\n"] {
        let files = case(base, &with(base, "CFG", "CONF"), DICT);
        assert_dict(base, &files, "patch.dict(\"a.CFG\")");
    }
}

#[test]
fn a_call_that_may_create_the_name_is_silent() {
    for arguments in [
        "a, \"load\", 2, raising=False",
        "a, \"load\", 2, False",
        "a, \"load\", value=2",
        "a, \"load\", *z",
        "a, \"load\", 2, **z",
        "a, f\"load\", 2",
        "a, \"lo\" \"ad\", 2",
        "a, \"\\x6coad\", 2",
        "a.b, \"load\", 2",
        "z(), \"load\", 2",
        "2, a, \"load\"",
        "a, \"load\"",
    ] {
        let text = with(OBJECT, "a, \"load\", lambda: 2", arguments);
        assert_silent(arguments, &object(&text));
    }
    for arguments in [
        "\"a.K.run\", create=True",
        "\"a.K.run\", 1, None, True",
        "\"a.K.run\", **z",
        "f\"a.K.run\"",
    ] {
        let text = with(METHOD, "\"a.K.run\"", arguments);
        assert_silent(arguments, &method(&text));
    }
    for arguments in [
        "in_dict=\"a.CFG\"",
        "\"a.CFG\", **z",
        "*z, \"a.CFG\"",
        "\"a.CFG\", {}, True, 1",
        "f\"a.CFG\"",
        "z, \"a.CFG\"",
    ] {
        let text = with(DICT, "\"a.CFG\", {\"x\": 2}", arguments);
        assert_silent(arguments, &dict(&text));
    }
}

#[test]
fn an_object_that_may_be_something_else_is_silent() {
    for (what, from, to) in [
        ("no import", "import a\n", ""),
        ("imported twice", "import a\n", "import a\nimport a\n"),
        ("from import", "import a\n", "from z import a\n"),
        ("import as", "import a\n", "import z as a\n"),
        ("both", "import a\n", "import a\nfrom z import a\n"),
        ("submodule", "import a\n", "import a\nimport a.b\n"),
        ("star", "import a\n", "import a\nfrom z import *\n"),
        ("in a try", "import a\n", "try:\n    import a\nexcept ImportError:\n    pass\n"),
        ("in the test", "    monkey", "    import a\n    monkey"),
        ("assigned", "import a\n", "import a\n\na = z\n"),
        ("deleted", "import a\n", "import a\n\ndel a\n"),
        ("local", "    monkey", "    a = z\n    monkey"),
        ("walrus", "    monkey", "    z(a := 1)\n    monkey"),
        ("loop", "    monkey", "    for a in z:\n        pass\n    monkey"),
        ("parameter", "(monkeypatch)", "(monkeypatch, a)"),
        ("typed parameter", "(monkeypatch)", "(monkeypatch, a: int)"),
        ("a function", "import a\n", "import a\n\n\ndef a():\n    pass\n"),
        ("passed on", "    monkey", "    z(a)\n    monkey"),
        ("replaced", "    monkey", "    monkeypatch.setattr(\"u.a\", 1)\n    monkey"),
        ("globals", "    monkey", "    globals()[\"a\"] = 1\n    monkey"),
        ("alias", "import a\n", "import a as z\n"),
    ] {
        assert_silent(what, &object(&with(OBJECT, from, to)));
    }
    let no_fixture = with(OBJECT, "(monkeypatch)", "()");
    assert_silent("no fixture", &object(&no_fixture));
}

#[test]
fn a_class_that_may_have_the_member_is_silent() {
    let other = "    def other(self):\n        return 1\n";
    let k = format!("{K}\n{other}");
    for (what, k) in [
        ("base", with(&k, "K:", "K(J):")),
        ("metaclass", with(&k, "K:", "K(metaclass=J):")),
        ("decorator", format!("@z\n{k}")),
        ("type parameter", with(&k, "K:", "K[T]:")),
        ("__getattr__", with(&k, "other", "__getattr__")),
        ("__slots__", format!("{k}\n    __slots__ = ()\n")),
        ("bound in an if", format!("{k}\n    if z:\n        run = 1\n")),
        ("bound in a loop", format!("{k}\n    for run in z:\n        pass\n")),
        ("bound in a tuple", format!("{k}\n    run, x = z\n")),
        ("imported", format!("{k}\n    from z import run\n")),
        ("set below", format!("{k}\n\nK.run = z\n")),
        ("set on cls", with(&k, "other(self):\n        return 1", "other(cls):\n        cls.run = 1")),
        (
            "set on type(self)",
            format!("{k}\n    def __init__(self):\n        type(self).run = 1\n\n\nK()\n"),
        ),
        ("set on type(K())", format!("{k}\n\ntype(K()).run = 1\n")),
        ("set on type(z)", format!("{k}\n\nz = K()\ntype(z).run = 1\n")),
        ("set on (type(z))", format!("{k}\n\nz = K()\n(type(z)).run = 1\n")),
        ("set with others", format!("{k}\n\nz = K()\ntype(z).run, z.b = 1, 2\n")),
        ("set in a chain", format!("{k}\n\nz = K()\ntype(z).run = z.b = 2\n")),
        ("set with a type", format!("{k}\n\nz = K()\ntype(z).run: int = 2\n")),
        ("set by a call", format!("{k}\n\nz = K()\ntype(z).run = z.b(1)\n")),
        ("set by __setattr__", format!("{k}\n\nz = K()\ntype.__setattr__(type(z), n, 1)\n")),
        ("replaced", format!("{k}\n\nK = z(K)\n")),
        ("passed on", format!("{k}\n\nz(K)\n")),
        ("other class", format!("{k}\n\nif z:\n    class K:\n        pass\n")),
        ("setattr", format!("{k}\n\nsetattr(z, n, 1)\n")),
        ("star", format!("from z import *\n\n\n{k}")),
        ("quoted", format!("__all__ = [\"K\"]\n\n\n{k}")),
    ] {
        assert_silent(what, &method_of(&k));
    }
    let annotated = "class K:\n    run: int\n    x = 1\n";
    let gone = "class K:\n    x = 1\n";
    assert_silent("only annotated", &case(annotated, gone, METHOD));
    let deleted = format!("{k}\n    del run\n");
    let gone = format!("class K:\n{other}");
    assert_silent("deleted in base", &case(&deleted, &gone, METHOD));
    // Every class has it.
    let base = with(&k, "run", "mro");
    let test = with(METHOD, "run", "mro");
    assert_silent("mro", &case(&base, &with(&base, "mro", "go"), &test));
    // The class itself was renamed, or the member is of a class in the class.
    let set = "def test_f(monkeypatch):\n    monkeypatch.setattr(\"a.K.run\", 1)\n";
    assert_silent("monkeypatch by path", &method(set));
    assert_silent("class renamed", &case(&k, &with(&k, "K", "J"), METHOD));
    let nested = "class K:\n    class J:\n        def run(self):\n            return 1\n";
    let test = with(METHOD, "a.K.run", "a.K.J.run");
    assert_silent("nested", &case(nested, &with(nested, "run", "go"), &test));
    let mut package = method(METHOD);
    package.push(file("a/K.py", Z, Z, Z));
    assert_silent("a module of that name", &package);
}

#[test]
fn a_constant_that_is_no_dict_is_silent() {
    for base in [
        "CFG = 1\n",
        "CFG = None\n",
        "CFG = \"x\"\n",
        "CFG = b\"x\"\n",
        "CFG = [1]\n",
        "CFG = lambda: 1\n",
        "# a = {}\nCFG = 1\n",
        "CFG: dict\n",
        "def CFG():\n    return 1\n",
        "globals()[n] = 1\nCFG = {}\n",
    ] {
        let files = case(base, &with(base, "CFG", "CONF"), DICT);
        assert_silent(base, &files);
    }
    let base = "class K:\n    CFG = {}\n    x = 1\n";
    let test = with(DICT, "a.CFG", "a.K.CFG");
    assert_silent("class", &case(base, &with(base, "CFG", "CONF"), &test));
}

#[test]
fn a_name_that_something_may_set_is_silent() {
    for text in [
        "import a\n\na.load = 1\na.CFG = 1\na.K.run = 1\n",
        "import a\n\nsetattr(a, n, 1)\nz(a.load, a.CFG, a.K)\n",
        "p = patch.object(z, n, create=True)\nz(a.load, a.CFG, a.K)\n",
        "import sys\n\nsys.modules[\"a\"] = z\n",
    ] {
        for (what, files) in all() {
            assert_silent(&format!("{what}: {text}"), &beside(files, text));
        }
    }
    for text in [
        "import a\n\na.K = z\n",
        "import a\n\nsetattr(a.K, n, 1)\n",
        "p = patch(\"a.K\")\n",
        "p = patch.object(a, \"K\")\n",
        "from a import K as J\n\nJ.run = z\n",
        "from a import K\n\nz = K()\ntype(z).run = 1\n",
        "from a import z\n\ntype(z).run = 1\n",
        "def f(z):\n    type(z).run = z.b\n",
        "import a\n\ntype(a.z).K = 1\n",
        "def f(z, n):\n    type.__setattr__(type(z), n, z.run)\n",
    ] {
        assert_silent(text, &beside(method(METHOD), text));
    }
    let around = with(METHOD, "patch(\"a.K.run\")", "patch(\"a.K\"), patch(\"a.K.run\")");
    assert_silent("the class is mocked", &method(&around));
}

#[test]
fn a_mock_that_may_fail_on_purpose_is_silent() {
    let raises = "with pytest.raises(Exception):\n        ";
    let object_raises = with(OBJECT, "monkeypatch.setattr", &format!("{raises}monkeypatch.setattr"));
    assert_silent("object", &object(&object_raises));
    let text = with(METHOD, "with patch", "with pytest.raises(Exception), patch");
    assert_silent("method", &method(&text));
    let text = with(DICT, "@patch", "@pytest.mark.xfail\n@patch");
    assert_silent("dict", &dict(&text));
    let replaced = with(DICT, "\n\n\n@", "\n\npatch.dict = z\n\n\n@");
    assert_silent("another patch.dict", &dict(&replaced));
}

#[test]
fn what_the_merge_did_not_break_is_silent() {
    for (what, files) in all() {
        let [a, u] = files.as_slice() else {
            unreachable!("two files each");
        };
        let test = u.mocking.as_str();
        let old = file("u.py", test, test, &format!("{test}\n\nY = 1\n"));
        assert_silent(&format!("{what}: in base"), &[a.clone(), old]);
        let one = file("u.py", Z, test, Z);
        assert_silent(&format!("{what}: one side"), &[a.clone(), one]);
        let mut both = files.clone();
        both.push(file("c.py", Z, test, Z));
        assert_silent(&format!("{what}: broken before"), &both);
        let same = file("a.py", &a.base, &a.base, &a.base);
        assert_silent(&format!("{what}: nothing lost"), &[same, u.clone()]);
        let mut gone = files.clone();
        gone[0].mocking = gone[0].removing.clone();
        assert_silent(&format!("{what}: both removed it"), &gone);
    }
    // The mock was there and broken, in the other form.
    let string = with(OBJECT, "a, \"load\"", "\"a.load\"");
    let files = object(OBJECT);
    let rewritten = [files[0].clone(), file("u.py", &string, &string, OBJECT)];
    assert_silent("string form rewritten", &rewritten);
    let rewritten = [files[0].clone(), file("u.py", OBJECT, OBJECT, &string)];
    assert_silent("object form rewritten", &rewritten);
}
