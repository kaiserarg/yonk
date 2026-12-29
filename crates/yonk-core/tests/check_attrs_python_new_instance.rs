//! Bead yonk-1lp83.339: one side removes a Python attribute that `__init__`
//! sets, the other adds a read of it as `k.size` after `k = K()`. Git merges
//! both cleanly and the read raises `AttributeError`. Every case checks git's
//! own merged text, with the removing side on either side. Other receivers are
//! in `check_attrs_python_other_receivers.rs`.

use std::fs;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::parse::parse_entities;
use yonk_core::Language;

const K: &str = "\
class K:
    def __init__(self):
        self.size = 1
";
const STORE: &str = "self.size = 1\n";
const RENAMED: &str = "self.length = 1\n";
const MAIN: &str = "from a import K\n\nZ = K\n";
const READ: &str = "\n\ndef g():\n    k = K()\n    return k.size\n\n\ng()\n";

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
        "yonk-attrs-python-new-instance-{}-{}",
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

/// A file only the reading side changes, by adding `add`.
fn reader(path: &'static str, base: &str, add: &str) -> File {
    file(path, base, base, &format!("{base}{add}"))
}

/// `a.py` with the text `k`, where one side renames the attribute.
fn home(k: &str) -> File {
    file("a.py", k, &with(k, STORE, RENAMED), k)
}

/// The bead's `a.py`, and `main.py` to which the other side adds `add`.
fn adding(add: &str) -> Vec<File> {
    vec![home(K), reader("main.py", MAIN, add)]
}

/// A function `g` with that body.
fn body(lines: &str) -> String {
    format!("\n\ndef g():\n    {lines}\n")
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

/// Exactly one finding, in `path`, whose message quotes `read`.
fn assert_finding(what: &str, files: &[File], path: &str, read: &str) {
    for side in SIDES {
        let found = check_files(files, side);
        assert_eq!(found.len(), 1, "{what} ({side:?}): {found:?}");
        let f = &found[0];
        // Any kind but `BothEdited` makes `yonk check` exit 2.
        assert_eq!(f.kind, FindingKind::BrokenReference, "{what}");
        assert_eq!(f.symbol, "size", "{what}");
        assert_eq!(f.side, Some(side), "{what}");
        assert_eq!(f.path.as_deref(), Some(path), "{what}");
        let (remover, adder) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let removed = format!("{remover} removed `self.size` of class `K` (");
        let added = format!("but {adder} added a read {read} ");
        for part in [removed, added] {
            assert!(f.message.contains(&part), "{what}: {part}: {}", f.message);
        }
    }
}

fn assert_silent(what: &str, files: &[File]) {
    for side in SIDES {
        let found = check_files(files, side);
        assert!(found.is_empty(), "{what} ({side:?}): {found:?}");
    }
}

#[test]
fn the_case_of_the_bead_is_reported() {
    assert_finding("py-attrs-instance", &adding(READ), "main.py", "`k.size` in `g`");
}

#[test]
fn other_certain_reads_are_reported() {
    for lines in [
        "k = K()\n    print(k.size)\n    return k",
        "k = K()\n    print(k.size)\n    fill(k, x=k)",
        "k = K()\n    k.load()\n    return k.size",
        "k = K(1, k=2)\n    return k.size",
        "k: K = K()\n    return k.size",
        "for i in z():\n        k = K()\n        fill(k.size)\n        fill(k)",
        "k = K()\n    if z():\n        return k.size",
        "k = K()\n    return [k.size for i in z()]",
        "k = K()\n    k.size += 1",
    ] {
        assert_finding(lines, &adding(&body(lines)), "main.py", "`k.size` in `g`");
    }
    let method = "\n\nclass J:\n    def g(self):\n        k = K()\n        return k.size\n";
    assert_finding("method", &adding(method), "main.py", "`k.size` in `J.g`");
    let plain = "from a import K\n";
    assert_finding(
        "no alias",
        &[home(K), reader("main.py", plain, READ)],
        "main.py",
        "`k.size` in `g`",
    );
    // An `__init__` that does more, with the attribute surely set.
    for init in [
        "self.a = self.size = 1\n",
        "self.size: int = 1\n",
        "if z():\n            z()\n        self.size = 1\n",
    ] {
        let k = with(K, STORE, init);
        let renamed = k.replace("self.size", "self.length");
        let files = [file("a.py", &k, &renamed, &k), reader("main.py", MAIN, READ)];
        assert_finding(init, &files, "main.py", "`k.size` in `g`");
    }
}

#[test]
fn a_read_in_the_file_of_the_class_is_reported() {
    let mut f = home(K);
    f.base = format!("{K}\n\ndef f():\n    return 1\n");
    f.removing = with(&f.base, STORE, RENAMED);
    f.reading = format!("{}{READ}", f.base);
    assert_finding("same file", &[f], "a.py", "`k.size` in `g`");
}

#[test]
fn a_class_that_may_have_the_attribute_is_silent() {
    let method = |text: &str| format!("{K}\n    {text}\n");
    for (what, k) in [
        ("in-file base", format!("class B:\n    pass\n\n\n{}", with(K, "K:", "K(B):"))),
        ("object", with(K, "K:", "K(object):")),
        ("unknown base", format!("from z import B\n\n\n{}", with(K, "K:", "K(B):"))),
        ("metaclass", with(K, "K:", "K(metaclass=M):")),
        ("dataclass", format!("@dataclass\n{K}")),
        ("decorator", format!("@z\n{K}")),
        ("__getattr__", method("def __getattr__(self, n):\n        return 1")),
        ("__slots__", with(K, "K:\n", "K:\n    __slots__ = ('size', 'length')\n\n")),
        ("__new__", method("def __new__(cls):\n        return z()")),
        ("setattr", method("def s(self, n):\n        setattr(self, n, 1)")),
        ("only in load", with(K, "__init__", "load")),
        ("under if", with(K, STORE, "if z():\n            self.size = 1\n")),
        ("after a return", with(K, STORE, "if z():\n            return\n        self.size = 1\n")),
        ("deleted", method("def s(self):\n        del self.size")),
        ("another __init__", method("def __init__(self):\n        z()")),
        ("replaced __init__", method("__init__ = z")),
        ("__init__ under if", K.replace("    def", "    if z:\n      def").replace("        self", "          self")),
        ("decorated __init__", with(K, "    def", "    @z\n    def")),
        ("class attribute", method("size = 2")),
    ] {
        assert_silent(what, &[home(&k), reader("main.py", MAIN, READ)]);
    }
}

#[test]
fn a_variable_that_may_hold_something_else_is_silent() {
    for lines in [
        "k = K()\n    fill(k)\n    return k.size",
        "k = K()\n    fill(x=k)\n    return k.size",
        "k = K()\n    for i in z():\n        z(k.size)\n        fill(k)",
        "k = K()\n    while z():\n        z(k.size)\n        fill(k)",
        "k = K()\n    fill(k, k.size)",
        "k = K()\n    self.k = k\n    return k.size",
        "k = K()\n    j = k\n    return k.size",
        "k = j = K()\n    return k.size",
        "k = K()\n    k.size = 2\n    return k.size",
        "k = K()\n    if k:\n        return k.size",
        "k = K()\n    k = z()\n    return k.size",
        "k = K()\n    for k in z():\n        z(k.size)",
        "k = K()\n    del k\n    return k.size",
        "if z():\n        k = K()\n    return k.size",
        "return k.size\n    k = K()",
        "global k\n    k = K()\n    return k.size",
        "k = K()\n    return lambda: k.size",
        "k = K()\n\n    def h():\n        return k.size\n\n    return h",
        "k = K()\n\n    def h():\n        nonlocal k\n        k = z()\n\n    h()\n    return k.size",
        "k = K()\n    return [k.size for k in z()]",
        "k = z.K()\n    return k.size",
        "k = K().z()\n    return k.size",
        "k = K() or z()\n    return k.size",
        "return K().size",
    ] {
        assert_silent(lines, &adding(&body(lines)));
    }
    for parameter in ["k", "k=1", "*k", "**k"] {
        let add = format!("\n\ndef g({parameter}):\n    k = K()\n    return k.size\n");
        assert_silent(parameter, &adding(&add));
    }
    assert_silent("module level", &adding("\nk = K()\nprint(k.size)\n"));
}

#[test]
fn a_guarded_read_is_silent() {
    for lines in [
        "k = K()\n    return hasattr(k, 'size') and k.size",
        "k = K()\n    return k.size if hasattr(k, 'size') else 1",
        "k = K()\n    return getattr(k, 'size', 1)",
        "k = K()\n    try:\n        return k.size\n    except Exception:\n        return 1",
        "try:\n        k = K()\n        return k.size\n    except Exception:\n        return 1",
        "k = K()\n    with suppress(Exception):\n        return k.size",
        "k = K()\n    with pytest.raises(Exception):\n        k.size",
        "k = K()\n    return z(k.size, AttributeError)",
    ] {
        assert_silent(lines, &adding(&body(lines)));
    }
    let decorated = with(READ, "def g", "@z\ndef g");
    assert_silent("decorator", &adding(&decorated));
}

#[test]
fn a_class_name_that_may_mean_something_else_is_silent() {
    for (what, main) in [
        ("alias passed on", format!("{MAIN}fill(Z)\n")),
        ("alias changed", format!("{MAIN}Z.__init__ = f\n")),
        ("two aliases in a row", with(MAIN, "Z = K", "Y = Z = K")),
        ("alias below", with(MAIN, "Z = K", "if z:\n    Z = K")),
        ("rebound", format!("{MAIN}K = f()\n")),
        ("from elsewhere", with(MAIN, "from a", "from z")),
        ("star", format!("from z import *\n{MAIN}")),
    ] {
        assert_silent(what, &[home(K), reader("main.py", &main, READ)]);
    }
    for (what, text) in [
        ("alias imported", "from main import Z\n"),
        ("setattr", "from a import K\n\n\ndef s(o, n):\n    setattr(o, n, 1)\n"),
        ("store", "def s(o):\n    o.size = 1\n"),
        ("patch", "def s():\n    patch('a.K.size', 1, create=True)\n"),
        ("passed on", "from a import K\n\nfill(K)\n"),
    ] {
        let mut files = adding(READ);
        files.push(file("other.py", text, text, text));
        assert_silent(what, &files);
    }
}

#[test]
fn what_the_merge_did_not_break_is_silent() {
    let read = format!("{MAIN}{READ}");
    assert_silent("one side", &[home(K), file("main.py", MAIN, &read, MAIN)]);
    let edited = format!("{read}\n\nz()\n");
    assert_silent("already read", &[home(K), file("main.py", &read, &read, &edited)]);
    let renamed = read.replace("g()", "h()");
    assert_silent("renamed", &[home(K), file("main.py", &read, &read, &renamed)]);
    let second = format!("{read}{}", READ.replace("g()", "h()"));
    assert_silent("a second one", &[home(K), file("main.py", &read, &read, &second)]);
    let moved = [
        home(K),
        file("main.py", &read, &read, MAIN),
        file("new.py", "", "", &format!("from a import K\n{READ}")),
    ];
    assert_silent("moved", &moved);
    // The removing side may have broken the same use itself.
    let direct = format!("{MAIN}\n\ndef f():\n    return K().size\n");
    assert_silent(
        "broken in another way",
        &[home(K), file("main.py", &direct, &direct, &format!("{direct}{READ}"))],
    );
    let mut stays = home(K);
    stays.removing = with(K, "self.size = 1", "self.size = 2");
    assert_silent("still there", &[stays, reader("main.py", MAIN, READ)]);
    let mut helper = home(K);
    helper.removing = with(K, STORE, "fill(self)\n");
    assert_silent("helper", &[helper, reader("main.py", MAIN, READ)]);
}
