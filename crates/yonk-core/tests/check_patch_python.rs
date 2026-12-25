//! Bead yonk-1lp83.222: one side renames or removes a top-level name of the
//! Python module `a`, the other adds `patch("a.load")` or
//! `monkeypatch.setattr("a.load", ..)`. Git merges both cleanly and the mock
//! raises `AttributeError`. Every case checks git's own merged text, with the
//! removing side on either side.

use std::fs;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::parse::parse_entities;
use yonk_core::Language;

const A: &str = "def load():\n    return 1\n";
const RENAMED: &str = "def fetch():\n    return 1\n";
const IMPORT: &str = "from unittest.mock import patch\n";
const WITH: &str = "\nwith patch(\"a.load\"):\n    pass\n";
const MONKEY: &str =
    "\n\ndef test_x(monkeypatch):\n    monkeypatch.setattr(\"a.load\", lambda: 2)\n";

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
        "yonk-patch-python-{}-{}",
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

fn check_files(files: &[File], side: MergeSide, repo: Option<&dyn RepoFiles>) -> Vec<Finding> {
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
    match repo {
        Some(repo) => check_merge_in(&versions, repo),
        None => check_merge(&versions),
    }
}

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

fn assert_silent_in(what: &str, files: &[File], repo: Option<&dyn RepoFiles>) {
    for side in SIDES {
        let found = check_files(files, side, repo);
        assert!(found.is_empty(), "{what} ({side:?}): {found:?}");
    }
}

fn assert_silent(what: &str, files: &[File]) {
    assert_silent_in(what, files, None);
}

/// Exactly one finding, in the file `path`, that names both changes. `mock` is
/// the call without its other arguments, such as `patch("a.load")`.
fn assert_finding_in(
    what: &str,
    files: &[File],
    path: &str,
    mock: &str,
    repo: Option<&dyn RepoFiles>,
) {
    let target = mock.split('"').nth(1).unwrap();
    let (module, name) = target.rsplit_once('.').unwrap();
    for side in SIDES {
        let found = check_files(files, side, repo);
        assert_eq!(found.len(), 1, "{what} ({side:?}): {found:?}");
        let f = &found[0];
        // Any kind but `BothEdited` makes `yonk check` exit 2.
        assert_eq!(f.kind, FindingKind::BrokenReference, "{what}");
        assert_eq!(f.symbol, name, "{what}");
        assert_eq!(f.side, Some(side), "{what}");
        assert_eq!(f.path.as_deref(), Some(path), "{what}");
        let (remover, adder) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let message = format!(
            "{remover} renamed or removed `{name}` of module `{module}`, but {adder} added \
             `{mock}` that the merge kept"
        );
        assert_eq!(f.message, message, "{what}");
    }
}

fn assert_finding(what: &str, files: &[File], mock: &str) {
    assert_finding_in(what, files, "b.py", mock, None);
}

/// `a.py`, where one side renames `load`.
fn home() -> File {
    file("a.py", A, RENAMED, A)
}

/// The renamed function, and `b.py`, which the other side makes `text`.
fn mocking(text: &str) -> Vec<File> {
    vec![home(), file("b.py", IMPORT, IMPORT, text)]
}

/// The same with `patch` imported and `add` below.
fn patching(add: &str) -> Vec<File> {
    mocking(&format!("{IMPORT}{add}"))
}

/// The bead's case with other texts for `a.py`.
fn module(base: &str, removing: &str) -> Vec<File> {
    let mut files = patching(WITH);
    files[0] = file("a.py", base, removing, base);
    files
}

/// The bead's case with a file that no side changed since base.
fn beside(path: &'static str, text: &str) -> Vec<File> {
    let mut files = patching(WITH);
    files.push(file(path, text, text, text));
    files
}

/// The case with `a.py` at `home`, the test at `test` and the path `target`.
fn at(home: &'static str, test: &'static str, target: &str) -> Vec<File> {
    let text = format!("{IMPORT}{}", with(WITH, "a.load", target));
    vec![file(home, A, RENAMED, A), file(test, IMPORT, IMPORT, &text)]
}

const PATCH: &str = "patch(\"a.load\")";

#[test]
fn the_case_of_the_bead_is_reported() {
    assert_finding("py-patch-target", &patching(WITH), PATCH);
}

#[test]
fn other_lost_names_are_reported() {
    let wide = format!("{A}\n\ndef save():\n    return 2\n");
    let removed = with(&wide, &format!("{A}\n\n"), "");
    assert_finding("removed", &module(&wide, &removed), PATCH);
    let class = "class load:\n    pass\n";
    assert_finding("class", &module(class, "class K:\n    pass\n"), PATCH);
    for constant in ["LOAD = 1\n", "LOAD: int = 1\n"] {
        let mut files = module(constant, "SIZE = 1\n");
        files[1].mocking = format!("{IMPORT}{}", with(WITH, "load\"", "LOAD\", 2"));
        assert_finding(constant, &files, "patch(\"a.LOAD\")");
    }
    let mut files = module(A, "");
    files[0].removing = "x = 1\n".into();
    assert_finding("nothing else left", &files, PATCH);
}

#[test]
fn other_mocks_that_raise_are_reported() {
    for (what, add) in [
        ("single quotes", "\nwith patch('a.load'):\n    pass\n"),
        ("decorator", "\n\n@patch(\"a.load\")\ndef test_x(m):\n    pass\n"),
        ("decorated method", "\n\nclass T:\n    @patch(\"a.load\", autospec=True)\n    def test_x(self, m):\n        pass\n"),
        ("decorated class", "\n\n@patch(\"a.load\")\nclass T:\n    def test_x(self, m):\n        pass\n"),
        ("decorated class, decorated method", "\n\n@patch(\"a.load\")\nclass T:\n    @z\n    def test_x(self, m):\n        pass\n"),
        ("start", "\n\ndef test_x():\n    patch(\"a.load\").start()\n"),
        ("started later", "\n\nclass T:\n    def setUp(self):\n        self.p = patch(\"a.load\")\n        self.p.start()\n"),
        ("started elsewhere", "\n\nclass T:\n    p = patch(\"a.load\")\n\n    def setUp(self):\n        self.q = patch(\"a.load\", z)\n        self.q.start()\n"),
        ("local", "\n\ndef test_x():\n    p = patch(\"a.load\")\n    p.start()\n\n\ndef test_y():\n    p = patch(\"z.y\")\n"),
        ("as", "\n\ndef test_x():\n    with patch(\"a.load\", return_value=1) as m:\n        z(m)\n"),
        ("three arguments", "\nwith patch(\"a.load\", z, None):\n    pass\n"),
        ("two items", "\nwith (open(z) as f, patch(\"a.load\") as m):\n    pass\n"),
        ("finally", "\ntry:\n    patch(\"a.load\").start()\nfinally:\n    z()\n"),
        ("other mark", "\n\n@pytest.mark.slow\n@patch(\"a.load\")\ndef test_x(m):\n    pass\n"),
        ("twice", "\nwith patch(\"a.load\"):\n    pass\nwith patch(\"a.load\", z):\n    pass\n"),
        ("another function called create", "\nwith patch(\"a.load\"):\n    create(z)\n"),
    ] {
        let single = add.replace('\'', "\"");
        assert!(single.contains("patch(\"a.load\""));
        assert_finding(what, &patching(add), PATCH);
    }
    for (import, call) in [
        ("from unittest import mock", "mock.patch"),
        ("import mock", "mock.patch"),
        ("import unittest\nimport unittest.mock", "unittest.mock.patch"),
        ("from mock import patch", "patch"),
    ] {
        let text = format!("{IMPORT}{import}\n{}", with(WITH, "patch", call));
        let text = with(&text, IMPORT, "");
        assert_finding(import, &mocking(&text), &format!("{call}(\"a.load\")"));
    }
    let set = "monkeypatch.setattr(\"a.load\")";
    assert_finding("monkeypatch", &patching(MONKEY), set);
    let typed = with(MONKEY, "(monkeypatch)", "(z, monkeypatch: pytest.MonkeyPatch)");
    assert_finding("typed monkeypatch", &patching(&typed), set);
}

#[test]
fn modules_in_other_places_are_reported() {
    for (home, test, target) in [
        ("pkg/a.py", "b.py", "pkg.a.load"),
        ("pkg/a.py", "pkg/tests/b.py", "pkg.a.load"),
        ("src/a.py", "tests/b.py", "a.load"),
        ("src/pkg/a.py", "tests/b.py", "pkg.a.load"),
        ("lib/pkg/a.py", "lib/tests/b.py", "pkg.a.load"),
        ("lib/src/pkg/a.py", "lib/tests/b.py", "pkg.a.load"),
    ] {
        let mock = format!("patch(\"{target}\")");
        assert_finding_in(home, &at(home, test, target), test, &mock, None);
    }
    let mut files = at("pkg/a.py", "b.py", "pkg.a.load");
    files.push(file("pkg/__init__.py", "x = 1\n", "x = 1\n", "x = 2\n"));
    assert_finding("plain package", &files, "patch(\"pkg.a.load\")");
}

#[test]
fn two_modules_that_lost_the_name_are_two_findings() {
    let text = format!("{IMPORT}{WITH}{}", with(WITH, "a.load", "c.load"));
    let mut files = mocking(&text);
    files.push(file("c.py", A, RENAMED, A));
    for side in SIDES {
        let found = check_files(&files, side, None);
        assert_eq!(found.len(), 2, "{found:?}");
    }
}

#[test]
fn a_mock_that_may_create_the_name_is_silent() {
    for call in [
        "patch(\"a.load\", create=True)",
        "patch(\"a.load\", z, None, True)",
        "patch(\"a.load\", **kw)",
        "patch(\"a.load\", *z)",
        "patch(*z, \"a.load\")",
        "patch(target=\"a.load\")",
        // No plain string, or no path.
        "patch(f\"a.load\")",
        "patch(f\"{n}.load\")",
        "patch(f\"a.{n}\", \"a.load\")",
        "patch(b\"a.load\")",
        "patch(r\"a.load\")",
        "patch(\"\\x61.load\")",
        "patch(\"a.\" + n)",
        "patch(\"a\" + \".load\")",
        "patch(\"a\" \".load\")",
        "patch(\"a.%s\" % n)",
        "patch(\"a.{}\".format(n))",
        "patch(\".load\")",
        "patch(\"a..load\")",
        "patch(\"a.load \")",
        "patch(z(\"a.load\"))",
        "patch()",
        // An attribute of something in the module.
        "patch(\"a.K.load\")",
    ] {
        let text = format!("\nn = \"load\"\nwith {call}:\n    pass\n");
        assert_silent(call, &patching(&text));
    }
    for arguments in [
        "\"a.load\", z, raising=False",
        "\"a.load\", z, False",
        "\"a.load\", z, **kw",
        "\"a.load\"",
        "f\"a.load\", z",
        "z, \"a.load\"",
    ] {
        let text = with(MONKEY, "\"a.load\", lambda: 2", arguments);
        assert_silent(arguments, &patching(&text));
    }
}

#[test]
fn a_module_that_may_still_have_the_name_is_silent() {
    let both = |add: &str| (format!("{add}\n{A}"), format!("{add}\n{RENAMED}"));
    for (what, (base, removing)) in [
        ("__getattr__", both("def __getattr__(n):\n    return 1\n")),
        ("star", both("from z import *\n")),
        ("globals", both("globals()[n] = 1\n")),
        ("setattr", both("setattr(z, n, 1)\n")),
        ("sys.modules", both("m = sys.modules[__name__]\n")),
        ("exec", both("exec(z)\n")),
        ("now imported", (A.into(), "from z import load\n".into())),
        ("now imported as", (A.into(), "from z import y as load\n".into())),
        ("now in a tuple", (A.into(), "load, x = z\n".into())),
        ("now in a block", (A.into(), format!("if z:\n    {}", A.replace("\n    ", "\n        ")))),
        ("used", (A.into(), format!("{RENAMED}\nz(load)\n"))),
        ("only imported in base", ("from z import load\n".into(), "x = 1\n".into())),
        ("only annotated", ("load: int\n".into(), "x = 1\n".into())),
        ("deleted in base", (format!("{A}\ndel load\n"), RENAMED.into())),
        ("still there", (A.into(), with(A, "1", "2"))),
        ("module gone", (A.into(), String::new())),
    ] {
        assert_silent(what, &module(&base, &removing));
    }
    // The other side turned the definition into an import.
    let wide = format!("x = 1\n\n\n{A}");
    let mut files = module(&wide, &with(&wide, "load", "fetch"));
    files[0].mocking = files[0].removing.clone();
    assert_silent("both removed it", &files);
}

#[test]
fn a_name_that_is_always_there_is_silent() {
    for name in ["open", "print", "input", "__doc__"] {
        let base = with(A, "load", name);
        let mut files = module(&base, RENAMED);
        files[1].mocking = format!("{IMPORT}{}", with(WITH, "load", name));
        assert_silent(name, &files);
    }
}

#[test]
fn a_path_that_may_lead_elsewhere_is_silent() {
    assert_silent("same name below", &beside("tests/a.py", "x = 1\n"));
    assert_silent("package", &beside("a/__init__.py", "x = 1\n"));
    let mut gone = patching(WITH);
    gone.push(file("lib/a.py", "x = 1\n", "", "x = 1\n"));
    assert_silent("deleted", &gone);
    for (home, test, target) in [
        ("lib/a.py", "b.py", "a.load"),
        ("lib/a.py", "lib/b.py", "a.load"),
        ("lib/pkg/a.py", "tests/b.py", "pkg.a.load"),
        ("random.py", "b.py", "random.load"),
        ("email/a.py", "b.py", "email.a.load"),
        ("a/__init__.py", "b.py", "a.load"),
        ("a.pyi", "b.py", "a.load"),
        ("a.py", "b.py", "c.load"),
        ("a.py", "b.py", "c.a.load"),
    ] {
        assert_silent(&format!("{home} {target}"), &at(home, test, target));
    }
    for init in ["from .z import a\n", "from .z import *\n", "def __getattr__(n):\n    return 1\n"] {
        let mut files = at("pkg/a.py", "b.py", "pkg.a.load");
        files.push(file("pkg/__init__.py", init, init, init));
        assert_silent(init, &files);
    }
}

#[test]
fn a_name_that_something_else_may_set_is_silent() {
    for (what, text) in [
        ("store", "import a\n\na.load = z\n"),
        ("store in a tuple", "import a\n\na.load, x = z\n"),
        ("del", "import a\n\n\ndef f():\n    del a.load\n"),
        ("setattr", "import a\n\nsetattr(a, \"load\", z)\n"),
        ("__dict__", "import a\n\na.__dict__[\"load\"] = z\n"),
        ("create", "p = patch.object(a, \"load\", create=True)\n"),
        ("raising", "def f(m):\n    m.delattr(a, \"load\", raising=False)\n"),
        ("sys.modules", "import sys\n\nsys.modules[\"a\"] = z\n"),
    ] {
        assert_silent(what, &beside("c.py", text));
    }
    assert_silent("other language", &beside("a.lua", "a.load = 1\n"));
    assert_silent("other language, modules", &beside("a.lua", "sys.modules\n"));
    assert_finding("read elsewhere", &beside("c.txt2", "load\n"), PATCH);
}

#[test]
fn a_mock_that_may_not_run_or_may_fail_is_silent() {
    let body = "    with patch(\"a.load\"):\n        pass\n";
    let deeper = "        with patch(\"a.load\"):\n            pass\n";
    for (what, add) in [
        ("raises", format!("def test_x():\n    with pytest.raises(Exception):\n{deeper}")),
        ("raises in one with", "def test_x():\n    with pytest.raises(Exception), patch(\"a.load\"):\n        pass\n".into()),
        ("suppress", format!("def test_x():\n    with suppress(Exception):\n{deeper}")),
        ("try", format!("def test_x():\n    try:\n{deeper}    except Exception:\n        pass\n")),
        ("if", format!("def test_x():\n    if z:\n{deeper}")),
        ("else", format!("def test_x():\n    if z:\n        pass\n    else:\n{deeper}")),
        ("match", "match z:\n    case 1:\n        patch(\"a.load\").start()\n".into()),
        ("conditional", "x = patch(\"a.load\").start() if z else 1\n".into()),
        ("and", "z and patch(\"a.load\").start()\n".into()),
        ("lambda", "f = lambda: patch(\"a.load\").start()\n".into()),
        ("AttributeError", format!("def test_x():\n    z(AttributeError)\n{body}")),
        ("skip in the body", format!("def test_x():\n    pytest.skip()\n{body}")),
        ("skipTest in the body", format!("def test_x(self):\n    self.skipTest(z)\n{body}")),
        ("skipTest in setUp", format!("class T:\n    def setUp(self):\n        self.skipTest(z)\n\n    def test_x(self):\n{deeper}")),
        ("SkipTest", format!("def test_x():\n    raise SkipTest\n{body}")),
        ("xfail in the body", format!("def test_x():\n    pytest.xfail()\n{body}")),
        ("xfail", format!("@pytest.mark.xfail\ndef test_x():\n{body}")),
        ("skipif", format!("@pytest.mark.skipif(z, reason=\"\")\ndef test_x():\n{body}")),
        ("skipped class", format!("@unittest.skip(\"\")\nclass T:\n    def test_x(self):\n{deeper}")),
        ("expectedFailure", format!("@unittest.expectedFailure\ndef test_x():\n{body}")),
        ("skip beside the patch", "@pytest.mark.skip\n@patch(\"a.load\")\ndef test_x(m):\n    pass\n".into()),
        ("skip below the patch", "@patch(\"a.load\")\ndef test_x(m):\n    pytest.skip()\n".into()),
        ("pytestmark", format!("pytestmark = pytest.mark.skip\n\n\ndef test_x():\n{body}")),
        ("importorskip", format!("pytest.importorskip(\"z\")\n\n\ndef test_x():\n{body}")),
        ("class without tests", "@patch(\"a.load\")\nclass T:\n    def helper(self):\n        pass\n".into()),
        ("never started", "p = patch(\"a.load\")\n".into()),
        ("stop", "patch(\"a.load\").stop()\n".into()),
        ("passed on", "z(patch(\"a.load\"))\n".into()),
        ("other started", "p = patch(\"a.load\")\nq.start()\n".into()),
        ("bound again", "p = patch(\"a.load\")\np = z\np.start()\n".into()),
        ("started if", "p = patch(\"a.load\")\nif z:\n    p.start()\n".into()),
        ("started in another function", "def f():\n    p = patch(\"a.load\")\n\n\ndef g():\n    p.start()\n".into()),
        ("started as a parameter", "p = patch(\"a.load\")\n\n\ndef g(p):\n    p.start()\n".into()),
        ("start may fail", "p = patch(\"a.load\")\nwith raises(Exception):\n    p.start()\n".into()),
        ("start is no call", "p = patch(\"a.load\")\nz(p.start)\n".into()),
    ] {
        assert_silent(what, &patching(&format!("\n\n{add}")));
    }
}

#[test]
fn a_patch_that_may_be_another_one_is_silent() {
    let mock = with(WITH, "patch", "mock.patch");
    let full = with(WITH, "patch", "unittest.mock.patch");
    for (what, text) in [
        ("another patch", format!("from z import patch\n{WITH}")),
        ("no import", WITH.to_string()),
        ("alias", format!("from z import y as patch\n{WITH}")),
        ("star", format!("{IMPORT}from z import *\n{WITH}")),
        ("import below", format!("def f():\n    {IMPORT}\n    patch(\"a.load\").start()\n")),
        ("import in try", format!("try:\n    {IMPORT}except ImportError:\n    {}{WITH}", "from mock import patch\n")),
        ("bound again", format!("{IMPORT}patch = z\n{WITH}")),
        ("a function", format!("{IMPORT}\n\ndef patch(z):\n    pass\n\n{WITH}")),
        ("a parameter", format!("{IMPORT}\n\ndef f(patch):\n    patch(\"a.load\").start()\n")),
        ("a loop", format!("{IMPORT}\nfor patch in z:\n    patch(\"a.load\").start()\n")),
        ("another mock", format!("from z import mock\n{mock}")),
        ("a mock parameter", "from unittest import mock\n\n\ndef f(mock):\n    mock.patch(\"a.load\").start()\n".into()),
        ("patch of mock replaced", format!("from unittest import mock\n\nmock.patch = z\n{mock}")),
        ("only unittest", format!("import unittest\n{full}")),
        ("unittest bound", format!("import unittest.mock\nunittest = z\n{full}")),
        ("no fixture", "\nmonkeypatch.setattr(\"a.load\", z)\n".into()),
        ("own fixture", format!("{MONKEY}\n\n@pytest.fixture\ndef monkeypatch():\n    return z\n")),
        ("fixture bound again", with(MONKEY, "    monkey", "    monkeypatch = z\n    monkey")),
    ] {
        // A new file, so that no import of the base is in the way.
        let files = [home(), file("b.py", "", "", &text)];
        assert_silent(what, &files);
    }
}

#[test]
fn what_the_merge_did_not_break_is_silent() {
    let text = format!("{IMPORT}{WITH}");
    let one_side = [home(), file("b.py", IMPORT, &text, IMPORT)];
    assert_silent("one side", &one_side);
    let old = [home(), file("b.py", &text, &text, &format!("{text}\nz()\n"))];
    assert_silent("already mocked", &old);
    let mut both = patching(WITH);
    both.push(file("c.py", IMPORT, &text, IMPORT));
    assert_silent("mocked by the side that removed it", &both);
    let mut unchanged = patching(WITH);
    unchanged[0] = file("a.py", A, A, A);
    assert_silent("no change to a.py", &unchanged);
    let mut never = module(RENAMED, "def get():\n    return 1\n");
    never[1].mocking = text;
    assert_silent("never there", &never);
}

/// The files the merge did not change.
struct Repo {
    files: Vec<(&'static str, Option<&'static str>)>,
    unlisted: bool,
}

impl RepoFiles for Repo {
    fn files_named(&self, names: &[String]) -> Option<Vec<String>> {
        let named = |path: &str| names.iter().any(|n| path.rsplit('/').next() == Some(n));
        let paths = self.files.iter().map(|(path, _)| path.to_string());
        (!self.unlisted).then(|| paths.filter(|p| named(p)).collect())
    }

    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        let text = |p: &String| self.files.iter().find(|(path, _)| path == p)?.1;
        paths.iter().map(|p| text(p).map(str::to_string)).collect()
    }
}

fn repo(files: &[(&'static str, Option<&'static str>)]) -> Repo {
    Repo {
        files: files.to_vec(),
        unlisted: false,
    }
}

#[test]
fn unchanged_files_may_be_the_module() {
    let files = patching(WITH);
    // The listed tree has the file of the merge too.
    for listed in [&[][..], &[("a.py", Some(A))], &[("ba.py", None), ("z/__init__.py", None)]] {
        assert_finding_in("alone", &files, "b.py", PATCH, Some(&repo(listed)));
    }
    for path in ["tests/a.py", "a/__init__.py", "src/a.py"] {
        assert_silent_in(path, &files, Some(&repo(&[("a.py", None), (path, Some(""))])));
    }
    let unlisted = Repo {
        files: Vec::new(),
        unlisted: true,
    };
    assert_silent_in("not listed", &files, Some(&unlisted));
}

#[test]
fn unchanged_packages_may_replace_the_module() {
    let files = at("src/p/q/a.py", "b.py", "p.q.a.load");
    let mock = "patch(\"p.q.a.load\")";
    let inits = |p, q| repo(&[("src/p/__init__.py", p), ("src/p/q/__init__.py", q)]);
    let fine = inits(Some(""), Some("x = 1\n"));
    assert_finding_in("plain", &files, "b.py", mock, Some(&fine));
    for (what, repo) in [
        ("outer", inits(Some("from z import q\n"), Some(""))),
        ("inner", inits(Some(""), Some("from .z import a\n"))),
        ("star", inits(Some(""), Some("from .z import *\n"))),
        ("unreadable", inits(Some(""), None)),
    ] {
        assert_silent_in(what, &files, Some(&repo));
    }
}
