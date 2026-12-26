//! An override of `run` that one side adds with the old parameters, after the
//! other side changed them together with a `self.run(..)` in the base class
//! (bead yonk-1lp83.328). Git merges these clean.
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::{parse::parse_entities, Language};

/// Git's line merge of the three texts, which must be clean.
fn git_merge(name: &str, base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("yonk-impls-py-hooksig-{}-{id}", std::process::id()));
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

/// A file of a merge: its path, its base text, and what the side that
/// changes the parameters (`a`) and the other side (`b`) make of it.
struct File {
    path: &'static str,
    base: String,
    a: String,
    b: String,
}

/// A file that only the side changing the parameters changes.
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


const BROKEN: &str = "def broken(:\n";
const OLD_K: &str = "class K:\n    def go(self):\n        return self.run(1)\n\n    def run(self, x):\n        return x\n";
const NEW_K: &str = "class K:\n    def go(self):\n        return self.run(1, 2)\n\n    def run(self, x, y):\n        return x + y\n";
const OLD_U: &str = "Z = 1\n";
const NEW_U: &str = "from a import K\n\nZ = 1\n\n\nclass S(K):\n    def run(self, x):\n        return x * 2\n\n\nprint(S().go())\n";

/// `text` with `from`, which it must have, replaced.
fn swap(text: &str, from: &str, to: &str) -> String {
    assert!(text.contains(from), "no {from:?} in {text}");
    text.replace(from, to)
}

fn new_k() -> File {
    by_a("a.py", OLD_K, NEW_K)
}

fn new_u() -> File {
    by_b("u.py", OLD_U, NEW_U)
}

/// `a.py` with `from` replaced on both sides of the change.
fn k_with(from: &str, to: &str) -> File {
    by_a("a.py", &swap(OLD_K, from, to), &swap(NEW_K, from, to))
}

/// `a.py` with `from` replaced in the changed text only.
fn new_k_with(from: &str, to: &str) -> File {
    by_a("a.py", OLD_K, &swap(NEW_K, from, to))
}

fn u_with(from: &str, to: &str) -> File {
    by_b("u.py", OLD_U, &swap(NEW_U, from, to))
}

/// A file with `text` in every version, to which the `a` side adds a line.
fn also(path: &'static str, text: &str) -> File {
    by_a(path, text, &format!("{text}\nzzz = 1\n"))
}

/// One finding, about `S.run` in `path`, that says the base `place` (`K.run`,
/// and its file) is called `at` some lines.
fn assert_misfit(name: &str, path: &str, place: &str, at: &str, files: &[File]) {
    for (side, found) in merge_all(name, files) {
        let (a, b) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let [f] = found.as_slice() else {
            panic!("{name}, {side:?}: {found:?}");
        };
        // `yonk check` exits 2 for every kind but `BothEdited`.
        assert_eq!(f.kind, FindingKind::ArityMismatch, "{name}");
        assert_eq!(f.path.as_deref(), Some(path), "{name}");
        assert_eq!((f.symbol.as_str(), f.side), ("S.run", Some(side)), "{name}");
        let fails = match at.contains("lines") {
            true => "calls raise",
            false => "call raises",
        };
        let want = format!(
            "{a} changed the parameters of {place} and calls `self.run(..)` with them in {at}, \
             but {b} added `S.run`, which doesn't take those arguments, so the {fails} a TypeError"
        );
        assert_eq!(f.message, want, "{name}");
    }
}

/// [`assert_misfit`] for a `K` in `a.py`, an `S` in `u.py` and a call in line 3.
fn assert_usual(name: &str, files: &[File]) {
    assert_misfit(name, "u.py", "`K.run` (in a.py)", "`K.go` at line 3", files);
}

#[test]
fn py_override_hook() {
    assert_usual("py-override-hook", &[new_k(), new_u()]);
}

#[test]
fn py_hook_same_keyword() {
    let old = swap(OLD_K, "self.run(1)", "self.run(x=1)");
    let new = "class K:\n    def go(self):\n        return self.run(size=1)\n\n    def run(self, size):\n        return size\n";
    let files = [by_a("a.py", &old, new), new_u()];
    assert_usual("py-hook-same-keyword", &files);
}

#[test]
fn reports_other_ways_to_the_base() {
    let module = swap(&swap(NEW_U, "from a import K", "import a"), "S(K)", "S(a.K)");
    assert_usual("import a", &[new_k(), by_b("u.py", OLD_U, &module)]);
    let files = [new_k(), u_with("class S(K):", "class M(K):\n    pass\n\n\nclass S(M):")];
    assert_usual("indirect", &files);
    // Between the two changes, so that git sees two hunks.
    let gap = "\n\nA = 1\nB = 2\nC = 3\n";
    let sub = "\n\nclass S(K):\n    def run(self, x):\n        return x * 2\n\n\nprint(S().go())\n";
    let file = File {
        path: "a.py",
        base: format!("{OLD_K}{gap}"),
        a: format!("{NEW_K}{gap}"),
        b: format!("{OLD_K}{gap}{sub}"),
    };
    assert_misfit("one file", "a.py", "`K.run`", "`K.go` at line 3", &[file]);
    let old = "from a import K\n\n\nclass S(K):\n    pass\n\n\nprint(S().go())\n";
    let new = swap(old, "    pass\n", "    def run(self, x):\n        return x * 2\n");
    let files = [new_k(), by_b("u.py", old, &new)];
    assert_usual("a class that was there", &files);
}

#[test]
fn reports_each_kind_of_parameter() {
    let cases = [
        ("keyword only", "self.run(1, y=2)", "self, x, *, y"),
        ("keyword", "self.run(1, y=2)", "self, x, y"),
        ("typed", "self.run(1, 2)", "self, x: int, y: int = 1"),
        ("open base", "self.run(1, 2)", "self, *args, **kwargs"),
        ("by position and name", "self.run(1, x=2)", "self, a, x"),
    ];
    for (name, call, params) in cases {
        let new = swap(&swap(NEW_K, "self.run(1, 2)", call), "self, x, y", params);
        assert_usual(name, &[by_a("a.py", OLD_K, &new), new_u()]);
    }
    let files = [
        new_k_with("self.run(1, 2)", "self.run(y=1, x=2)"),
        u_with("self, x)", "self, x, /)"),
    ];
    assert_usual("positional only", &files);
}

#[test]
fn one_finding_for_all_the_calls() {
    let twice = "self.run(1, 2) + 1\n\n    def stop(self):\n        return self.run(3, 4)";
    let files = [new_k_with("self.run(1, 2)", twice), new_u()];
    assert_misfit(
        "two callers",
        "u.py",
        "`K.run` (in a.py)",
        "`K.go`, `K.stop` at lines 3, 6",
        &files,
    );
}

#[test]
fn silent_when_the_override_takes_the_call() {
    for params in [
        "self, *args",
        "self, x, *args",
        "self, x, **kwargs",
        "self, x, y=2",
        "*args",
    ] {
        assert_silent(params, &[new_k(), u_with("self, x)", &format!("{params})"))]);
    }
    let files = [
        new_k_with("self.run(1, 2)", "self.run(1, y=2)"),
        u_with("self, x)", "self, x, **kwargs)"),
    ];
    assert_silent("a keyword for **kwargs", &files);
    let files = [
        new_k_with("self.run(1, 2)", "self.run(1, y=2)"),
        u_with("self, x)", "self, x, *, y=2)"),
    ];
    assert_silent("a keyword-only default", &files);
}

#[test]
fn silent_without_a_failing_call() {
    let files = [
        by_a("a.py", OLD_K, &swap(&swap(NEW_K, "(1, 2)", "(1)"), "x, y", "x, y=2")),
        new_u(),
    ];
    assert_silent("only the parameters changed", &files);
    for call in ["0", "other.run(1, 2)", "self.run(*z)", "self.run(1, **z)"] {
        let files = [new_k_with("self.run(1, 2)", call), new_u()];
        assert_silent(call, &files);
    }
    let files = [new_k_with("self.run(1, 2)", "self.run(1, 2, 3)"), new_u()];
    assert_silent("the base can't take it either", &files);
}

#[test]
fn silent_for_decorated_methods() {
    for mark in ["@staticmethod", "@classmethod", "@overload", "@logged"] {
        let to = format!("    {mark}\n    def run(");
        let files = [new_k(), u_with("    def run(", &to)];
        assert_silent(&format!("{mark} S.run"), &files);
        let files = [k_with("    def run(", &to), new_u()];
        assert_silent(&format!("{mark} K.run"), &files);
        let files = [
            k_with("    def go(", &format!("    {mark}\n    def go(")),
            new_u(),
        ];
        assert_silent(&format!("{mark} K.go"), &files);
    }
}

#[test]
fn silent_when_the_base_may_be_another_class() {
    let cases = [
        ("another module", "from a import K", "from b import K"),
        ("star import", "from a import K", "from a import *"),
        ("bound twice", "from a import K", "from a import K\nfrom b import K"),
        ("assigned", "Z = 1", "Z = 1\nK = Z"),
        ("its own", "from a import K", "class K:\n    pass"),
        ("no base", "S(K)", "S"),
    ];
    for (name, from, to) in cases {
        assert_silent(name, &[new_k(), u_with(from, to)]);
    }
    let files = [new_k(), also("b.py", OLD_K), u_with("from a", "from b")];
    assert_silent("a class of the same name", &files);
}

#[test]
fn silent_when_the_caller_is_replaced() {
    let go = "    def go(self):\n        return 0\n";
    let files = [new_k(), u_with("class S(K):\n", &format!("class S(K):\n{go}\n"))];
    assert_silent("S overrides go", &files);
    let middle = format!("class M(K):\n{go}\n\nclass S(M):");
    assert_silent("M overrides go", &[new_k(), u_with("class S(K):", &middle)]);
}

#[test]
fn silent_when_the_merge_did_not_break_it() {
    let files = [by_a("a.py", OLD_K, NEW_K), by_a("u.py", OLD_U, NEW_U)];
    assert_silent("one side did both", &files);
    let other = by_b("z.py", "x = 1\n", "x = 2\n");
    let files = [new_k(), by_a("u.py", OLD_U, NEW_U), other];
    assert_silent("one side did both, the other something else", &files);
    let files = [new_k(), new_u(), by_a("v.py", "V = 0\n", NEW_U)];
    assert_silent("S.run is on the changing side too", &files);
    let more = format!("{NEW_U}\n\ny = 1\n");
    assert_silent("S.run was in base", &[new_k(), by_b("u.py", NEW_U, &more)]);
    let old = swap(NEW_U, "S", "R");
    assert_silent("a new name", &[new_k(), by_b("u.py", &old, NEW_U)]);
    let files = [k_with("class K:", "class K:\n    def up(self):\n        return self.run()\n"), new_u()];
    assert_silent("a call that misfits already", &files);
}

#[test]
fn silent_when_the_call_may_be_there_to_fail() {
    let cases = [
        ("try", "        try:\n            return self.run(1, 2)\n        except TypeError:\n            return 0\n"),
        ("raises", "        with raises(TypeError):\n            self.run(1, 2)\n"),
        ("lambda", "        return lambda: self.run(1, 2)\n"),
        ("nested def", "        def f():\n            return self.run(1, 2)\n\n        return f\n"),
        ("isinstance", "        if isinstance(self, T):\n            return 0\n        return self.run(1, 2)\n"),
        ("two forms", "        if self.old:\n            return self.run(1)\n        return self.run(1, 2)\n"),
        ("a value", "        f = self.run\n        return self.run(1, 2)\n"),
        ("self is set", "        self = z\n        return self.run(1, 2)\n"),
        ("self is set inside", "        if (self := z):\n            return self.run(1, 2)\n"),
    ];
    for (name, body) in cases {
        // Without a default, a call with one argument doesn't fit `K.run`.
        let new = swap(NEW_K, "self, x, y)", "self, x, y=2)");
        let new = swap(&new, "        return self.run(1, 2)\n", body);
        assert_silent(name, &[by_a("a.py", OLD_K, &new), new_u()]);
    }
    for text in ["# TypeError\n", "# xfail\n", "# expectedFailure\n"] {
        let files = [new_k(), u_with("print(", &format!("{text}print("))];
        assert_silent(text, &files);
    }
}

#[test]
fn silent_when_a_method_may_be_replaced() {
    for more in [
        "S.run = f",
        "S.go = f",
        "S.x, S.run = f",
        "setattr(S, \"run\", f)",
        "patch(\"u.S.run\", f)",
        "del S.run",
    ] {
        let files = [new_k(), u_with("print(", &format!("{more}\nprint("))];
        assert_silent(more, &files);
        let files = [new_k(), new_u(), also("t.py", &format!("{more}\n"))];
        assert_silent(&format!("{more}, elsewhere"), &files);
    }
    let files = [new_k(), u_with("        return x * 2\n", "        return x * 2\n\n    run = f\n")];
    assert_silent("bound twice in S", &files);
    let hook = "    def __getattribute__(self, name):\n        return f\n\n";
    let files = [new_k(), u_with("    def run(", &format!("{hook}    def run("))];
    assert_silent("__getattribute__", &files);
    let broken = format!("S.run = f\n\n\n{BROKEN}");
    let files = [new_k(), new_u(), also("t.py", &broken)];
    assert_silent("a file that can't be read", &files);
}

#[test]
fn a_file_that_only_names_the_method_is_no_doubt() {
    let broken = format!("x.run()\n\n\n{BROKEN}");
    assert_usual("broken", &[new_k(), new_u(), also("t.py", &broken)]);
    assert_usual("a call", &[new_k(), new_u(), also("t.py", "x.run()\n")]);
}

#[test]
fn silent_for_a_private_name() {
    let old = swap(OLD_K, "run", "__run");
    let files = [by_a("a.py", &old, &swap(NEW_K, "run", "__run")), u_with("run", "__run")];
    assert_silent("mangled", &files);
    let old = swap(OLD_K, "run", "_run");
    let files = [by_a("a.py", &old, &swap(NEW_K, "run", "_run")), u_with("run", "_run")];
    for (side, found) in merge_all("one underscore", &files) {
        assert_eq!(found.len(), 1, "{side:?}: {found:?}");
    }
}

#[test]
fn silent_when_the_class_is_never_created() {
    assert_silent("no S()", &[new_k(), u_with("print(S().go())", "print(S)")]);
    let test = "try:\n    S()\nexcept ValueError:\n    pass";
    assert_silent("in a try", &[new_k(), u_with("print(S().go())", test)]);
}
