//! Bead yonk-1lp83.154: one side removes a Python attribute, the other adds a
//! read of it as `k.b` on a parameter annotated with the class, or as `self.b`
//! in a subclass in another file. Git merges both cleanly and the read raises
//! `AttributeError`. Every case checks git's own merged text, with the removing
//! side on either side. Reads in the class itself are in
//! `check_attrs_python.rs`.

use std::fs;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::parse::parse_entities;
use yonk_core::Language;

const K: &str = "\
class K:
    def __init__(self):
        self.a = 1
        self.b = 2

    def show(self):
        return self.a
";
const STORE: &str = "        self.b = 2\n";

const MAIN: &str = "\
from k import K


def f():
    return K().show()


f()
";
const PARAMETER: &str = "\n\ndef g(k: K):\n    return k.b\n\n\ng(K())\n";
const SUBCLASS: &str = "\n\nclass J(K):\n    def g(self):\n        return self.b\n\n\nJ().g()\n";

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
        "yonk-attrs-python-receivers-{}-{}",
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

/// `k.py` with the text `k`, where one side drops the line [`STORE`].
fn home(k: &str) -> File {
    assert!(k.contains(STORE), "{k}");
    file("k.py", k, &k.replacen(STORE, "", 1), k)
}

/// The bead's `k.py`, and `main.py` to which the other side adds `add`.
fn adding(add: &str) -> Vec<File> {
    vec![home(K), reader("main.py", MAIN, add)]
}

/// The same with a file that no side may have changed since base.
fn beside(add: &str, path: &'static str, text: &str) -> Vec<File> {
    let mut files = adding(add);
    files.push(file(path, text, text, text));
    files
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
        assert_eq!(f.symbol, "b", "{what}");
        assert_eq!(f.side, Some(side), "{what}");
        assert_eq!(f.path.as_deref(), Some(path), "{what}");
        let (remover, adder) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let removed = format!("{remover} removed `self.b` of class `K` (");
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
fn the_cases_of_the_bead_are_reported() {
    assert_finding(
        "py-attr-instance",
        &adding(PARAMETER),
        "main.py",
        "`k.b` in `g`",
    );
    assert_finding(
        "py-attr-subclass",
        &adding(SUBCLASS),
        "main.py",
        "`self.b` in `J.g`",
    );
}

#[test]
fn other_certain_reads_are_reported() {
    for (what, add, read) in [
        ("both", format!("{SUBCLASS}{PARAMETER}"), "`self.b` in `J.g`"),
        (
            "method",
            "\n\nclass Z:\n    @staticmethod\n    def g(x, k: K):\n        return x(k, y=k).z(k.b)\n".into(),
            "`k.b` in `Z.g`",
        ),
        (
            "augmented",
            "\n\ndef g(k: K):\n    k.b += 1\n".into(),
            "`k.b` in `g`",
        ),
        (
            "super().__init__",
            "\n\nclass J(K):\n    def __init__(self):\n        \"\"\"Doc.\"\"\"\n        super().__init__()\n        self.c = self.b\n".into(),
            "`self.b` in `J.__init__`",
        ),
        (
            "subclass in the same file",
            format!("{SUBCLASS}\n\nclass L(J):\n    c = 1\n"),
            "`self.b` in `J.g`",
        ),
        (
            "closure",
            "\n\nclass J(K):\n    def g(this):\n        return lambda: this.b\n".into(),
            "`self.b` in `J`",
        ),
    ] {
        assert_finding(what, &adding(&add), "main.py", read);
    }
    let relative = with(MAIN, "from k", "from .k");
    let mut files = vec![home(K), reader("p/main.py", &relative, PARAMETER)];
    files[0].path = "p/k.py";
    assert_finding("relative import", &files, "p/main.py", "`k.b` in `g`");
    let new = file("new.py", "", "", &format!("from k import K\n{SUBCLASS}"));
    assert_finding("new file", &[home(K), new], "new.py", "`self.b` in `J.g`");
}

/// Both edits in the file of the class.
fn same_file() -> File {
    let mut f = home(K);
    f.reading = format!("{K}\n\ndef g(k: K):\n    return k.b\n");
    f
}

#[test]
fn a_parameter_in_the_file_of_the_class_is_reported() {
    let f = same_file();
    assert_finding("same file", std::slice::from_ref(&f), "k.py", "`k.b` in `g`");
    let merged = git_merge(&f.base, &f.removing, &f.reading);
    let found = check(
        Language::Python,
        &f.base,
        &f.removing,
        &f.reading,
        &merged,
    );
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].message.contains("class `K`, but"), "{found:?}");
}

#[test]
fn a_class_the_module_doubts_is_silent() {
    for add in [PARAMETER, SUBCLASS] {
        for (what, k) in [
            ("__getattr__", format!("{K}\n    def __getattr__(self, n):\n        return 1\n")),
            ("__slots__", with(K, "class K:\n", "class K:\n    __slots__ = ('a', 'b')\n\n")),
            ("setattr in the class", format!("{K}\n    def s(self, n):\n        setattr(self, n, 1)\n")),
            ("unknown base", format!("from z import Z\n\n\n{}", with(K, "class K:", "class K(Z):"))),
            ("__new__", format!("{K}\n    def __new__(cls):\n        return z()\n")),
            ("another store", format!("{K}\n    def s(self):\n        self.b = 3\n")),
            ("hasattr in the class", format!("{K}\n    def s(self):\n        return hasattr(self, 'b')\n")),
            ("subclass in its file", format!("{K}\n\nclass L(K):\n    b = 3\n")),
        ] {
            assert_silent(what, &[home(&k), reader("main.py", MAIN, add)]);
        }
        for (what, text) in [
            ("setattr", "from k import K\n\n\ndef s(o, n):\n    setattr(o, n, 1)\n"),
            ("store", "def s(o):\n    o.b = 1\n"),
            ("hasattr", "def s(o):\n    return hasattr(o, 'b')\n"),
            ("patch", "def s():\n    patch('k.K.b', 1, create=True)\n"),
            ("replaced", "from k import K\n\nK.__init__ = z\n"),
            ("passed on", "from k import K\n\nfill(K)\n"),
            ("alias", "from k import K as L\n"),
            ("alias by assignment", "from k import K\n\nL = K\n"),
            ("metaclass", "from k import K\n\n\nclass M(metaclass=K):\n    pass\n"),
        ] {
            assert_silent(what, &beside(add, "other.py", text));
        }
    }
    assert_silent("dunder", &adding("\n\ndef g(k: K):\n    return k.__b\n"));
    let k = K.replace("self.b", "self.__b");
    let removed = with(&k, "        self.__b = 2\n", "");
    let private = SUBCLASS.replace("self.b", "self.__b");
    assert_silent(
        "private",
        &[file("k.py", &k, &removed, &k), reader("main.py", MAIN, &private)],
    );
}

#[test]
fn a_class_name_that_may_mean_something_else_is_silent() {
    for add in [PARAMETER, SUBCLASS] {
        for (what, main) in [
            ("no file", with(MAIN, "from k", "from other")),
            ("alias", with(MAIN, "import K", "import L as K")),
            ("star", format!("from z import *\n{MAIN}")),
            ("two imports", format!("from z import K\n{MAIN}")),
            ("in a try", with(MAIN, "from k import K\n", "try:\n    from k import K\nexcept ImportError:\n    K = None\n")),
            ("only for types", with(MAIN, "from k import K\n", "if TYPE_CHECKING:\n    from k import K\n")),
            ("bound again", format!("{MAIN}K = f()\n")),
        ] {
            assert_silent(what, &[home(K), reader("main.py", &main, add)]);
        }
        assert_silent("two files", &beside(add, "k/__init__.py", "K = 1\n"));
        assert_silent("two roots", &beside(add, "src/k.py", "K = 1\n"));
        let mut below = adding(add);
        below[0].path = "lib/k.py";
        assert_silent("unknown root", &below);
    }
}

#[test]
fn a_parameter_that_may_hold_something_else_is_silent() {
    for body in [
        "k = z()\n    return k.b",
        "for k in z():\n        k.b",
        "with z() as k:\n        k.b",
        "if (k := z()):\n        return k.b",
        "k += 1\n    return k.b",
        "del k\n    return k.b",
        "return [k.b for k in z()]",
        "return (lambda k: k.b)(1)",
        "def h(k):\n        return k.b\n    return h",
        "if isinstance(k, z):\n        return k.b",
        "if type(k) is z:\n        return k.b",
        "match k:\n        case z():\n            return k.b",
        "try:\n        return k.b\n    except Exception:\n        return 1",
        "with suppress(Exception):\n        return k.b",
        "with pytest.raises(Exception):\n        return k.b",
        "return z(k.b, AttributeError)",
        "k.b = 1\n    return k.b",
        "return getattr(k, 'b', 1)",
    ] {
        assert_silent(body, &adding(&format!("\n\ndef g(k: K):\n    {body}\n")));
    }
    for parameter in [
        "k: Optional[K]",
        "k: K | None",
        "k: Union[K, int]",
        "k: K = None",
        "k: 'K'",
        "k: list[K]",
        "k: k.K",
        "*k: K",
        "k",
        "x: K, k=1",
    ] {
        assert_silent(
            parameter,
            &adding(&format!("\n\ndef g({parameter}):\n    return k.b\n")),
        );
    }
    assert_silent(
        "decorator",
        &adding("\n\n@inject\ndef g(k: K):\n    return k.b\n"),
    );
    assert_silent(
        "type parameter",
        &adding("\n\ndef g[K](k: K):\n    return k.b\n"),
    );
    // An instance of the subclass may be passed.
    let sub = "from k import K\n\n\nclass L(K):\n    pass\n";
    assert_silent("subclass", &beside(PARAMETER, "other.py", sub));
}

#[test]
fn a_subclass_that_may_have_the_attribute_is_silent() {
    for (what, add) in [
        ("sets it", format!("{SUBCLASS}\n\nclass L(J):\n    b = 1\n")),
        ("own store", with(SUBCLASS, "    def g", "    def s(self):\n        self.b = 1\n\n    def g")),
        ("own member", with(SUBCLASS, "    def g", "    b = 1\n\n    def g")),
        ("two bases", with(SUBCLASS, "J(K)", "J(K, Z)")),
        ("indirect base", with(SUBCLASS, "J(K)", "J(L)").replace("\n\nclass J", "\n\nclass L(K):\n    pass\n\n\nclass J")),
        ("keyword", with(SUBCLASS, "J(K)", "J(K, x=1)")),
        ("subclass with a base from elsewhere", format!("{SUBCLASS}\n\nclass L(J, Z):\n    pass\n")),
        ("no super().__init__", with(SUBCLASS, "    def g", "    def __init__(self):\n        z()\n\n    def g")),
        ("read before super", with(SUBCLASS, "    def g", "    def __init__(self):\n        z(self.b)\n        super().__init__()\n\n    def g")),
        ("__new__", with(SUBCLASS, "    def g", "    def __new__(cls):\n        return z()\n\n    def g")),
        ("dataclass", with(SUBCLASS, "class J", "@dataclass\nclass J")),
        ("__getattr__", with(SUBCLASS, "    def g", "    def __getattr__(self, n):\n        return 1\n\n    def g")),
        ("try", with(SUBCLASS, "return self.b", "try:\n            self.b\n        except Exception:\n            pass")),
        ("nested", "\n\ndef h():\n    class J(K):\n        def g(self):\n            return self.b\n".into()),
        ("class method", with(SUBCLASS, "    def g", "    @classmethod\n    def g")),
        ("alias", format!("{SUBCLASS}\n\nL = J\n")),
    ] {
        assert_silent(what, &adding(&add));
    }
    let sub = "from main import J\n\n\nclass L(J):\n    pass\n";
    assert_silent("subclass elsewhere", &beside(SUBCLASS, "other.py", sub));
}

#[test]
fn what_the_merge_did_not_break_is_silent() {
    for add in [PARAMETER, SUBCLASS] {
        let read = format!("{MAIN}{add}");
        let k = home(K);
        // Both edits on one side.
        let one_side = [k.clone(), file("main.py", MAIN, &read, MAIN)];
        assert_silent("one side", &one_side);
        // The read was there, and is still there.
        let edited = format!("{read}\n\nz()\n");
        let old = [k.clone(), file("main.py", &read, &read, &edited)];
        assert_silent("already read", &old);
        // It moved to another file.
        let moved = [
            k.clone(),
            file("main.py", &read, &read, MAIN),
            file("new.py", "", "", &format!("from k import K\n{add}")),
        ];
        assert_silent("moved", &moved);
        let renamed = read.replace("def g(", "def h(");
        assert_silent("renamed", &[k.clone(), file("main.py", &read, &read, &renamed)]);
        // The removing side gave the attribute another home.
        let mut kept = k.clone();
        kept.removing = with(K, STORE, "        fill(self)\n");
        assert_silent("helper", &[kept, reader("main.py", MAIN, add)]);
        // The class never had it.
        let without = with(K, STORE, "");
        let mut never = file("k.py", &without, &without, &without);
        never.removing = with(&without, "self.a = 1", "self.a = 3");
        assert_silent("never there", &[never, reader("main.py", MAIN, add)]);
        // Nobody removed it.
        let mut stays = k.clone();
        stays.removing = with(K, "self.b = 2", "self.b = 3");
        assert_silent("still there", &[stays, reader("main.py", MAIN, add)]);
    }
    // Only the annotation is new.
    let untyped = format!("{MAIN}{}", with(PARAMETER, "k: K", "k"));
    let typed = format!("{MAIN}{PARAMETER}");
    assert_silent(
        "annotation",
        &[home(K), file("main.py", &untyped, &untyped, &typed)],
    );
    // The removing side made the subclass set the attribute by a helper.
    let sub = format!("{MAIN}\n\nclass J(K):\n    def s(self):\n        z()\n\n    def t(self):\n        z()\n");
    let helped = with(&sub, "        z()\n\n", "        fill(self)\n\n");
    let reading = format!("{sub}\n    def g(self):\n        return self.b\n");
    assert_silent(
        "helper in the subclass",
        &[home(K), file("main.py", &sub, &helped, &reading)],
    );
    let other = with(&sub, "        z()\n\n", "        z(1)\n\n");
    assert_finding(
        "another edit in the subclass",
        &[home(K), file("main.py", &sub, &other, &reading)],
        "main.py",
        "`self.b` in `J.g`",
    );
}
