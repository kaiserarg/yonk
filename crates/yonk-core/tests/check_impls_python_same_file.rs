//! `K()` that one side adds to the file of `K` after the other side made `K`
//! abstract (bead yonk-1lp83.282). Git merges these clean.
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::{parse::parse_entities, Language};

/// Git's line merge of the three texts, which must be clean.
fn git_merge(name: &str, base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("yonk-impls-py-same-{}-{id}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    for (file, text) in [("base", base), ("ours", ours), ("theirs", theirs)] {
        std::fs::write(dir.join(file), text).unwrap();
    }
    let output = Command::new("git")
        .current_dir(&dir)
        .args(["merge-file", "-p", "ours", "base", "theirs"])
        .output()
        .unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    assert!(output.status.success(), "{name}: git conflicts: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

/// A file of a merge: its path, its base text, and what the side that adds
/// the abstract method (`a`) and the other side (`b`) make of it.
struct File {
    path: &'static str,
    base: String,
    a: String,
    b: String,
}

/// A file that only the side adding the abstract method changes.
fn by_a(path: &'static str, base: &str, a: &str) -> File {
    let [base, a] = [base, a].map(str::to_string);
    let b = base.clone();
    File { path, base, a, b }
}

/// A file that only the other side changes.
fn by_b(path: &'static str, base: &str, b: &str) -> File {
    let [base, b] = [base, b].map(str::to_string);
    let a = base.clone();
    File { path, base, a, b }
}

/// The findings of [`check_merge`] on git's merge of the files, with the side
/// that made the `a` changes, in both side orders. Every text has to parse,
/// except in a file that has `BROKEN`.
fn merge_all(name: &str, files: &[File]) -> [(MergeSide, Vec<Finding>); 2] {
    [MergeSide::Ours, MergeSide::Theirs].map(|side| {
        let texts: Vec<_> = files
            .iter()
            .map(|f| {
                let (ours, theirs) = match side {
                    MergeSide::Ours => (&f.a, &f.b),
                    MergeSide::Theirs => (&f.b, &f.a),
                };
                let merged = git_merge(name, &f.base, ours, theirs);
                for src in [&f.base, ours, theirs, &merged] {
                    let parsed = parse_entities(Language::Python, src);
                    let ok = parsed.is_ok() || src.contains(BROKEN);
                    assert!(ok, "{name}: {parsed:?}\n{src}");
                }
                (ours, theirs, merged)
            })
            .collect();
        let versions: Vec<_> = files
            .iter()
            .zip(&texts)
            .map(|(f, (ours, theirs, merged))| FileVersions {
                path: f.path,
                base: &f.base,
                ours,
                theirs,
                merged,
            })
            .collect();
        (side, check_merge(&versions))
    })
}

fn assert_silent(name: &str, files: &[File]) {
    for (side, found) in merge_all(name, files) {
        assert_eq!(found, [], "{name}, {side:?}");
    }
}

/// One finding in `a.py`, about new calls of `K` at `at`.
fn assert_creation(name: &str, at: &str, files: &[File]) {
    for (side, found) in merge_all(name, files) {
        let (a, b) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let [f] = found.as_slice() else {
            panic!("{name}, {side:?}: {found:?}");
        };
        // `yonk check` exits 2 for every kind but `BothEdited`.
        assert_eq!(f.kind, FindingKind::MissingField, "{name}");
        assert_eq!(f.path.as_deref(), Some("a.py"), "{name}");
        assert_eq!((f.symbol.as_str(), f.side), ("K", Some(side)), "{name}");
        let want = format!(
            "{a} made `K.f` abstract, but {b} added `K()` at {at}, which raises a TypeError"
        );
        assert_eq!(f.message, want, "{name}");
    }
}

const BROKEN: &str = "def broken(:\n";
const IMPORT: &str = "from abc import ABC, abstractmethod\n";
const HEAD: &str = "class K(ABC):\n";
const F: &str = "    def f(self):\n        return 1\n";
const ABSTRACT_F: &str = "    @abstractmethod\n    def f(self):\n        return 1\n";
/// Keeps the two changes apart, so that git merges them clean.
const PADDING: &str = "\n\ndef y():\n    return 0\n\n\ndef x():\n    return 0\n\n\n";
const Z: &str = "def z():\n    return 0\n";
const NEW: &str = "def z():\n    return K().f()\n";

/// `a.py` with `class` at the top and `end` at the end.
fn text(class: &str, end: &str) -> String {
    format!("{IMPORT}\n{class}{PADDING}{end}")
}

/// `a.py`, where one side turns the class `plain` into `made` and the other
/// one the end of the file into `new`.
fn both(plain: &str, made: &str, new: &str) -> File {
    File {
        path: "a.py",
        base: text(plain, Z),
        a: text(made, Z),
        b: text(plain, new),
    }
}

/// [`both`], with `K.f` made abstract under the class line `head`.
fn class(head: &str, new: &str) -> File {
    let [plain, made] = [F, ABSTRACT_F].map(|f| format!("{head}{f}"));
    both(&plain, &made, new)
}

/// [`both`], where the other side adds `new`.
fn calls(new: &str) -> File {
    class(HEAD, new)
}

#[test]
fn py_abstract_same_file() {
    let main = by_a("main.py", "import a\na.z()\n", "import a\na.z()\n");
    let files = [calls(NEW), main];
    assert_creation("py-abstract-same-file", "line 18", &files);
}

#[test]
fn reports_each_way_to_make_the_class_abstract() {
    let meta = "from abc import ABCMeta\n\n\nclass K(metaclass=ABCMeta):\n";
    assert_creation("metaclass", "line 21", &[class(meta, NEW)]);

    let mut file = calls(NEW);
    for text in [&mut file.base, &mut file.a, &mut file.b] {
        *text = text
            .replace(IMPORT, "import abc\n")
            .replace("(ABC)", "(abc.ABC)")
            .replace("@abstractmethod", "@abc.abstractmethod");
    }
    assert_creation("import abc", "line 18", &[file]);

    let plain = format!("class K:\n{ABSTRACT_F}");
    let made = format!("{HEAD}{ABSTRACT_F}");
    let files = [both(&plain, &made, NEW)];
    assert_creation("only the base is new", "line 18", &files);
}

#[test]
fn one_finding_for_all_the_calls() {
    let new = "def z():\n    return K().f()\n\n\nk = K()\n";
    assert_creation("two calls", "lines 18, 21", &[calls(new)]);
}

#[test]
fn silent_when_the_call_may_be_there_to_fail() {
    let cases = [
        ("try", "try:\n    K()\nexcept TypeError:\n    pass\n"),
        ("raises", "def test_k():\n    with pytest.raises(TypeError):\n        K()\n"),
        ("lambda", "g = lambda: K()\n"),
        ("xfail", "@pytest.mark.xfail\ndef test_k():\n    K()\n"),
    ];
    for (name, new) in cases {
        assert_silent(name, &[calls(new)]);
    }
}

#[test]
fn silent_when_the_class_is_unclear() {
    let own_new = "class K(ABC):\n    def __new__(cls):\n        return object()\n\n";
    let cases = [
        ("its own __new__", own_new),
        ("another metaclass", "class K(metaclass=Other):\n"),
        ("another metaclass and ABC", "class K(ABC, metaclass=Other):\n"),
        ("no ABC", "class K:\n"),
        ("decorated", "@register\nclass K(ABC):\n"),
    ];
    for (name, head) in cases {
        assert_silent(name, &[class(head, NEW)]);
    }
}

#[test]
fn silent_when_the_calling_side_sets_the_method() {
    let gap = "\n    a = 1\n    b = 2\n    c = 3\n";
    let [plain, made] = [F, ABSTRACT_F].map(|f| format!("{HEAD}{f}{gap}"));
    let mut file = both(&plain, &made, NEW);
    file.b = text(&format!("{plain}    f = helper\n"), NEW);
    for (side, found) in merge_all("set in the body", &[file]) {
        // Other checks may have something to say about two `f`.
        let missing = found.iter().find(|f| f.kind == FindingKind::MissingField);
        assert_eq!(missing, None, "{side:?}");
    }
}

#[test]
fn silent_when_something_else_binds_the_name() {
    let cases = [
        ("a parameter", "def z(K):\n    return K().f()\n"),
        ("a local", "def z():\n    K = other\n    return K().f()\n"),
        ("a second class", "def z():\n    class K:\n        pass\n\n    return K()\n"),
        ("a second top-level class", "class K:\n    pass\n\n\nk = K()\n"),
        ("a local import", "def z():\n    from b import K\n\n    return K().f()\n"),
        ("wrapped", "K = wrap(K)\n\n\ndef z():\n    return K().f()\n"),
    ];
    for (name, new) in cases {
        assert_silent(name, &[calls(new)]);
    }
}

#[test]
fn silent_when_the_merge_did_not_break_it() {
    let [plain, made] = [F, ABSTRACT_F].map(|f| format!("{HEAD}{f}"));
    let files = [
        by_a("a.py", &text(&plain, Z), &text(&made, NEW)),
        by_b("z.py", "x = 1\n", "x = 2\n"),
    ];
    assert_silent("one side did both", &files);

    let files = [
        by_b("a.py", &text(&made, Z), &text(&made, NEW)),
        by_a("z.py", "x = 1\n", "x = 2\n"),
    ];
    assert_silent("abstract in base", &files);

    let more = format!("{NEW}\n\nn = 1\n");
    let mut file = calls(&more);
    file.base = text(&plain, NEW);
    file.a = text(&made, NEW);
    assert_silent("the call is in base", &[file]);

    let guarded = "def z():\n    try:\n        return K().f()\n    except TypeError:\n        return 0\n";
    let mut file = calls(NEW);
    file.base = text(&plain, guarded);
    file.a = text(&made, guarded);
    assert_silent("the call was in a try", &[file]);

    let mut file = calls(NEW);
    file.a = text(&format!("{made}\n\nk = K()\n"), Z);
    assert_silent("the abstract side adds a call too", &[file]);

    let broken = format!("K()\n\n\n{BROKEN}");
    let files = [calls(NEW), by_a("v.py", "V = 0\n", &broken)];
    assert_silent("a file that can't be read", &files);
}
