//! Bead yonk-1lp83.400: one side removes a name from the `__slots__` of a
//! Python class, the other adds a write of it: `self.b = 3` in the class, or
//! `k.b = 2` after `k = K()` or `k = a.K()`. Git merges both cleanly and the
//! write raises `AttributeError`. Every case checks git's own merged text, with
//! the removing side on either side.

use std::fs;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::parse::parse_entities;
use yonk_core::Language;

const K: &str = "\
class K:
    __slots__ = ('a', 'b')

    def __init__(self):
        self.a = 1

    def go(self):
        return 1

    def far(self):
        return 2
";
const SLOTS: &str = "('a', 'b')";
const LESS: &str = "('a',)";
const FAR: &str = "        return 2\n";
const SELF_WRITE: &str = "        self.b = 3\n        return 2\n";
const U: &str = "import a\n\n\ndef g():\n    return 1\n\n\ng()\n";
const BODY: &str = "    return 1\n";
const WRITE: &str = "    k = a.K()\n    k.b = 2\n    return 1\n";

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
        "yonk-attrs-python-slots-{}-{}",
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

/// One file: base, the side that removes the slot, the writing side.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    removing: String,
    writing: String,
}

fn file(path: &'static str, base: &str, removing: &str, writing: &str) -> File {
    File {
        path,
        base: base.to_string(),
        removing: removing.to_string(),
        writing: writing.to_string(),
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
            MergeSide::Ours => [f.removing.as_str(), &f.writing],
            MergeSide::Theirs => [f.writing.as_str(), &f.removing],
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

/// `a.py` with the text `k`, where one side removes the slot.
fn home(k: &str) -> File {
    file("a.py", k, &with(k, SLOTS, LESS), k)
}

/// `u.py` with the text `u`, whose `g` gets the body `lines` on one side.
fn user(u: &str, lines: &str) -> File {
    file("u.py", u, u, &with(u, BODY, lines))
}

/// A file no side changes.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

/// The other side writes `k.b` in `u.py`.
fn on_instance(k: &str) -> Vec<File> {
    vec![home(k), user(U, WRITE)]
}

/// The other side writes `self.b` in the class.
fn on_self(k: &str) -> Vec<File> {
    let mut f = home(k);
    f.writing = with(k, FAR, SELF_WRITE);
    vec![f]
}

/// Exactly one finding, in `path`, whose message names both changes.
fn assert_finding(what: &str, files: &[File], path: &str, write: &str) {
    for side in SIDES {
        let found = check_files(files, side);
        assert_eq!(found.len(), 1, "{what} ({side:?}): {found:?}");
        let f = &found[0];
        // Any kind but `BothEdited` makes `yonk check` exit 2.
        assert_eq!(f.kind, FindingKind::BrokenReference, "{what}");
        assert_eq!(f.symbol, "b", "{what}");
        assert_eq!(f.side, Some(side), "{what}");
        assert_eq!(f.path.as_deref(), Some(path), "{what}");
        let (remover, adder) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let message = format!(
            "{remover} removed `b` from `__slots__` of class `K` (a.py), but {adder} added a \
             write {write} that the merge kept"
        );
        assert_eq!(f.message, message, "{what}");
    }
}

fn assert_silent(what: &str, files: &[File]) {
    for side in SIDES {
        let found = check_files(files, side);
        assert!(found.is_empty(), "{what} ({side:?}): {found:?}");
    }
}

/// Both forms of the write, with the class text `k`, are silent.
fn assert_both_silent(what: &str, k: &str) {
    assert_silent(&format!("{what}: k.b"), &on_instance(k));
    assert_silent(&format!("{what}: self.b"), &on_self(k));
}

/// Both forms of the write, with `more` in the merge, are silent.
fn assert_both_silent_beside(what: &str, more: &File) {
    for (form, mut files) in [("k.b", on_instance(K)), ("self.b", on_self(K))] {
        files.push(more.clone());
        assert_silent(&format!("{what}: {form}"), &files);
    }
}

#[test]
fn the_cases_of_the_bead_are_reported() {
    let short = &K[..K.find("\n    def go").unwrap()];
    assert_finding("slots-write", &on_instance(short), "u.py", "`k.b` in `g`");
    let mut files = on_self(K);
    let calls = "import a\n\na.K()\n";
    files.push(file("u.py", calls, calls, "import a\n\na.K().far()\n"));
    assert_finding("slots-self", &files, "a.py", "`self.b` in `K.far`");
}

#[test]
fn other_certain_writes_are_reported() {
    for (what, u, lines) in [
        ("from", with(U, "import a", "from a import K"), WRITE.replace("a.K", "K")),
        ("as", with(U, "import a", "import a as m"), WRITE.replace("a.K", "m.K")),
        ("arguments", U.to_string(), WRITE.replace("K()", "K(1, a=2)")),
        ("returned", U.to_string(), WRITE.replace("return 1", "return k")),
        ("under if", U.to_string(), WRITE.replace("k.b = 2", "if z():\n        k.b = 2")),
        ("tuple", U.to_string(), WRITE.replace("k.b = 2", "k.a, k.b = 1, 2")),
        ("twice", U.to_string(), WRITE.replace("k.b = 2", "k.b = 2\n    k.b = 3")),
        ("attribute a", U.to_string(), WRITE.replace("return 1", "return z.a")),
    ] {
        let files = [home(K), user(&u, &lines)];
        assert_finding(what, &files, "u.py", "`k.b` in `g`");
    }
    let list = with(K, SLOTS, "['a', 'b']");
    let mut f = home(K);
    f.base = list.clone();
    f.removing = with(&list, "['a', 'b']", "['a']");
    f.writing = with(&list, FAR, SELF_WRITE);
    assert_finding("list", &[f], "a.py", "`self.b` in `K.far`");
    let object = with(K, "K:", "K(object):");
    assert_finding("object", &on_self(&object), "a.py", "`self.b` in `K.far`");
    assert_finding("object", &on_instance(&object), "u.py", "`k.b` in `g`");
    // The write is in the file of the class, but not in it.
    let below = format!("{K}\n\ndef g():\n    return 1\n");
    let mut f = home(&below);
    f.writing = with(&below, BODY_OF_G, &format!("def g():\n{}", WRITE.replace("a.K", "K")));
    assert_finding("same file", &[f], "a.py", "`k.b` in `g`");
    // The side that removes the slot also removes its only store.
    let stored = with(K, "        self.a = 1\n", "        self.a = 1\n        self.b = 1\n");
    let mut f = home(&stored);
    f.removing = with(&f.removing, "        self.b = 1\n", "");
    f.writing = with(&stored, FAR, SELF_WRITE);
    assert_finding("store removed", &[f], "a.py", "`self.b` in `K.far`");
}

const BODY_OF_G: &str = "def g():\n    return 1\n";

#[test]
fn a_class_that_may_take_the_write_is_silent() {
    let method = |text: &str| with(K, "    def go", &format!("    {text}\n\n    def go"));
    for (what, k) in [
        ("other base", format!("from z import B\n\n\n{}", with(K, "K:", "K(B):"))),
        ("in-file base", format!("class B:\n    pass\n\n\n{}", with(K, "K:", "K(B):"))),
        ("subclass", format!("{K}\n\nclass J(K):\n    pass\n")),
        ("metaclass", with(K, "K:", "K(metaclass=M):")),
        ("decorator", format!("@z\n{K}")),
        ("dataclass", format!("@dataclass\n{K}")),
        ("__setattr__", method("def __setattr__(self, n, v):\n        z(n, v)")),
        ("__new__", method("def __new__(cls):\n        return z()")),
        ("__getattr__", method("def __getattr__(self, n):\n        return 1")),
        ("on the class", method("@classmethod\n    def s(cls):\n        cls.b = 1")),
        ("rebound", format!("{K}\n\nK = z(K)\n")),
        ("set below", format!("{K}\n\nK.b = z()\n")),
        ("under if", format!("if z:\n    {}", K.replace("\n    ", "\n        "))),
        ("twice", format!("{K}\n\nclass K:\n    pass\n")),
        ("setattr", method("def s(self, n):\n        setattr(self, n, 1)")),
        ("AttributeError", method("def s(self):\n        z(AttributeError)")),
    ] {
        assert_both_silent(what, &k);
    }
    // `"__dict__"` in all versions, or only where the slot goes.
    for (slots, less) in [
        ("('a', 'b', '__dict__')", "('a', '__dict__')"),
        (SLOTS, "('a', '__dict__')"),
        // Slots that are no literal tuple or list of strings somewhere.
        (SLOTS, "('a')"),
        (SLOTS, "('a',) + z"),
        (SLOTS, "('a', *z)"),
        (SLOTS, "('a', z)"),
        (SLOTS, "('a',)\n    __slots__ += z"),
        (SLOTS, "z('a')"),
        ("('a', 'b') + z", "('a',) + z"),
        ("'b'", "'a'"),
    ] {
        let base = with(K, SLOTS, slots);
        let removing = with(K, SLOTS, less);
        let writing = with(&base, FAR, SELF_WRITE);
        let what = format!("{slots} -> {less}");
        assert_silent(&what, &[file("a.py", &base, &removing, &writing)]);
        assert_silent(&what, &[file("a.py", &base, &removing, &base), user(U, WRITE)]);
    }
    // The side that removes the slot does more.
    for (what, from, to) in [
        ("no __slots__", "    __slots__ = ('a',)\n\n", ""),
        ("slots under if", "    __slots__ = ('a',)\n", "    if z:\n        __slots__ = ('a',)\n"),
        ("property", "    def go", "    @property\n    def b(self):\n        return 1\n\n    @b.setter\n    def b(self, v):\n        z(v)\n\n    def go"),
        ("descriptor", LESS, "('a',)\n    b = Desc()"),
        ("helper", "        self.a = 1\n", "        self.a = 1\n        fill(self)\n"),
        ("still written", "        self.a = 1\n", "        self.a = 1\n        self.b = 1\n"),
        ("still read", "        self.a = 1\n", "        self.a = 1\n        z(self.b)\n"),
    ] {
        for (form, mut files) in [("k.b", on_instance(K)), ("self.b", on_self(K))] {
            files[0].removing = with(&files[0].removing, from, to);
            assert_silent(&format!("{what}: {form}"), &files);
        }
    }
    // That side sets the name below the class instead.
    for (form, mut files) in [("k.b", on_instance(K)), ("self.b", on_self(K))] {
        files[0].removing.push_str("\n\nK.b = property(z)\n");
        assert_silent(&format!("set below: {form}"), &files);
    }
}

#[test]
fn another_file_that_may_change_the_class_is_silent() {
    for (what, text) in [
        ("subclass", "import a\n\n\nclass J(a.K):\n    pass\n"),
        ("imported subclass", "from a import K\n\n\nclass J(K):\n    pass\n"),
        ("descriptor", "import a\n\na.K.b = property(z)\n"),
        ("replaced", "import a\n\na.K = z\n"),
        ("passed on", "import a\n\nfill(a.K)\n"),
        ("alias", "from a import K\n\nZ = K\nfill(Z)\n"),
        ("unknown object", "def s(o):\n    o.b = 1\n"),
        ("patch", "import a\n\npatch('a.K')\n"),
        ("__setattr__", "import a\n\na.K.__setattr__ = z\n"),
        ("by name", "import a\n\nz(getattr(a, 'K'))\n"),
        ("type", "import a\n\n\ndef s(o):\n    type(o).b = 1\n"),
    ] {
        assert_both_silent_beside(what, &same("other.py", text));
    }
}

#[test]
fn a_write_that_may_expect_the_error_is_silent() {
    for lines in [
        "k = a.K()\n    try:\n        k.b = 2\n    except Exception:\n        pass",
        "try:\n        k = a.K()\n        k.b = 2\n    except Exception:\n        pass",
        "k = a.K()\n    with suppress(Exception):\n        k.b = 2",
        "k = a.K()\n    with pytest.raises(Exception):\n        k.b = 2",
        "k = a.K()\n    k.b = 2\n    z(AttributeError)",
        "k = a.K()\n    if hasattr(k, 'b'):\n        k.b = 2",
    ] {
        let lines = format!("    {lines}\n    return 1\n");
        assert_silent(&lines, &[home(K), user(U, &lines)]);
    }
    for lines in [
        "try:\n            self.b = 3\n        except Exception:\n            pass",
        "with suppress(Exception):\n            self.b = 3",
        "with pytest.raises(Exception):\n            self.b = 3",
        "try:\n            self.b = 3\n        except AttributeError:\n            pass",
        "if hasattr(self, 'b'):\n            self.b = 3",
    ] {
        let mut files = on_self(K);
        files[0].writing = with(K, FAR, &format!("        {lines}\n        return 2\n"));
        assert_silent(lines, &files);
    }
}

#[test]
fn a_receiver_that_may_be_something_else_is_silent() {
    for lines in [
        "k = a.K()\n    k = z()\n    k.b = 2",
        "k = a.K()\n    k = fill(k)\n    k.b = 2",
        "if z():\n        k = a.K()\n    k.b = 2",
        "k = z.K()\n    k.b = 2",
        "k = a.z.K()\n    k.b = 2",
        "k = a.J()\n    k.b = 2",
        "k = a.K().z()\n    k.b = 2",
        "a = z()\n    k = a.K()\n    k.b = 2",
        "k = a.K()\n    del k.b",
        "k = a.K()\n    k.b: int",
        "k = a.K()\n\n    def h():\n        k.b = 2\n",
        "k = a.K()\n    fill(k)\n    k.b = 2",
    ] {
        let lines = format!("    {lines}\n    return 1\n");
        assert_silent(&lines, &[home(K), user(U, &lines)]);
    }
    for (what, from, to) in [
        ("parameter", "def g():", "def g(a):"),
        ("rebound", "\n\n\ndef g", "\n\na = z()\n\n\ndef g"),
        ("star", "import a", "import a\nfrom z import *"),
        ("another module", "import a", "import z as a"),
        ("package", "import a", "import a.z"),
        ("two imports", "import a", "import a\nimport z as a"),
        ("under try", "import a", "try:\n    import a\nexcept ImportError:\n    pass"),
    ] {
        let u = with(U, from, to);
        assert_silent(what, &[home(K), user(&u, WRITE)]);
    }
    let mut files = on_instance(K);
    files.push(same("src/a.py", "class K:\n    pass\n"));
    assert_silent("two files", &files);
    let mut files = on_self(K);
    for write in ["def far(self, o):\n        o.b = 3", "def far(self):\n        del self.b"] {
        files[0].writing = with(K, "def far(self):", write);
        assert_silent(write, &files);
    }
    files[0].writing = with(K, "    def far(self):", "    @z\n    def far(self):");
    files[0].writing = with(&files[0].writing, FAR, SELF_WRITE);
    assert_silent("decorated method", &files);
}

#[test]
fn what_the_merge_did_not_break_is_silent() {
    let less = with(K, SLOTS, LESS);
    let written = with(U, BODY, WRITE);
    let self_written = with(K, FAR, SELF_WRITE);
    let both = with(&self_written, SLOTS, LESS);
    assert_silent("one side: k.b", &[home(K), file("u.py", U, &written, U)]);
    assert_silent("one side: self.b", &[file("a.py", K, &both, K)]);
    assert_silent("both the same: self.b", &[file("a.py", K, &both, &both)]);
    assert_silent("both the same: k.b", &[file("a.py", K, &less, &less), file("u.py", U, &written, &written)]);
    // Both sides drop the slot.
    assert_silent("both drop: k.b", &[file("a.py", K, &less, &less), user(U, WRITE)]);
    assert_silent("both drop: self.b", &[file("a.py", K, &less, &both)]);
    // The write is there in base already.
    let more = format!("{written}\n\nz()\n");
    assert_silent("in base", &[home(K), file("u.py", &written, &written, &more)]);
    // The side that removes the slot has a use elsewhere.
    for lines in [WRITE.to_string(), WRITE.replace("k.b = 2", "z(k.b)")] {
        let old = with(U, BODY, &lines);
        assert_both_silent_beside(&lines, &same("other.py", &old));
    }
    // Nobody removes it.
    assert_silent("kept: k.b", &[same("a.py", K), user(U, WRITE)]);
    assert_silent("kept: self.b", &[file("a.py", K, K, &self_written)]);
}
