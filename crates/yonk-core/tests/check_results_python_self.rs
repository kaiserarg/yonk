//! Bead yonk-1lp83.129: one side changes how many values a Python method
//! returns, the other adds `a, b = self.f()` in the same class. Git merges both
//! cleanly and the result raises a `ValueError`. Every case checks git's own
//! merged text, with the changing side on either side. The other receivers are
//! in `check_results_python.rs`.

use std::fs;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::parse::parse_entities;
use yonk_core::Language;

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// The end of a class: keeps the two sides' hunks apart.
const KEEP: &str = "
    def pad1(self):
        one()
        two()

    def pad2(self):
        three()
";

const K_TWO: &str = "class K:\n    def f(self):\n        return 1, 2\n";
const K_THREE: &str = "class K:\n    def f(self):\n        return 1, 2, 3\n";
const UNPACK: &str = "a, b = self.f()";
const QUOTE: &str = "`a, b = self.f()`";

/// `git merge-file -p`, which must merge cleanly.
fn git_merge(base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "yonk-results-python-self-{}-{}",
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

/// One file: base, the side that changes the number of values, the calling
/// side.
struct File {
    path: &'static str,
    base: String,
    changing: String,
    calling: String,
}

fn file(path: &'static str, base: &str, changing: &str, calling: &str) -> File {
    File {
        path,
        base: base.to_string(),
        changing: changing.to_string(),
        calling: calling.to_string(),
    }
}

/// `a.py`: `before` becomes `after` on one side, the other puts `method` into
/// the class that both end with. `tail` follows the class in every version.
fn class_file(before: &str, after: &str, method: &str, tail: &str) -> File {
    file(
        "a.py",
        &format!("{before}{KEEP}{tail}"),
        &format!("{after}{KEEP}{tail}"),
        &format!("{before}{KEEP}{method}{tail}"),
    )
}

/// `K.f` returns three values instead of two, and the other side adds `method`.
fn k_file(method: &str) -> File {
    class_file(K_TWO, K_THREE, method, "")
}

/// A method `g` with the statement `body`.
fn method(body: &str) -> String {
    format!("\n    def g(self, d=None):\n        {body}\n")
}

impl File {
    /// ours, theirs and git's merge, with `side` the changing one.
    fn sides(&self, side: MergeSide) -> (&str, &str, String) {
        let (ours, theirs) = match side {
            MergeSide::Ours => (&self.changing, &self.calling),
            MergeSide::Theirs => (&self.calling, &self.changing),
        };
        (ours, theirs, git_merge(&self.base, ours, theirs))
    }
}

fn check_files(files: &[File], side: MergeSide) -> Vec<Finding> {
    let sides: Vec<_> = files.iter().map(|f| f.sides(side)).collect();
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(&sides)
        .map(|(f, (ours, theirs, merged))| FileVersions {
            path: f.path,
            base: &f.base,
            ours,
            theirs,
            merged,
        })
        .collect();
    check_merge(&versions)
}

/// Exactly one finding, for `K.f` in `a.py`, in both orders. `values` is what
/// the method returns now, `added` what the other side did.
fn assert_finding(what: &str, files: &[File], values: &str, added: &str) {
    for side in SIDES {
        let found = check_files(files, side);
        assert_eq!(found.len(), 1, "{what} ({side:?}): {found:?}");
        let f = &found[0];
        // Any kind but `BothEdited` makes `yonk check` exit 2.
        assert_eq!(f.kind, FindingKind::ArityMismatch, "{what}");
        assert_eq!(f.symbol, "f", "{what}");
        assert_eq!(f.side, Some(side), "{what}");
        assert_eq!(f.path.as_deref(), Some("a.py"), "{what}");
        let (made, other) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let message = format!("{made} made `K.f` return {values}, but {other} added {added}");
        assert_eq!(f.message, message, "{what}");
    }
}

/// No finding in either order, and not because a file can't be read.
fn assert_silent(what: &str, files: &[File]) {
    for side in SIDES {
        for f in files {
            let merged = f.sides(side).2;
            for text in [&f.base, &f.changing, &f.calling, &merged] {
                let parsed = parse_entities(Language::Python, text);
                assert!(parsed.is_ok(), "{what}:\n{text}");
            }
        }
        let found = check_files(files, side);
        assert!(found.is_empty(), "{what} ({side:?}): {found:?}");
    }
}

/// Exactly one finding that quotes the plain unpacking.
fn assert_reported(what: &str, files: &[File]) {
    assert_finding(what, files, "3 values", QUOTE);
}

#[test]
fn the_smallest_case_is_reported_once() {
    let text = |values: &str, body: &str| {
        format!(
            "class K:\n    def f(self):\n        return {values}\n\n    def g(self):\n        {body}\n\n\nK().g()\n"
        )
    };
    let files = [file(
        "a.py",
        &text("1, 2", "return 0"),
        &text("1, 2, 3", "return 0"),
        &text("1, 2", "a, b = self.f()\n        return a + b"),
    )];
    assert_reported("py-unpack-self", &files);
}

#[test]
fn every_certain_self_is_reported() {
    for (what, added) in [
        ("plain", method(UNPACK)),
        ("positional only", method(UNPACK).replace("self,", "self, /,")),
        ("async", method(UNPACK).replace("def g", "async def g")),
        ("attributes", method(&format!("self.n = 1\n        print(self, self=self.n)\n        {UNPACK}"))),
        ("under an if", method(&format!("if d:\n            {UNPACK}"))),
        ("other error", method(&format!("try:\n            {UNPACK}\n        except KeyError:\n            pass"))),
        ("constructor", method(UNPACK).replace("def g", "def __init__")),
    ] {
        assert_reported(what, &[k_file(&added)]);
    }
    let this = method("a, b = this.f()").replace("self", "this");
    assert_finding("this", &[k_file(&this)], "3 values", "`a, b = this.f()`");
    let argument = method("a, b = self.f(1)");
    assert_finding("argument", &[k_file(&argument)], "3 values", "`a, b = self.f(1)`");
    let two = method("a, b = self.f()\n        c, d = self.f()");
    assert_finding("two", &[k_file(&two)], "3 values", "2 unpackings into 2 values");
    let fewer = class_file(K_THREE, K_TWO, &method("a, b, c = self.f()"), "");
    assert_finding("3 to 2", &[fewer], "2 values", "`a, b, c = self.f()`");

    let object = |k: &str| k.replace("class K:", "class K(object):");
    let files = [class_file(&object(K_TWO), &object(K_THREE), &method(UNPACK), "")];
    assert_reported("object", &files);
    let files = [class_file(K_TWO, K_THREE, &method(UNPACK), "\n\nclass J:\n    pass\n")];
    assert_reported("an unrelated class", &files);
}

#[test]
fn a_class_with_bases_or_decorators_is_silent() {
    for head in ["class K(Base):", "class K(metaclass=M):", "@wrap\nclass K:"] {
        let with = |k: &str| k.replace("class K:", head);
        let files = [class_file(&with(K_TWO), &with(K_THREE), &method(UNPACK), "")];
        assert_silent(head, &files);
    }
}

#[test]
fn a_method_that_may_be_overridden_is_silent() {
    for tail in [
        "\n\nclass S(K):\n    def f(self):\n        return 1, 2\n",
        "\n\nK.f = fake\n",
        "\n\nK = wrap(K)\n",
        "\n    f = wrap(f)\n",
        "\n    def __init__(self):\n        self.f = d\n",
        "\n    def __getattribute__(self, n):\n        return d\n",
    ] {
        assert_silent(tail, &[class_file(K_TWO, K_THREE, &method(UNPACK), tail)]);
    }
    for (import, base) in [("from a import K", "K"), ("import a", "a.K")] {
        let text = format!("{import}\n\n\nclass S({base}):\n    def f(self):\n        return 1, 2\n");
        // Old, or new on the calling side.
        for before in [text.as_str(), "import os\n"] {
            let other = file("b.py", before, before, &format!("{text}\n\nn = 1\n"));
            assert_silent(base, &[k_file(&method(UNPACK)), other]);
        }
    }
}

#[test]
fn a_target_that_does_not_take_exactly_the_old_number_is_silent() {
    for body in [
        "a, *b = self.f()",
        "a, b, c = self.f()",
        "a = self.f()",
        "a, b = self.f()[:2]",
        "self.f()",
    ] {
        assert_silent(body, &[k_file(&method(body))]);
    }
}

#[test]
fn a_method_without_one_certain_number_of_values_is_silent() {
    let class = |head: &str, body: &str| format!("class K:\n    {head}def f(self):\n        {body}\n");
    for (what, head, old, new) in [
        (
            "different lengths",
            "",
            "if d:\n            return 1,\n        return 1, 2",
            "if d:\n            return 1,\n        return 1, 2, 3",
        ),
        (
            "different lengths now",
            "",
            "return 1, 2",
            "if d:\n            return 1, 2\n        return 1, 2, 3",
        ),
        ("generator", "", "yield 1\n        return 1, 2", "yield 1\n        return 1, 2, 3"),
        ("async", "async ", "return 1, 2", "return 1, 2, 3"),
        ("decorated", "@pair\n    ", "return 1, 2", "return 1, 2, 3"),
    ] {
        let files = [class_file(&class(head, old), &class(head, new), &method(UNPACK), "")];
        assert_silent(what, &files);
    }
}

#[test]
fn a_receiver_that_may_be_something_else_is_silent() {
    for body in [
        "self = d\n        a, b = self.f()",
        "self, b = self.f()",
        "for self in d:\n            a, b = self.f()",
        "s = self\n        a, b = self.f()",
        "a, b = self.f()\n        return self",
        "def h():\n            a, b = self.f()",
        "def h(self):\n            a, b = self.f()",
        "class C:\n            a, b = self.f()",
        "a, b = self.k.f()",
        "a, b = d.f()",
        "a, b = K().f()",
    ] {
        assert_silent(body, &[k_file(&method(body))]);
    }
    let plain = method(UNPACK);
    let twice = format!("{plain}{}", method("pass"));
    for (what, added) in [
        ("static", plain.replace("def g", "@staticmethod\n    def g")),
        ("class method", plain.replace("def g", "@classmethod\n    def g")),
        ("defined twice", twice),
        ("made static", format!("{plain}\n    g = staticmethod(g)\n")),
        ("__init_subclass__", plain.replace("def g", "def __init_subclass__")),
        ("__class_getitem__", plain.replace("def g", "def __class_getitem__")),
        ("__new__", plain.replace("def g", "def __new__")),
        ("second parameter", plain.replace("self, d=None", "d, self")),
        ("keyword only", plain.replace("self, d=None", "*, self")),
        ("starred", plain.replace("self, d=None", "*self")),
        ("default", plain.replace("self, d=None", "self=None")),
        ("no parameter", plain.replace("self, d=None", "")),
        ("conditional", format!("\n    if d:{}", plain.replace("\n    ", "\n        "))),
        ("another class", format!("\n\nclass J:{plain}")),
        ("a class in it", format!("\n    class K2:{}", plain.replace("\n    ", "\n        "))),
        ("a function", "\n\ndef g(self):\n    a, b = self.f()\n".to_string()),
    ] {
        assert_silent(what, &[k_file(&added)]);
    }
}

#[test]
fn an_unpacking_that_may_be_expected_to_fail_is_silent() {
    for body in [
        "try:\n            a, b = self.f()\n        except ValueError:\n            pass",
        "try:\n            a, b = self.f()\n        except:\n            pass",
        "with suppress(Exception):\n            a, b = self.f()",
    ] {
        assert_silent(body, &[k_file(&method(body))]);
    }
}

#[test]
fn a_merge_that_breaks_nothing_new_is_silent() {
    let two = |added: &str| format!("{K_TWO}{KEEP}{added}");
    let three = |added: &str| format!("{K_THREE}{KEEP}{added}");
    let call = method(UNPACK);
    let moved = call.replace("def g", "def h");
    let renamed = method("c, d = self.f()");
    let edited = format!("import os\n\n\n{}", two(&call));
    for (what, base, changing, calling) in [
        ("one side did both", two(""), three(&call), two("")),
        ("an old call", two(&call), three(&call), edited),
        ("both sides call", two(""), three(&call), two(&call)),
        ("moved", two(&call), three(&call), two(&moved)),
        ("renamed targets", two(&call), three(&call), two(&renamed)),
        ("both changed it", two(""), three(""), three(&call)),
    ] {
        assert_silent(what, &[file("a.py", &base, &changing, &calling)]);
    }
    // The call was there, but only now runs on `self`.
    let old = call.replace("def g", "@staticmethod\n    def g");
    let files = [file("a.py", &two(&old), &three(&old), &two(&call))];
    assert_silent("became certain", &files);
}

#[test]
fn odd_input_gives_no_finding_and_no_panic() {
    let f = k_file(&method(UNPACK));
    for side in SIDES {
        let (ours, theirs, merged) = f.sides(side);
        let good = [f.base.as_str(), ours, theirs, merged.as_str()];
        let run = |[base, ours, theirs, merged]: [&str; 4]| {
            let found = check(Language::Python, base, ours, theirs, merged);
            found.iter().filter(|f| f.kind == FindingKind::ArityMismatch).count()
        };
        assert_eq!(run(good), 1);
        for (v, text) in good.iter().enumerate() {
            let broken = format!("{text}(((");
            let mut texts = good;
            texts[v] = &broken;
            assert_eq!(run(texts), 0, "version {v}");
        }
        assert_eq!(run(["", ours, theirs, &merged]), 0);
        assert_eq!(run([&f.base, ours, theirs, ""]), 0);
    }
}
