//! A constructor called through its module, `a.K(w=2)`, after the other side
//! renamed the keyword parameter, in a file that also gives the module a second
//! name with `Z = a` (bead yonk-1lp83.340). Git merges these clean. Files
//! without such a name are in `check_kwargs_python.rs`.
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::{parse::parse_entities, Language};

/// Git's line merge of the three texts, which must be clean.
fn git_merge(name: &str, base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    // Most files change on one side only.
    if ours == base {
        return theirs.to_string();
    }
    if theirs == base {
        return ours.to_string();
    }
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("yonk-kwargs-module-class-{}-{id}", std::process::id()));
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

/// A finding as (path, kind, symbol, side).
type Found = (Option<String>, FindingKind, String, Option<MergeSide>);

fn found(findings: &[Finding]) -> Vec<Found> {
    findings
        .iter()
        .map(|f| (f.path.clone(), f.kind, f.symbol.clone(), f.side))
        .collect()
}

fn mismatch(path: Option<&str>, symbol: &str, side: MergeSide) -> Found {
    let path = path.map(str::to_string);
    (path, FindingKind::ArityMismatch, symbol.into(), Some(side))
}

/// The findings for files given as (path, [base, changed, called]): the side
/// that changes the parameters is ours, then theirs.
fn merges(name: &str, files: &[(&str, [&str; 3])]) -> [(MergeSide, Vec<Finding>); 2] {
    let merged: Vec<String> = files
        .iter()
        .map(|(path, [base, changed, called])| git_merge(path, base, changed, called))
        .collect();
    for (src, path) in files
        .iter()
        .zip(&merged)
        .flat_map(|((path, v), m)| v.iter().copied().chain([m.as_str()]).map(move |s| (s, path)))
    {
        let parsed = parse_entities(Language::Python, src);
        assert!(parsed.is_ok(), "{name}: {path}: {parsed:?}\n{src}");
    }
    [MergeSide::Ours, MergeSide::Theirs].map(|side| {
        let versions: Vec<FileVersions> = files
            .iter()
            .zip(&merged)
            .map(|(&(path, [base, changed, called]), merged)| {
                let (ours, theirs) = match side {
                    MergeSide::Ours => (changed, called),
                    MergeSide::Theirs => (called, changed),
                };
                FileVersions {
                    path,
                    base,
                    ours,
                    theirs,
                    merged,
                }
            })
            .collect();
        (side, check_merge(&versions))
    })
}

/// No finding for files given as (path, [base, changed, called]).
fn quiet_merge(name: &str, files: &[(&str, [&str; 3])]) {
    for (side, findings) in merges(name, files) {
        assert_eq!(findings, [], "{name}, {side:?}");
    }
}

/// `s` with `from`, which it must have, replaced by `to`.
fn swap(s: &str, from: &str, to: &str) -> String {
    assert!(s.contains(from), "{from:?} is not in\n{s}");
    s.replace(from, to)
}

const A: [&str; 2] = [
    "class K:\n    def __init__(self, w=1):\n        self.w = w\n",
    "class K:\n    def __init__(self, width=1):\n        self.w = width\n",
];
/// The caller before and after the other side adds the call.
const U: &str = "import a\n\nZ = a\n";
const F: &str = "import a\n\nZ = a\n\n\ndef g():\n    return a.K(w=2)\n\n\ng()\n";

/// Exactly one finding, for `symbol` in `main.py`, when one side changes the
/// file at `path` and the other `main.py`, each given as [old, new].
fn reported(name: &str, symbol: &str, path: &str, a: [&str; 2], u: [&str; 2]) {
    let files = [(path, [a[0], a[1], a[0]]), ("main.py", [u[0], u[0], u[1]])];
    for (side, findings) in merges(name, &files) {
        assert_eq!(
            found(&findings),
            [mismatch(Some("main.py"), symbol, side)],
            "{name}, {side:?}\n{}\n{}",
            a[1],
            u[1]
        );
    }
}

fn quiet_with(name: &str, a: [&str; 2], u: [&str; 2], extra: &[(&str, &str)]) {
    let mut files = vec![
        ("a.py", [a[0], a[1], a[0]]),
        ("main.py", [u[0], u[0], u[1]]),
    ];
    files.extend(extra.iter().map(|&(path, text)| (path, [text; 3])));
    quiet_merge(name, &files);
}

/// No finding when `from` is replaced by `to` in both versions of the caller.
fn quiet_caller(from: &str, to: &str) {
    quiet_with(to, A, [&swap(U, from, to), &swap(F, from, to)], &[]);
}

#[test]
fn a_call_through_the_module_is_reported() {
    let files = [("a.py", [A[0], A[1], A[0]]), ("main.py", [U, U, F])];
    for (side, findings) in merges("py-kwargs-module-class", &files) {
        assert_eq!(
            found(&findings),
            [mismatch(Some("main.py"), "K", side)],
            "{side:?}"
        );
        let (changed, called) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        assert_eq!(
            findings[0].message,
            format!(
                "{changed} changed the parameters of `K`, but {called} added 1 call with \
                 keyword arguments it no longer accepts (`w`), and the merge kept it"
            )
        );
    }
}

#[test]
fn every_spelling_is_reported() {
    let both = |change: &dyn Fn(&str) -> String| [change(U), change(F)];
    let [u, f] = both(&|s| swap(s, "Z = a\n", "Y = 1\n"));
    reported("no second name", "K", "a.py", A, [&u, &f]);
    let [u, f] = both(&|s| swap(s, "Z = a\n", "Z = a\nY = a\n"));
    reported("two of them", "K", "a.py", A, [&u, &f]);
    for (import, path) in [
        ("import a as m", "a.py"),
        ("import pkg.a as m", "pkg/a.py"),
    ] {
        let [u, f] =
            both(&|s| swap(&swap(s, "import a", import), "Z = a", "Z = m").replace("a.K", "m.K"));
        reported(import, "K", path, A, [&u, &f]);
    }
    let function = [
        "def f(w=1):\n    return w\n",
        "def f(width=1):\n    return width\n",
    ];
    reported("a function", "f", "a.py", function, [U, &swap(F, "a.K", "a.f")]);
    let [u, f] = both(&|s| {
        swap(s, "import a\n", "import a\nimport functools\n")
            .replace("a.K(w=2)", "functools.partial(a.K, w=2)()")
    });
    reported("a partial", "K", "a.py", A, [&u, &f]);
}

/// The second name may arrive with the call.
#[test]
fn a_name_added_with_the_call_is_reported() {
    reported("added", "K", "a.py", A, ["import a\n", F]);
}

#[test]
fn quiet_when_the_class_is_unsure() {
    for (name, from, to) in [
        ("decorator", "class K:", "from x import deco\n\n\n@deco\nclass K:"),
        (
            "metaclass",
            "class K:",
            "class M(type):\n    pass\n\n\nclass K(metaclass=M):",
        ),
        (
            "__new__",
            "class K:\n",
            "class K:\n    def __new__(cls, **kw):\n        return 1\n\n",
        ),
        ("unknown base", "class K:", "from x import B\n\n\nclass K(B):"),
        ("kwargs", "=1)", "=1, **kwargs)"),
    ] {
        let [old, new] = A.map(|s| swap(s, from, to));
        quiet_with(name, [&old, &new], [U, F], &[]);
    }
}

#[test]
fn quiet_when_the_module_is_bound_twice() {
    for more in [
        "a = other",
        "import b as a",
        "from z import a",
        "def h(a):\n    return a",
        "def h():\n    a = make()\n    return a",
    ] {
        quiet_caller("Z = a\n", &format!("Z = a\n{more}\n"));
    }
    quiet_with("a parameter", A, [U, &swap(F, "def g()", "def g(a=1)")], &[]);
    quiet_with(
        "a local",
        A,
        [U, &swap(F, "    return", "    a = make()\n    return")],
        &[],
    );
}

#[test]
fn quiet_when_the_second_name_may_matter() {
    for more in [
        "Z.K = f",
        "use(Z)",
        "del Z",
        "Z = other",
        "def h():\n    global Z\n    Z = 1",
        "def h():\n    return Z.K(w=2)",
        "a.K = f",
        "use(a)",
    ] {
        quiet_caller("Z = a\n", &format!("Z = a\n{more}\n"));
    }
    for other in [
        "Y = Z = a",
        "Z = a, 1",
        "Z: object = a",
        "p.Z = a",
        "Z = [a]",
        "class C:\n    Z = a",
        "if X:\n    Z = a",
        "def h():\n    Z = a",
    ] {
        quiet_caller("Z = a", other);
    }
    let package = |s: &str| swap(&swap(s, "import a", "import pkg.a"), "Z = a", "Z = pkg");
    let [u, f] = [package(U), swap(&package(F), "a.K", "pkg.a.K")];
    let files = [
        ("pkg/a.py", [A[0], A[1], A[0]]),
        ("main.py", [u.as_str(), &u, &f]),
    ];
    quiet_merge("the package", &files);
    let extra = [("e.py", "import main\n\nmain.Z.K = f\n")];
    quiet_with("another file", A, [U, F], &extra);
}

#[test]
fn quiet_when_the_merge_did_not_break_the_call() {
    let [old, new] = A;
    let third = swap(new, "width", "depth");
    let quiet = |name: &str, a: [&str; 3], u: [&str; 3]| {
        quiet_merge(name, &[("a.py", a), ("main.py", u)]);
    };
    let more = format!("{F}V = 1\n");
    quiet("the changing side left it", [old, new, old], [F, F, &more]);
    quiet("broken in base", [new, &third, new], [F, F, &more]);
    quiet("the changing side has it too", [old, new, old], [U, F, F]);
    quiet("one side only", [old, new, old], [U, F, U]);
    quiet("both rename", [old, new, new], [U, U, F]);
    quiet("the calling side renames", [old, old, new], [U, U, F]);
    let wrong = swap(F, "w=2", "q=2");
    quiet("wrong in its own version", [old, new, old], [U, U, &wrong]);
    for fits in ["", "2"] {
        let call = swap(F, "w=2", fits);
        quiet("a call that fits", [old, new, old], [U, U, &call]);
    }
}

/// The changing side makes the same call through the second name.
#[test]
fn quiet_when_the_changing_side_calls_through_the_second_name() {
    let base = "import a\n\nZ = a\nP = 1\nQ = 2\nR = 3\n";
    let changed = swap(base, "Z = a\n", "Z = a\nZ.K(w=2)\n");
    let called = format!("{base}a.K(w=2)\n");
    let files = [
        ("a.py", [A[0], A[1], A[0]]),
        ("main.py", [base, &changed, &called]),
    ];
    quiet_merge("Z.K", &files);
    // Without that call it is reported.
    reported("control", "K", "a.py", A, [base, &called]);
}

#[test]
fn quiet_when_the_call_is_unsure() {
    for (name, from, to) in [
        ("double splat", "w=2", "**kw, w=2"),
        (
            "handled",
            "    return a.K(w=2)\n",
            "    try:\n        return a.K(w=2)\n    except TypeError:\n        return None\n",
        ),
    ] {
        quiet_with(name, A, [U, &swap(F, from, to)], &[]);
    }
}
