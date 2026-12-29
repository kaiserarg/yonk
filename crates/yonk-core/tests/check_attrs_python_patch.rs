//! Bead yonk-1lp83.205: one side renames or removes a Python class attribute,
//! the other adds `patch.object(K, "run")` or `monkeypatch.setattr(K, "run", ..)`.
//! Git merges both cleanly and the mock raises `AttributeError`. Every case
//! checks git's own merged text, with the removing side on either side.

use std::fs;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::parse::parse_entities;
use yonk_core::Language;

const K: &str = "\
class K:
    def run(self):
        return 1
";
/// A class with room for edits on both sides.
const WIDE: &str = "\
class K:
    a = 1

    def run(self):
        return 1

    def stop(self):
        return 2
";
const RUN: &str = "    def run(self):\n        return 1\n";
const IMPORT: &str = "from a import K\n";
const PATCH: &str = "from unittest.mock import patch\nfrom a import K\n";
const WITH: &str = "\nwith patch.object(K, \"run\"):\n    pass\n";
const MONKEY: &str =
    "from a import K\n\n\ndef test_x(monkeypatch):\n    monkeypatch.setattr(K, \"run\", z)\n";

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
        "yonk-attrs-python-patch-{}-{}",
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

/// One file: base, the side that removes the attribute, the reading side.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    removing: String,
    reading: String,
}

fn file(path: &'static str, base: &str, removing: &str, reading: &str) -> File {
    File {
        path,
        base: base.to_string(),
        removing: removing.to_string(),
        reading: reading.to_string(),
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
            MergeSide::Ours => [f.removing.as_str(), &f.reading],
            MergeSide::Theirs => [f.reading.as_str(), &f.removing],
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
    for v in &versions {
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

/// `a.py` with the text `k`, where one side renames `run`.
fn home(k: &str) -> File {
    file("a.py", k, &with(k, "def run(", "def go("), k)
}

/// The renamed method, and `b.py`, which the other side makes `text`.
fn mocking(text: &str) -> Vec<File> {
    vec![home(K), file("b.py", IMPORT, IMPORT, text)]
}

/// The same with `patch` imported and `add` below.
fn patching(add: &str) -> Vec<File> {
    mocking(&format!("{PATCH}{add}"))
}

/// The bead's case with another text for `a.py`.
fn class(k: &str) -> Vec<File> {
    vec![home(k), patching(WITH).remove(1)]
}

/// The bead's case with a file that no side changed since base.
fn beside(path: &'static str, text: &str) -> Vec<File> {
    let mut files = patching(WITH);
    files.push(file(path, text, text, text));
    files
}

/// Exactly one finding, in `path`, that names both changes.
fn assert_finding(what: &str, files: &[File], path: &str, mock: &str) {
    for side in SIDES {
        let found = check_files(files, side);
        assert_eq!(found.len(), 1, "{what} ({side:?}): {found:?}");
        let f = &found[0];
        // Any kind but `BothEdited` makes `yonk check` exit 2.
        assert_eq!(f.kind, FindingKind::BrokenReference, "{what}");
        assert_eq!(f.symbol, "run", "{what}");
        assert_eq!(f.side, Some(side), "{what}");
        assert_eq!(f.path.as_deref(), Some(path), "{what}");
        let (remover, adder) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let message = format!(
            "{remover} removed `run` of class `K` (a.py), but {adder} added {mock} that the \
             merge kept"
        );
        assert_eq!(f.message, message, "{what}");
    }
}

#[test]
fn the_case_of_the_bead_is_reported() {
    let files = patching(WITH);
    let mock = "`patch.object(K, \"run\")` at the top level";
    assert_finding("py-getattr-mock-object", &files, "b.py", mock);
}

#[test]
fn other_mocks_that_raise_are_reported() {
    let object = "`patch.object(K, \"run\")`";
    for (what, add, place) in [
        ("decorator", "\n\n@patch.object(K, \"run\")\ndef test_x(m):\n    pass\n", "in `test_x`"),
        ("decorated class", "\n\n@patch.object(K, \"run\")\nclass T:\n    def test_x(self, m):\n        pass\n", "in `T`"),
        ("decorated method", "\n\nclass T:\n    @patch.object(K, 'run', autospec=True)\n    def test_x(self, m):\n        pass\n", "in `T.test_x`"),
        ("start", "\n\ndef test_x():\n    patch.object(K, \"run\").start()\n", "in `test_x`"),
        ("as", "\n\ndef test_x():\n    with patch.object(K, \"run\", return_value=1) as m:\n        z(m)\n", "in `test_x`"),
        ("new value", "\n\ndef test_x():\n    with patch.object(K, \"run\", z):\n        pass\n", "in `test_x`"),
        ("two items", "\n\ndef test_x():\n    with open(z) as f, patch.object(K, \"run\") as m:\n        pass\n", "in `test_x`"),
        ("items in parentheses", "\n\ndef test_x():\n    with (\n        patch.object(z, \"go\"),\n        patch.object(K, \"run\") as m,\n    ):\n        pass\n", "in `test_x`"),
        ("try without except", "\n\ndef test_x():\n    try:\n        with patch.object(K, \"run\"):\n            pass\n    finally:\n        z()\n", "in `test_x`"),
        ("other mark", "\n\n@pytest.mark.slow\ndef test_x():\n    with patch.object(K, \"run\"):\n        pass\n", "in `test_x`"),
    ] {
        assert_finding(what, &patching(add), "b.py", &format!("{object} {place}"));
    }
    for import in ["from unittest import mock", "import mock"] {
        let text = format!("{import}\nfrom a import K\n\nwith mock.patch.object(K, \"run\"):\n    pass\n");
        let mock = "`mock.patch.object(K, \"run\")` at the top level";
        assert_finding(import, &mocking(&text), "b.py", mock);
    }
    let backport = with(PATCH, "unittest.mock", "mock");
    let mock = format!("{object} at the top level");
    assert_finding("mock package", &mocking(&format!("{backport}{WITH}")), "b.py", &mock);
    let set = "`monkeypatch.setattr(K, \"run\")` in `test_x`";
    assert_finding("monkeypatch", &mocking(MONKEY), "b.py", set);
    let keyword = with(MONKEY, "z)", "value=z)");
    assert_finding("monkeypatch, value=", &mocking(&keyword), "b.py", set);
}

#[test]
fn other_class_attributes_are_reported() {
    let mock = "`patch.object(K, \"run\")` at the top level";
    let reader = patching(WITH).remove(1);
    let removed = file("a.py", WIDE, &with(WIDE, &format!("{RUN}\n"), ""), WIDE);
    assert_finding("removed", &[removed, reader.clone()], "b.py", mock);
    let value = "class K:\n    a = 1\n    run = 1\n";
    let gone = file("a.py", value, &with(value, "    run = 1\n", ""), value);
    assert_finding("value", &[gone, reader], "b.py", mock);
    let data = format!("@dataclass\n{WIDE}");
    assert_finding("method of a dataclass", &class(&data), "b.py", mock);
    // Both edits in the file of the class.
    let base = format!("from unittest.mock import patch\n\n\n{WIDE}");
    let mut same = home(&base);
    same.reading = format!("{base}\n{WITH}");
    assert_finding("same file", &[same], "a.py", mock);
}

#[test]
fn a_mock_that_may_create_the_attribute_is_silent() {
    for call in [
        "patch.object(K, \"run\", create=True)",
        "patch.object(K, \"run\", z, None, True)",
        "patch.object(K, \"run\", **kw)",
        "patch.object(K, \"run\", *z)",
        // No plain string.
        "patch.object(K, \"r\" + \"un\")",
        "patch.object(K, run)",
        "patch.object(K, f\"{run}\")",
        "patch.object(K, z(\"run\"))",
    ] {
        assert_silent(call, &patching(&format!("\nrun = \"run\"\nwith {call}:\n    pass\n")));
    }
    for arguments in [
        "K, \"run\", z, raising=False",
        "K, \"run\", z, False",
        "K, \"run\", value=z, raising=False",
        "K, \"run\", z, **kw",
        "K, n, \"run\"",
        "K, f\"{n}\", \"run\"",
        "\"a.K.run\", z",
    ] {
        let text = with(MONKEY, "K, \"run\", z", arguments);
        assert_silent(arguments, &mocking(&text));
    }
}

#[test]
fn a_class_the_module_doubts_is_silent() {
    let extra = |method: &str| format!("{WIDE}\n{method}");
    for (what, k) in [
        ("unknown base", format!("from z import Z\n\n\n{}", with(K, "class K:", "class K(Z):"))),
        ("__getattr__", extra("    def __getattr__(self, n):\n        return 1\n")),
        ("metaclass", with(K, "class K:", "class K(metaclass=Z):")),
        ("decorator", format!("@z\n{K}")),
        ("hasattr", extra("    def h(self):\n        return hasattr(self, \"run\")\n")),
        ("setattr", extra("    def s(self, n):\n        setattr(self, n, 1)\n")),
    ] {
        assert_silent(what, &class(&k));
    }
    let reader = patching(WITH).remove(1);
    let own = "class K:\n    def __init__(self):\n        self.a = 1\n        self.run = 2\n";
    let gone = with(own, "        self.run = 2\n", "");
    assert_silent("instance only", &[file("a.py", own, &gone, own), reader.clone()]);
    let data = "@dataclass\nclass K:\n    a: int\n    run: int\n";
    let gone = with(data, "    run: int\n", "");
    assert_silent("field", &[file("a.py", data, &gone, data), reader.clone()]);
    let base = format!("class B:\n    a = 1\n\n\n{}", with(WIDE, "class K:", "class K(B):"));
    let moved = with(&with(&base, &format!("{RUN}\n"), ""), "    a = 1\n", &format!("    a = 1\n\n{RUN}"));
    assert_silent("moved to a base", &[file("a.py", &base, &moved, &base), reader.clone()]);
    let became = with(WIDE, RUN, "    def __init__(self):\n        self.run = 1\n");
    assert_silent("became an instance's", &[file("a.py", WIDE, &became, WIDE), reader]);
    let mro = with(K, "def run(", "def mro(");
    let renamed = with(K, "def run(", "def go(");
    let text = format!("{PATCH}{}", with(WITH, "run", "mro"));
    assert_silent("mro", &[file("a.py", &mro, &renamed, &mro), file("b.py", IMPORT, IMPORT, &text)]);
    let private = with(K, "def run(", "def __run(");
    let text = format!("{PATCH}{}", with(WITH, "run", "__run"));
    assert_silent("private", &[file("a.py", &private, &renamed, &private), file("b.py", IMPORT, IMPORT, &text)]);
}

#[test]
fn a_name_that_may_mean_something_else_is_silent() {
    for (what, text) in [
        ("another patch", format!("{}{WITH}", with(PATCH, "unittest.mock", "z"))),
        ("no import", format!("{IMPORT}{WITH}")),
        ("alias", format!("{}{WITH}", with(PATCH, "import patch", "import z as patch"))),
        ("import below", format!("{IMPORT}\n\ndef f():\n    from unittest.mock import patch\n    with patch.object(K, \"run\"):\n        pass\n")),
        ("patch bound again", format!("{PATCH}patch = z\n{WITH}")),
        ("another mock", format!("from z import mock\n{IMPORT}{}", with(WITH, "patch", "mock.patch"))),
        ("mock bound again", format!("from unittest import mock\n{IMPORT}mock = z\n{}", with(WITH, "patch", "mock.patch"))),
        ("mock as a parameter", format!("from unittest import mock\n{IMPORT}\n\ndef f(mock):\n    with mock.patch.object(K, \"run\"):\n        pass\n")),
        ("replaces K", format!("{PATCH}\npatch(\"b.K\").start()\n{WITH}")),
        ("replaces K in its module", format!("{PATCH}import b\n\nwith patch.object(b, \"K\", z):\n    with patch.object(K, \"run\"):\n        pass\n")),
        ("K bound again", format!("{PATCH}K = z\n{WITH}")),
        ("K as a parameter", format!("{PATCH}\n\ndef f(K):\n    with patch.object(K, \"run\"):\n        pass\n")),
        ("K from elsewhere", format!("{}{WITH}", with(PATCH, "from a", "from z"))),
        ("star", format!("{PATCH}from z import *\n{WITH}")),
        ("no fixture", format!("{IMPORT}{}", "\nmonkeypatch.setattr(K, \"run\", z)\n")),
        ("own fixture", format!("{MONKEY}\n\n@pytest.fixture\ndef monkeypatch():\n    return z\n")),
        ("monkeypatch bound again", with(MONKEY, "    monkey", "    monkeypatch = z\n    monkey")),
    ] {
        assert_silent(what, &mocking(&text));
    }
    for (what, text) in [
        ("store", "def s(o):\n    o.run = 1\n"),
        ("setattr", "from a import K\n\nsetattr(K, n, 1)\n"),
        ("hasattr", "def s(o):\n    return hasattr(o, \"run\")\n"),
        ("patch", "def s():\n    patch(\"a.K.run\", 1, create=True)\n"),
        ("alias", "from a import K as L\n"),
        ("sys.modules", "from a import K\n\nsys.modules[\"a\"] = z\n"),
    ] {
        assert_silent(what, &beside("c.py", text));
    }
}

#[test]
fn a_mock_that_may_not_raise_is_silent() {
    let body = "    with patch.object(K, \"run\"):\n        pass\n";
    let deeper = body.replace("    ", "        ").replace("                ", "            ");
    for (what, add) in [
        ("raises", format!("def test_x():\n    with pytest.raises(AttributeError):\n{deeper}")),
        ("raises in one with", "def test_x():\n    with pytest.raises(Exception), patch.object(K, \"run\"):\n        pass\n".into()),
        ("suppress", format!("def test_x():\n    with suppress(Exception):\n{deeper}")),
        ("try", format!("def test_x():\n    try:\n{deeper}    except Exception:\n        pass\n")),
        ("xfail", format!("@pytest.mark.xfail\ndef test_x():\n{body}")),
        ("skipif", format!("@pytest.mark.skipif(z, reason=\"\")\ndef test_x():\n{body}")),
        ("skipped class", format!("@unittest.skip(\"\")\nclass T:\n    def test_x(self):\n{deeper}")),
        ("expectedFailure", format!("@unittest.expectedFailure\ndef test_x():\n{body}")),
        ("skip in the body", format!("def test_x():\n    pytest.skip()\n{body}")),
        ("pytestmark", format!("pytestmark = pytest.mark.skip\n\n\ndef test_x():\n{body}")),
        ("skip beside the patch", "@pytest.mark.skip\n@patch.object(K, \"run\")\ndef test_x(m):\n    pass\n".into()),
        ("never started", "p = patch.object(K, \"run\")\n".into()),
        ("stop", "patch.object(K, \"run\").stop()\n".into()),
        ("passed on", "z(patch.object(K, \"run\"))\n".into()),
        ("lambda", "f = lambda: patch.object(K, \"run\").start()\n".into()),
        ("class without tests", "@patch.object(K, \"run\")\nclass T:\n    def helper(self):\n        pass\n".into()),
        ("hasattr", format!("def test_x():\n    if hasattr(K, \"run\"):\n{deeper}")),
    ] {
        assert_silent(what, &patching(&format!("\n\n{add}")));
    }
}

#[test]
fn what_the_merge_did_not_break_is_silent() {
    let text = format!("{PATCH}{WITH}");
    let k = home(K);
    let one_side = [k.clone(), file("b.py", IMPORT, &text, IMPORT)];
    assert_silent("one side", &one_side);
    let old = [k.clone(), file("b.py", &text, &text, &format!("{text}\nz()\n"))];
    assert_silent("already mocked", &old);
    // The removing side has the same mock elsewhere, under the class's name or
    // as a string.
    for other in [text.clone(), format!("{PATCH}\npatch(\"a.K.run\").start()\n")] {
        let mut files = patching(WITH);
        files.push(file("c.py", &other, &other, IMPORT));
        assert_silent("moved", &files);
    }
    // The other side only rewrote a mock that the removal breaks anyway.
    let named = with(MONKEY, "K, \"run\"", "\"a.K.run\"");
    assert_silent("by path", &[k.clone(), file("b.py", &named, &named, MONKEY)]);
    let alias = with(&text, "import K", "import K as L").replace("(K", "(L");
    assert_silent("same place", &[k.clone(), file("b.py", &alias, &alias, &text)]);
    let without = with(WIDE, &format!("{RUN}\n"), "");
    let edited = with(&without, "a = 1", "a = 3");
    let reader = patching(WITH).remove(1);
    assert_silent("never there", &[file("a.py", &without, &edited, &without), reader.clone()]);
    let changed = with(K, "return 1", "return 3");
    assert_silent("still there", &[file("a.py", K, &changed, K), reader]);
    assert_silent("another attribute", &patching(&with(WITH, "run", "go")));
}
