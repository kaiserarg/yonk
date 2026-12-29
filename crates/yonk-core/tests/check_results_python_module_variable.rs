//! Bead yonk-1lp83.341: one side makes a Python function `f` of module `a`
//! return three values instead of two, the other adds `r = a.f()` and then
//! `x, y = r` to a file that also gives the module another name (`Z = a`). Git
//! merges both cleanly and the result raises a `ValueError`. Every case checks
//! git's own merged text, with the changing side on either side. Files without
//! such a `Z` are in `check_results_python_indirect.rs`.

use std::fs;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::parse::parse_entities;
use yonk_core::Language;

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// Keeps the two sides' hunks apart.
const PADS: &str = "

def pad1():
    one()
    two()


def pad2():
    three()
";

const TWO: &str = "def f():\n    return 1, 2\n";
const THREE: &str = "def f():\n    return 1, 2, 3\n";
/// How every `b.py` starts.
const HEAD: &str = "import a\n\nZ = a\n";
const BODY: &str = "r = a.f()\n    x, y = r";
const R: &str = "`x, y = r`";

/// `git merge-file -p`, which must merge cleanly.
fn git_merge(base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "yonk-results-python-module-variable-{}-{}",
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

/// The file with the function: `before` becomes `after` on one side, the other
/// appends `added`.
fn declares(path: &'static str, before: &str, after: &str, added: &str) -> File {
    file(
        path,
        &format!("{before}{PADS}"),
        &format!("{after}{PADS}"),
        &format!("{before}{PADS}{added}"),
    )
}

/// A file that starts with `head`, to which only the calling side adds `added`.
fn user(path: &'static str, head: &str, added: &str) -> File {
    declares(path, head, head, added)
}

/// `a.py`, whose `f` returns three values instead of two.
fn home() -> File {
    declares("a.py", TWO, THREE, "")
}

/// A function with the statement `body`.
fn caller(body: &str) -> String {
    format!("\n\ndef use(d, g):\n    {body}\n")
}

/// `a.py`, and a `b.py` that starts with `HEAD` and gets a function with `body`.
fn using(body: &str) -> [File; 2] {
    [home(), user("b.py", HEAD, &caller(body))]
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

/// Exactly one finding in `path`, for `f` and the statement `added`, in both
/// orders.
fn assert_broken(what: &str, files: &[File], path: &str, added: &str) {
    for side in SIDES {
        let found = check_files(files, side);
        assert_eq!(found.len(), 1, "{what} ({side:?}): {found:?}");
        let f = &found[0];
        // Any kind but `BothEdited` makes `yonk check` exit 2.
        assert_eq!(f.kind, FindingKind::ArityMismatch, "{what}");
        assert_eq!(f.symbol, "f", "{what}");
        assert_eq!(f.side, Some(side), "{what}");
        assert_eq!(f.path.as_deref(), Some(path), "{what}");
        let (made, other) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let message = format!("{made} made `f` return 3 values, but {other} added {added}");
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

#[test]
fn the_smallest_case_is_reported_once() {
    let main = "import a\n\nZ = a\n";
    let calls = "import a\n\nZ = a\n\n\ndef g():\n    r = a.f()\n    x, y = r\n    return x\n\n\ng()\n";
    let files = [
        file("a.py", TWO, THREE, TWO),
        file("main.py", main, main, calls),
    ];
    assert_broken("py-results-for", &files, "main.py", R);
}

#[test]
fn a_module_with_another_name_is_followed() {
    for (body, added) in [
        (BODY, R),
        ("x, y = a.f()", "`x, y = a.f()`"),
        ("Z.g()\n    r = a.f()\n    x, y = r", R),
        ("r = a.f()\n    try:\n        x, y = r\n    except KeyError:\n        pass", R),
    ] {
        assert_broken(body, &using(body), "b.py", added);
    }
    for (head, added) in [
        (HEAD, "\n\nr = a.f()\nx, y = r\n".to_string()),
        ("import a as m\n\nZ = m\n", caller("r = m.f()\n    x, y = r")),
        ("import a\n", caller("m = a\n    r = a.f()\n    x, y = r")),
        // The side that adds the call adds the name too.
        ("import a\n", format!("\n\nZ = a\n{}", caller(BODY))),
        ("import a\n\nZ: object = a\n", caller(BODY)),
        ("import a\n\nZ = a\nY = a\n", caller(BODY)),
    ] {
        let files = [home(), user("b.py", head, &added)];
        assert_broken(&format!("{head}{added}"), &files, "b.py", R);
    }
    let files = [
        declares("p/a.py", TWO, THREE, ""),
        user("b.py", "import p.a\n\nZ = p\n", &caller("r = p.a.f()\n    x, y = r")),
    ];
    assert_broken("package", &files, "b.py", R);
}

#[test]
fn a_variable_that_may_be_something_else_is_silent() {
    for body in [
        "r = a.f()\n    r = d\n    x, y = r",
        "r = d\n    r = a.f()\n    x, y = r",
        "r = a.f()\n    r += (1,)\n    x, y = r",
        "r = a.f()\n    del r\n    x, y = r",
        "r = a.f()\n    print(r)\n    x, y = r",
        "if d:\n        r = a.f()\n    x, y = r",
        // Starred targets.
        "r = a.f()\n    x, *y = r",
        "r = a.f()\n    x, y, *z = r",
        // The error may be expected.
        "r = a.f()\n    try:\n        x, y = r\n    except ValueError:\n        pass",
        "r = a.f()\n    try:\n        x, y = r\n    except:\n        pass",
    ] {
        assert_silent(body, &using(body));
    }
}

#[test]
fn a_function_without_one_certain_result_is_silent() {
    let def = |body: &str| format!("def f(d=0):\n    {body}\n");
    let paths = "if d:\n        return 1\n    return 1, 2";
    for (what, old, new) in [
        ("other counts per path", def(paths), def(&format!("{paths}, 3"))),
        (
            "other counts per path now",
            def("return 1, 2"),
            def("if d:\n        return 1, 2\n    return 1, 2, 3"),
        ),
        ("unknown now", def("return 1, 2"), def("return g()")),
        ("unknown before", def("return g()"), def("return 1, 2, 3")),
        ("generator", def("yield 1\n    return 1, 2"), def("yield 1\n    return 1, 2, 3")),
        ("decorated", format!("@pair\n{TWO}"), format!("@pair\n{THREE}")),
    ] {
        let files = [
            declares("a.py", &old, &new, ""),
            user("b.py", HEAD, &caller(BODY)),
        ];
        assert_silent(what, &files);
    }
}

#[test]
fn a_merge_that_breaks_nothing_new_is_silent() {
    let head = format!("{HEAD}{PADS}");
    let calls = format!("{head}{}", caller(BODY));
    let more = format!("import os\n{calls}");
    for (what, b) in [
        ("only the changing side", file("b.py", &head, &calls, &head)),
        ("both sides", file("b.py", &head, &calls, &calls)),
        ("an old use", file("b.py", &calls, &calls, &calls)),
        ("an old use, edited file", file("b.py", &calls, &calls, &more)),
    ] {
        assert_silent(what, &[home(), b]);
    }
    let files = [
        file("a.py", TWO, THREE, TWO),
        file("b.py", &head, &calls, &head),
        user("c.py", "import os\n", "\n\nos.getcwd()\n"),
    ];
    assert_silent("one side did both", &files);
    let moved = [
        home(),
        file("b.py", &calls, &calls, &head),
        file("c.py", "", "", &calls),
    ];
    assert_silent("moved", &moved);
    // The old use only became certain.
    for old in ["wrap(a)", "Z = wrap(a)", "Z = Y = a"] {
        let old = calls.replacen("Z = a", old, 1);
        assert_silent(&old, &[home(), file("b.py", &old, &old, &calls)]);
    }
    // The old use went through the other name.
    let old = calls.replace("a.f()", "Z.f()");
    assert_silent(&old, &[home(), file("b.py", &old, &old, &calls)]);
}

#[test]
fn a_module_that_may_be_changed_is_silent() {
    for more in [
        "wrap(Z)",
        "wrap(a)",
        "Y = Z",
        "Z = other",
        "a = other",
        "Z.f = fake",
        "Z.g = 1",
        "del Z.g",
        "setattr(Z, 'f', fake)",
        "def other(Z):\n    pass",
        "def other():\n    global Z\n    Z = 1",
        "def other():\n    return Z",
        "import z as Z",
        "from z import Z",
        "for Z in []:\n    pass",
    ] {
        let head = format!("{HEAD}{more}\n");
        assert_silent(more, &[home(), user("b.py", &head, &caller(BODY))]);
        // Added by the calling side.
        let added = format!("\n\n{more}\n{}", caller(BODY));
        assert_silent(more, &[home(), user("b.py", HEAD, &added)]);
    }
    for bind in [
        "Z = Y = a",
        "class C:\n    Z = a",
        "d.Z = a",
        "d['Z'] = a",
        "Z, Y = a, 1",
        "Z = a if d else b",
        "Z = [a]",
        "Z += a",
        "(Z := a)",
    ] {
        let head = format!("import a\n\n{bind}\n");
        assert_silent(bind, &[home(), user("b.py", &head, &caller(BODY))]);
    }
    let body = "r = Z.f()\n    x, y = r";
    assert_silent(body, &using(body));
}

#[test]
fn odd_input_gives_no_finding_and_no_panic() {
    let files = using(BODY);
    for side in SIDES {
        let sides = [files[0].sides(side), files[1].sides(side)];
        let texts = [0, 1].map(|i| {
            let (ours, theirs, merged) = &sides[i];
            [&files[i].base, *ours, *theirs, merged].map(str::to_string)
        });
        let run = |texts: &[[String; 4]; 2]| {
            let versions = [0, 1].map(|i| FileVersions {
                path: files[i].path,
                base: &texts[i][0],
                ours: &texts[i][1],
                theirs: &texts[i][2],
                merged: &texts[i][3],
            });
            let found = check_merge(&versions);
            let of_kind = |f: &&Finding| f.kind == FindingKind::ArityMismatch;
            found.iter().filter(of_kind).count()
        };
        assert_eq!(run(&texts), 1);
        for i in 0..2 {
            for v in 0..4 {
                let mut broken = texts.clone();
                broken[i][v].push_str("(((");
                assert_eq!(run(&broken), 0, "{side:?}: file {i}, version {v}");
                // Without the caller in base or on the changing side, its call
                // is still new.
                broken[i][v].clear();
                let changing = if side == MergeSide::Ours { 1 } else { 2 };
                let expected = usize::from(i == 1 && (v == 0 || v == changing));
                assert_eq!(run(&broken), expected, "{side:?}: file {i}, version {v}");
            }
        }
        assert_eq!(run(&Default::default()), 0);
    }
}
