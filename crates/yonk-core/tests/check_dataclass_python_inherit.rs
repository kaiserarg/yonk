//! A Python dataclass `Q(P)` with a field that has no default, added by one
//! side while the other side gives a field of `P` a default (bead
//! yonk-1lp83.196). Git merges these clean, and Python then raises
//! `TypeError: non-default argument follows default argument` on import.
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::{parse::parse_entities, Language};

/// Git's line merge of the three texts, which must be clean.
fn git_merge(name: &str, [base, ours, theirs]: [&str; 3]) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("yonk-dataclass-inherit-{}-{id}", std::process::id()));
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

/// A file as [base, the side that changes the class, the other side].
type File<'a> = (&'a str, [&'a str; 3]);

/// The findings of `check_merge` on git's merge, with each side as the one
/// that changes the class.
fn findings(name: &str, files: &[File]) -> [(MergeSide, Vec<Finding>); 2] {
    [MergeSide::Ours, MergeSide::Theirs].map(|side| {
        let texts: Vec<(&str, [&str; 3], String)> = files
            .iter()
            .map(|&(path, [base, changer, other])| {
                let texts = match side {
                    MergeSide::Ours => [base, changer, other],
                    MergeSide::Theirs => [base, other, changer],
                };
                (path, texts, git_merge(name, texts))
            })
            .collect();
        let versions: Vec<FileVersions> = texts
            .iter()
            .map(|(path, [base, ours, theirs], merged)| FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            })
            .collect();
        for f in &versions {
            for src in [f.base, f.ours, f.theirs, f.merged] {
                let parsed = parse_entities(Language::Python, src);
                assert!(parsed.is_ok(), "{name}: {parsed:?}\n{src}");
            }
        }
        (side, check_merge(&versions))
    })
}

/// The finding for the class `symbol` in `path`. Any kind but `BothEdited`
/// makes `yonk check` exit 2.
fn finding(side: MergeSide, path: &str, symbol: &str, message: &str) -> Finding {
    let (this, other) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: Some(path.into()),
        kind: FindingKind::MissingField,
        symbol: symbol.into(),
        side: Some(side),
        message: format!("{this} {}", message.replace("{other}", other)),
    }
}

/// One finding for `Q` in `path`, with this message after the name of the side
/// that changed `P`; `{other}` is the side that added `Q`.
fn reports(name: &str, files: &[File], path: &str, message: &str) {
    for (side, found) in findings(name, files) {
        assert_eq!(found, [finding(side, path, "Q", message)], "{name}, {side:?}");
    }
}

fn silent(name: &str, files: &[File]) {
    for (side, found) in findings(name, files) {
        assert_eq!(found, [], "{name}, {side:?}");
    }
}

/// The imports of a file with this code. `KW_ONLY` is there only when it is
/// used, for the check skips a class whose file mentioned it in base.
fn imports(code: &str) -> String {
    let marker = if code.contains("KW_ONLY") { "KW_ONLY, " } else { "" };
    format!(
        "from dataclasses import {marker}dataclass, field\nfrom typing import ClassVar, NamedTuple\n"
    )
}

const DEFAULT: &str =
    "gave the field `x` of `P` a default, but {other} added the dataclass `Q(P)` with the field `y` without a default";

/// `a.py` with this class.
fn home(class: &str) -> String {
    format!("{}\n\n{class}", imports(class))
}

/// `b.py` with this code after its imports.
fn sub(code: &str) -> String {
    format!("{}from a import P\n\n\n{code}", imports(code))
}

const P: &str = "@dataclass\nclass P:\n    x: int\n";
const P0: &str = "@dataclass\nclass P:\n    x: int = 0\n";
const Q: &str = "@dataclass\nclass Q(P):\n    y: int\n";

/// One side turns `old` into `new` in `a.py`, the other adds `q` to `b.py`.
fn with_case(old: &str, new: &str, q: &str, test: impl Fn(&[File])) {
    let (old, new, before, after) = (home(old), home(new), sub(""), sub(q));
    test(&[
        ("a.py", [&old, &new, &old]),
        ("b.py", [&before, &before, &after]),
    ]);
}

#[test]
fn reports_the_beads_case() {
    let class = "from dataclasses import dataclass\n\n\n@dataclass\nclass P:\n    x: int";
    let (old, new) = (format!("{class}\n"), format!("{class} = 0\n"));
    let import = "from dataclasses import dataclass\nfrom a import P\n";
    let added = format!("{import}\n\n@dataclass\nclass Q(P):\n    y: int\n");
    let files = [
        ("a.py", [old.as_str(), &new, &old]),
        ("b.py", [import, import, &added]),
    ];
    reports("py-dataclass-default-order", &files, "b.py", DEFAULT);
}

#[rustfmt::skip]
#[test]
fn reports_other_ways_to_write_it() {
    let gained = "added the field `z` to `P` with a default, but {other} added the dataclass `Q(P)` with the field `y` without a default";
    let both = "gave the field `x` of `P` a default and added the field `z` to `P` with a default, but {other} added the dataclass `Q(P)` with the field `y` without a default";
    let two = "gave the field `x` of `P` a default, but {other} added the dataclass `Q(P)` with the fields `y`, `z` without a default";
    for (name, new, q, message) in [
        ("a new field", "@dataclass\nclass P:\n    x: int\n    z: int = 0\n", Q, gained),
        ("both changes", "@dataclass\nclass P:\n    x: int = 0\n    z: int = 0\n", Q, both),
        ("field(default)", "@dataclass\nclass P:\n    x: int = field(default=0)\n", Q, DEFAULT),
        ("field(default_factory)", "@dataclass\nclass P:\n    x: int = field(default_factory=list)\n", Q, DEFAULT),
        ("field() is no default", P0, "@dataclass\nclass Q(P):\n    y: int = field()\n", DEFAULT),
        ("two open fields", P0, "@dataclass\nclass Q(P):\n    y: int\n    z: int\n", two),
        ("arguments", P0, "@dataclass(frozen=False)\nclass Q(P):\n    y: int\n", DEFAULT),
        ("KW_ONLY after the field", P0, "@dataclass\nclass Q(P):\n    y: int\n    _: KW_ONLY\n    z: int\n", DEFAULT),
        ("a method", P0, "@dataclass\nclass Q(P):\n    y: int\n\n    def m(self):\n        return 1\n", DEFAULT),
    ] {
        with_case(P, new, q, |files| reports(name, files, "b.py", message));
    }
}

#[test]
fn reports_a_subclass_in_the_same_file() {
    let rest = "\n\nA = 1\nB = 2\nC = 3\nD = 4\n";
    let old = home(&format!("{P}{rest}"));
    let new = home(&format!("{P0}{rest}"));
    let added = home(&format!("{P}{rest}\n\n{Q}"));
    reports("same file", &[("a.py", [&old, &new, &added])], "a.py", DEFAULT);
}

#[test]
fn reports_a_base_in_a_package() {
    let (old, new) = (home(P), home(P0));
    let import = "from dataclasses import dataclass\nfrom p.a import P\n";
    let added = format!("{import}\n\n{Q}");
    let files = [
        ("p/a.py", [old.as_str(), &new, &old]),
        ("b.py", [import, import, &added]),
    ];
    reports("package", &files, "b.py", DEFAULT);
}

#[test]
fn reports_each_added_subclass() {
    let two = format!("{Q}\n\n{}", Q.replace("Q(P)", "R(P)"));
    with_case(P, P0, &two, |files| {
        for (side, found) in findings("two subclasses", files) {
            let want = ["Q", "R"]
                .map(|q| finding(side, "b.py", q, &DEFAULT.replace("Q(P)", &format!("{q}(P)"))));
            assert_eq!(found, want, "{side:?}");
        }
    });
}

#[rustfmt::skip]
#[test]
fn quiet_when_the_order_is_fine() {
    let kw = "@dataclass(kw_only=True)\nclass P:\n    x: int\n";
    let kw0 = "@dataclass(kw_only=True)\nclass P:\n    x: int = 0\n";
    for (name, old, new, q) in [
        ("kw_only=True on P in base", kw, kw0, Q),
        ("kw_only=True added to P", P, kw0, Q),
        ("kw_only=True on Q", P, P0, "@dataclass(kw_only=True)\nclass Q(P):\n    y: int\n"),
        ("KW_ONLY in P in base", "@dataclass\nclass P:\n    _: KW_ONLY\n    x: int\n", "@dataclass\nclass P:\n    _: KW_ONLY\n    x: int = 0\n", Q),
        ("KW_ONLY added to P", P, "@dataclass\nclass P:\n    _: KW_ONLY\n    x: int = 0\n", Q),
        ("KW_ONLY in Q", P, P0, "@dataclass\nclass Q(P):\n    _: KW_ONLY\n    y: int\n"),
        ("field(kw_only=True) in P", P, "@dataclass\nclass P:\n    x: int = field(default=0, kw_only=True)\n", Q),
        ("field(kw_only=True) in Q", P, P0, "@dataclass\nclass Q(P):\n    y: int = field(kw_only=True)\n"),
        ("field(init=False) in P", P, "@dataclass\nclass P:\n    x: int = field(default=0, init=False)\n", Q),
        ("field(init=False) in Q", P, P0, "@dataclass\nclass Q(P):\n    y: int = field(init=False)\n"),
        // Python raises here, for `x` inherits the default 0. It is left out on purpose.
        ("Q defines x again", P, P0, "@dataclass\nclass Q(P):\n    x: int\n    y: int\n"),
        ("Q defines x again, init=False", P, P0, "@dataclass\nclass Q(P):\n    x: int = field(init=False)\n    y: int\n"),
        ("no decorator on Q", P, P0, "class Q(P):\n    y: int\n"),
        ("init=False on Q", P, P0, "@dataclass(init=False)\nclass Q(P):\n    y: int\n"),
        ("y has a default", P, P0, "@dataclass\nclass Q(P):\n    y: int = 1\n"),
        ("y is a ClassVar", P, P0, "@dataclass\nclass Q(P):\n    y: ClassVar[int]\n"),
        ("Q has no field", P, P0, "@dataclass\nclass Q(P):\n    pass\n"),
        ("P binds y", "@dataclass\nclass P:\n    x: int\n\n    def y(self):\n        return 1\n", "@dataclass\nclass P:\n    x: int = 0\n\n    def y(self):\n        return 1\n", Q),
        ("NamedTuple", "class P(NamedTuple):\n    x: int\n", "class P(NamedTuple):\n    x: int = 0\n", Q),
    ] {
        with_case(old, new, q, |files| silent(name, files));
    }
}

#[rustfmt::skip]
#[test]
fn quiet_when_the_subclass_is_unclear() {
    for (name, q) in [
        ("own __init__", "@dataclass\nclass Q(P):\n    y: int\n\n    def __init__(self):\n        pass\n"),
        ("two bases", "class Mixin:\n    pass\n\n\n@dataclass\nclass Q(P, Mixin):\n    y: int\n"),
        ("a metaclass", "@dataclass\nclass Q(P, metaclass=M):\n    y: int\n"),
        ("a second decorator", "@final\n@dataclass\nclass Q(P):\n    y: int\n"),
        ("another decorator", "@frozen\nclass Q(P):\n    y: int\n"),
        ("P is bound again", "P = f(P)\n\n\n@dataclass\nclass Q(P):\n    y: int\n"),
        ("a star import", "from z import *\n\n\n@dataclass\nclass Q(P):\n    y: int\n"),
        ("setattr", "setattr(P, 'y', 1)\n\n\n@dataclass\nclass Q(P):\n    y: int\n"),
        ("not at the top", "def f():\n    @dataclass\n    class Q(P):\n        y: int\n"),
        ("in a try", "try:\n    @dataclass\n    class Q(P):\n        y: int\nexcept TypeError:\n    pass\n"),
        ("Q is bound again", "@dataclass\nclass Q(P):\n    y: int\n\n\nQ = f(Q)\n"),
        ("a field all classes have", "@dataclass\nclass Q(P):\n    __doc__: str\n"),
    ] {
        with_case(P, P0, q, |files| silent(name, files));
    }
    let (old, new) = (home(P), home(P0));
    let before = sub("").replace("from a import", "from z import");
    let after = format!("{before}{Q}");
    silent("P of another module", &[
        ("a.py", [&old, &new, &old]),
        ("b.py", [&before, &before, &after]),
    ]);
}

#[test]
fn quiet_when_the_merge_is_not_the_cause() {
    let (old, new) = (home(P), home(P0));
    let (none, q, q0) = (sub(""), sub(Q), sub(&Q.replace("y: int", "y: int = 1")));
    let two = home("@dataclass\nclass P:\n    x: int = 0\n    z: int = 0\n");
    let renamed = q.replace("Q(P)", "Q2(P)");
    for (name, a, b) in [
        ("one side only", [&old, &new, &old], [&none, &q, &none]),
        ("already a default", [&new, &two, &new], [&none, &none, &q]),
        ("Q in base", [&old, &new, &old], [&q, &q, &q]),
        ("Q in base, renamed", [&old, &new, &old], [&q, &q, &renamed]),
        ("both sides add Q", [&old, &new, &old], [&none, &q, &q]),
        ("a field added to an old Q", [&old, &new, &old], [&q0, &q0, &q]),
    ] {
        let files = [("a.py", a.map(String::as_str)), ("b.py", b.map(String::as_str))];
        silent(name, &files);
    }
    // The other side moved the class to another file.
    let files = [
        ("a.py", [old.as_str(), &new, &old]),
        ("b.py", [&q, &q, &none]),
        ("c.py", ["", "", &q]),
    ];
    silent("Q moved", &files);
}
