//! A Python keyword argument one side renames while the other side adds a
//! `functools.partial` of the function that passes it (bead yonk-1lp83.188).
//! Git merges these clean. Direct calls are in `check_kwargs_python.rs`.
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
    let dir = std::env::temp_dir().join(format!("yonk-kwargs-partial-{}-{id}", std::process::id()));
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

/// The findings when one side changes `a.py` and the other `u.py`, each as
/// [old, new], beside the unchanged `extra` files.
fn files_of(
    name: &str,
    [a, a_new]: [&str; 2],
    [u, u_new]: [&str; 2],
    extra: &[(&str, &str)],
) -> [(MergeSide, Vec<Finding>); 2] {
    let mut files = vec![("a.py", [a, a_new, a]), ("u.py", [u, u, u_new])];
    files.extend(extra.iter().map(|&(path, text)| (path, [text; 3])));
    merges(name, &files)
}

/// Exactly one finding, for `symbol` in `u.py`.
fn reported(name: &str, symbol: &str, a: [&str; 2], u: [&str; 2]) {
    for (side, findings) in files_of(name, a, u, &[]) {
        assert_eq!(
            found(&findings),
            [mismatch(Some("u.py"), symbol, side)],
            "{name}, {side:?}\n{}\n{}",
            a[1],
            u[1]
        );
    }
}

fn quiet_with(name: &str, a: [&str; 2], u: [&str; 2], extra: &[(&str, &str)]) {
    for (side, findings) in files_of(name, a, u, extra) {
        assert_eq!(findings, [], "{name}, {side:?}\n{}\n{}", a[1], u[1]);
    }
}

fn quiet(name: &str, a: [&str; 2], u: [&str; 2]) {
    quiet_with(name, a, u, &[]);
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
    "def run(width=1):\n    return width\n",
    "def run(size=1):\n    return size\n",
];
/// The caller before and after the other side adds the partial.
const U: &str = "from functools import partial\nfrom a import run\n";
const F: &str =
    "from functools import partial\nfrom a import run\n\nf = partial(run, width=2)\nf()\n";
/// The same through the modules.
const M: &str = "import functools\nimport a\n\nf = functools.partial(a.run, width=2)\nf()\n";

#[test]
fn a_partial_with_the_old_keyword_is_reported() {
    let files = [("a.py", [A[0], A[1], A[0]]), ("b.py", [U, U, F])];
    for (side, findings) in merges("py-partial-kw", &files) {
        assert_eq!(
            found(&findings),
            [mismatch(Some("b.py"), "run", side)],
            "{side:?}"
        );
        let (changed, called) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        assert_eq!(
            findings[0].message,
            format!(
                "{changed} changed the parameters of `run`, but {called} added 1 call with \
                 keyword arguments it no longer accepts (`width`), and the merge kept it"
            )
        );
    }
}

#[test]
fn every_spelling_is_reported() {
    let import = |module: &str| swap(F, "from functools import partial", module);
    let functools = swap(&import("import functools"), "partial(", "functools.partial(");
    let module = swap(&swap(F, "from a import run", "import a"), "(run", "(a.run");
    for (name, after) in [
        ("import functools", functools),
        ("through both modules", M.to_string()),
        ("through the module of run", module),
        ("beside another import", import("from functools import partial, wraps")),
        ("a comment first", swap(F, "(run", "(\n    # why\n    run")),
        ("as an argument", swap(F, "f = partial(run, width=2)\nf()", "print(partial(run, width=2)())")),
        ("called with more later", swap(F, "f()", "f(width=3)")),
    ] {
        let before = after.split("\n\n").next().unwrap().to_string() + "\n";
        reported(name, "run", A, [&before, &after]);
    }
}

#[test]
fn every_change_of_the_parameters_is_reported() {
    let class = [
        "class K:\n    def __init__(self, width=1):\n        self.w = width\n",
        "class K:\n    def __init__(self, size=1):\n        self.w = size\n",
    ];
    let [u, f] = [U, F].map(|s| swap(s, "run", "K"));
    reported("constructor", "K", class, [&u, &f]);
    let [u, f] = ["import functools\nimport a\n", M].map(|s| s.replace("a.run", "a.K"));
    reported("constructor through its module", "K", class, [&u, &f]);
    let removed = "def run():\n    return 1\n";
    reported("removed", "run", [A[0], removed], [U, F]);
    let only = "def run(width=1, /):\n    return width\n";
    reported("positional only", "run", [A[0], only], [U, F]);
    let two = [
        "def run(a, width=1):\n    return width\n",
        "def run(a, size=1):\n    return size\n",
    ];
    reported("argument left out", "run", two, [U, F]);
    let more = swap(F, "(run,", "(run, 1,");
    reported("positional and keyword", "run", two, [U, &more]);
}

#[test]
fn one_finding_for_each_file() {
    let direct = format!("{F}run(width=3)\n");
    for (side, findings) in files_of("two calls", A, [U, &direct], &[]) {
        assert_eq!(found(&findings), [mismatch(Some("u.py"), "run", side)]);
        assert!(findings[0].message.contains(" 2 calls "), "{findings:?}");
    }
    let file = |def: &str, tail: &str| {
        format!("from functools import partial\n\n\n{def}\n\nX = 1\nY = 2\nZ = 3\n{tail}")
    };
    let call = "\nf = partial(run, width=2)\n";
    let [base, changed, called] = [(A[0], ""), (A[1], ""), (A[0], call)].map(|(d, t)| file(d, t));
    let files = [("a.py", [base.as_str(), &changed, &called])];
    for (side, findings) in merges("one file", &files) {
        assert_eq!(found(&findings), [mismatch(Some("a.py"), "run", side)]);
    }
}

#[test]
fn quiet_when_partial_is_not_from_functools() {
    let import = "from functools import partial\n";
    for other in [
        "from x import partial\n",
        "from .functools import partial\n",
        "from x import *\n",
        "",
        "def partial(f, **kw):\n    return f\n",
        "from functools import partial\npartial = print\n",
        "from functools import partial\nfrom x import partial\n",
        "from functools import partial\nfrom x import other as partial\n",
        "from functools import partial\nfor partial in []:\n    pass\n",
        "from functools import partial\nimport functools\nfunctools.partial = print\n",
        "try:\n    from functools import partial\nexcept ImportError:\n    from x import partial\n",
        "if X:\n    from functools import partial\n",
    ] {
        quiet(other, A, [&swap(U, import, other), &swap(F, import, other)]);
    }
    let parameter = swap(
        F,
        "f = partial(run, width=2)\nf()",
        "def g(partial):\n    return partial(run, width=2)",
    );
    quiet("a parameter", A, [U, &parameter]);
    for other in [
        "import x as functools",
        "from x import functools",
        "import functools\nfunctools = X",
        "import functools\nfunctools.partial = X",
        "import x.functools",
    ] {
        let after = swap(M, "import functools", other);
        let before = after.split("\n\n").next().unwrap().to_string() + "\n";
        quiet(other, A, [&before, &after]);
    }
    for path in ["functools.py", "lib/functools.py"] {
        let extra = [(path, "def partial(f, **kw):\n    return f\n")];
        quiet_with(path, A, [U, F], &extra);
        let before = "import functools\nimport a\n";
        quiet_with(path, A, [before, M], &extra);
    }
}

#[test]
fn quiet_when_the_call_or_the_function_is_unsure() {
    let open = "def run(width=1, **kwargs):\n    return width\n";
    quiet("kwargs in both", [open, &swap(open, "width", "size")], [U, F]);
    let added = "def run(size=1, **kwargs):\n    return size\n";
    quiet("kwargs added", [A[0], added], [U, F]);
    let decorated = A.map(|s| format!("from x import deco\n\n\n@deco\n{s}"));
    quiet("decorated", [&decorated[0], &decorated[1]], [U, F]);
    let rebound = A.map(|s| format!("{s}\n\nrun = print\n"));
    quiet("rebound at home", [&rebound[0], &rebound[1]], [U, F]);
    for (name, from, to) in [
        ("splat", "width=2", "*X, width=2"),
        ("double splat", "width=2", "width=2, **X"),
        ("another function", "(run,", "(print, run,"),
        ("rebound", "\n\nf", "\nrun = print\n\nf"),
        (
            "handled where it is called",
            "\nf()\n",
            "\ntry:\n    f()\nexcept TypeError:\n    pass\n",
        ),
        ("setattr", "f()", "setattr(f, 'x', 1)"),
        ("patch", "f()", "patch(f)"),
        ("sys.modules", "f()", "print(sys.modules)"),
        ("a class", "f = partial(run, width=2)\nf()", "class C(run, width=2):\n    pass"),
    ] {
        quiet(name, A, [U, &swap(F, from, to)]);
    }
}

#[test]
fn quiet_when_only_arguments_are_missing() {
    let old = "def run(a, width=1):\n    return width\n";
    let more = "def run(a, b, width=1):\n    return width\n";
    quiet("new required parameter", [old, more], [U, F]);
    let renamed = "def run(b, width=1):\n    return width\n";
    quiet("another parameter renamed", [old, renamed], [U, F]);
}

#[test]
fn quiet_when_the_merge_did_not_break_the_call() {
    let [old, new] = A;
    let third = swap(new, "size", "depth");
    let more = format!("{F}V = 1\n");
    let quiet = |name: &str, a: [&str; 3], u: [&str; 3]| {
        quiet_merge(name, &[("a.py", a), ("u.py", u)]);
    };
    quiet("one side only", [old, new, old], [U, F, U]);
    quiet("both rename", [old, new, new], [U, U, F]);
    quiet("the calling side renames too", [old, old, new], [U, U, F]);
    quiet("broken in base", [new, &third, new], [F, F, &more]);
    quiet("the changing side left it", [old, new, old], [F, F, &more]);
    quiet("the changing side has it too", [old, new, old], [U, F, F]);
    let fits = swap(F, "width=2", "");
    quiet("a call that fits", [old, new, old], [U, U, &fits]);
}

/// The call was there, and broken by the changing side, in a form that is not
/// read; the other side only makes it readable.
#[test]
fn quiet_when_the_other_side_only_rewrites_the_call() {
    let alias = swap(
        &swap(F, "import partial", "import partial as p"),
        "= partial(",
        "= p(",
    );
    let module = swap(
        &swap(M, "import functools", "import functools as ft"),
        "functools.partial(",
        "ft.partial(",
    );
    let submit = swap(F, "partial(run", "pool.submit(run");
    for (before, after) in [(&alias, F), (&module, M), (&submit, F)] {
        quiet(before, A, [before, after]);
    }
}
