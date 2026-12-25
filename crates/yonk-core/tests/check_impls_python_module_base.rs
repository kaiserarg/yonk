//! A Python subclass of `k.I`, written through its module, that lacks the
//! abstract method the other side adds (bead yonk-1lp83.155). Git merges these
//! clean.
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::{parse::parse_entities, Language};

/// Git's line merge of the three texts, which must be clean.
fn git_merge(name: &str, base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("yonk-impls-py-mod-{}-{id}", std::process::id()));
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

/// One finding, about `T` in the file `path`, whose message names `method`.
fn assert_finds(name: &str, path: &str, method: &str, files: &[File]) {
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
        assert_eq!(f.path.as_deref(), Some(path), "{name}");
        assert_eq!((f.symbol.as_str(), f.side), ("T", Some(side)), "{name}");
        let want = format!(
            "{a} added abstract method {method}, but `T` in {b} doesn't define it, \
             so `T()` raises a TypeError"
        );
        assert_eq!(f.message, want, "{name}");
    }
}

fn assert_silent(name: &str, files: &[File]) {
    for (side, found) in merge_all(name, files) {
        assert_eq!(found, [], "{name}, {side:?}");
    }
}

const BROKEN: &str = "def broken(:\n";
const K: &str = "from abc import ABC, abstractmethod\n\n\nclass I(ABC):\n    @abstractmethod\n    def run(self): ...\n";
const STOP: &str = "\n    @abstractmethod\n    def stop(self): ...\n";
const MAIN: &str = "import k\n\n\ndef f():\n    return k.I\n\n\nf()\n";
const T: &str =
    "\n\nclass T(k.I):\n    def run(self):\n        return 1\n\n\nT().run()\n";

/// The file of `I`, to which one side adds the abstract method `stop`.
fn abc_file(path: &'static str) -> File {
    by_a(path, K, &format!("{K}{STOP}"))
}

/// A file with `head`, to which the other side adds `new`.
fn user(path: &'static str, head: &str, new: &str) -> File {
    by_b(path, head, &format!("{head}{new}"))
}

/// `main.py` with `head`, to which the other side adds `T` with the base `base`.
fn main_with(head: &str, base: &str) -> File {
    user("main.py", head, &t_of(base))
}

fn t_of(base: &str) -> String {
    T.replace("k.I", base)
}

/// A file with `text` in every version, to which the `a` side adds a line.
fn also(path: &'static str, text: &str) -> File {
    by_a(path, text, &format!("{text}\nzzz = 1\n"))
}

#[test]
fn py_abc_module() {
    let files = [abc_file("k.py"), user("main.py", MAIN, T)];
    assert_finds("py-abc-module", "main.py", "`I.stop` (in k.py)", &files);
}

#[test]
fn follows_a_base_written_through_its_module() {
    let cases = [
        ("import k as m", "k.py", "import k as m\n", "m.I"),
        ("a.b", "a/b.py", "import a.b\n", "a.b.I"),
        ("import a.b as m", "a/b.py", "import a.b as m\n", "m.I"),
        ("under src", "src/k.py", "import k\n", "k.I"),
        ("a package", "k/__init__.py", "import k\n", "k.I"),
        ("one of two", "k.py", "import os, k\n", "k.I"),
        (
            "an annotation too",
            "k.py",
            "import k\n\n\ndef g(x: k.I, k_=1) -> k.I:\n    y: k.I = x\n    return g(x, k=y.k)\n",
            "k.I",
        ),
    ];
    for (name, home, head, base) in cases {
        let method = format!("`I.stop` (in {home})");
        let files = [abc_file(home), main_with(head, base)];
        assert_finds(name, "main.py", &method, &files);
    }
    for (head, base) in [("import a.b\n", "a.b.I"), ("import a.b as m\n", "m.I")] {
        let files = [
            abc_file("a/b.py"),
            also("a/__init__.py", "x = 1\n"),
            also("z/__init__.py", "from .b import b\n"),
            main_with(head, base),
        ];
        assert_finds("a plain package", "main.py", "`I.stop` (in a/b.py)", &files);
    }
    let files = [
        abc_file("k.py"),
        user("mid.py", "import k\n", "\n\nclass Mid(k.I):\n    y = 1\n"),
        main_with("import mid\n", "mid.Mid"),
    ];
    assert_finds("a class in between", "main.py", "`I.stop` (in k.py)", &files);
}

#[test]
fn silent_when_the_module_name_is_unclear() {
    let heads = [
        ("assigned", "import k\n\nk = x\n"),
        ("a parameter", "import k\n\n\ndef f(k):\n    return 1\n"),
        ("a loop", "import k\n\nfor k in xs:\n    pass\n"),
        ("a function", "import k\n\n\ndef k():\n    return 1\n"),
        ("a class", "import k\n\n\nclass k:\n    x = 1\n"),
        ("a class before", "class k:\n    x = 1\n\n\nimport k\n"),
        (
            "again in a function",
            "import k\n\n\ndef f():\n    import k\n",
        ),
        ("a from import", "import k\nfrom z import k\n"),
        ("a from import before", "from z import k\nimport k\n"),
        ("another module", "import k\nimport z as k\n"),
        ("a submodule too", "import k\nimport k.z\n"),
        ("the class is set", "import k\n\nk.I = X\n"),
        ("the class is set in a tuple", "import k\n\nk.I, y = X, 1\n"),
        ("the class is deleted", "import k\n\ndel k.I\n"),
        ("setattr", "import k\n\nsetattr(k, \"I\", X)\n"),
        ("another name", "import k\n\ny = k\n"),
        (
            "in a try",
            "try:\n    import k\nexcept ImportError:\n    pass\n",
        ),
        ("in an if", "if x:\n    import k\n"),
        ("in a function", "def f():\n    import k\n"),
        ("star import", "import k\nfrom z import *\n"),
        ("another alias", "import k as m\n"),
        ("only a from import", "from z import k\n"),
        ("no import", "x = 1\n"),
    ];
    for (name, head) in heads {
        assert_silent(name, &[abc_file("k.py"), main_with(head, "k.I")]);
    }
    let files = [
        abc_file("k.py"),
        also("k/__init__.py", "x = 1\n"),
        user("main.py", MAIN, T),
    ];
    assert_silent("two files may be the module", &files);
    let files = [abc_file("j.py"), user("main.py", MAIN, T)];
    assert_silent("outside the merge", &files);
}

#[test]
fn silent_when_the_module_may_not_have_the_class() {
    let files = [
        abc_file("j.py"),
        also("k.py", "from j import I\n"),
        user("main.py", MAIN, T),
    ];
    assert_silent("re-exported", &files);
    let files = [abc_file("a/b.py"), main_with("import a.b\n", "a.I")];
    assert_silent("a.I", &files);
    let files = [abc_file("a/b.py"), main_with("import a\n", "a.b.I")];
    assert_silent("only a is imported", &files);
}

#[test]
fn silent_when_a_package_may_bind_the_submodule() {
    let broken = format!("from .b import b\n\n\n{BROKEN}");
    for (head, base) in [("import a.b\n", "a.b.I"), ("import a.b as m\n", "m.I")] {
        for init in [
            "from .b import b\n",
            "from .c import *\n",
            "globals().update(x)\n",
            &broken,
        ] {
            let files = [
                abc_file("a/b.py"),
                also("a/__init__.py", init),
                main_with(head, base),
            ];
            assert_silent(init, &files);
        }
    }
}

#[test]
fn silent_when_the_class_may_be_fine() {
    let created = |how: &str| T.replace("T().run()\n", how);
    let news = [
        ("never created", created("x = 1\n")),
        (
            "created in a try",
            created("try:\n    T()\nexcept TypeError:\n    pass\n"),
        ),
        (
            "expected to fail",
            created("with pytest.raises(TypeError):\n    T()\n"),
        ),
        (
            "it has the method",
            created("    def stop(self):\n        return 2\n\n\nT().run()\n")
                .replace("return 1\n\n\n", "return 1\n\n"),
        ),
    ];
    for (name, new) in &news {
        assert_silent(name, &[abc_file("k.py"), user("main.py", MAIN, new)]);
    }
}

/// `import fake as abc` is not the standard `abc`.
#[test]
fn silent_when_a_standard_name_is_another_module() {
    let class = "\n\nclass I(abc.ABC):\n    @abc.abstractmethod\n    def run(self): ...\n";
    let stop = "\n    @abc.abstractmethod\n    def stop(self): ...\n";
    let files = |import: &str| {
        let old = format!("{import}{class}");
        [
            by_a("k.py", &old, &format!("{old}{stop}")),
            user("main.py", MAIN, T),
        ]
    };
    assert_finds("abc", "main.py", "`I.stop` (in k.py)", &files("import abc\n"));
    assert_silent("fake", &files("import fake as abc\n"));
    let old = K.replace("import ABC, abstractmethod\n", "import abstractmethod\nimport m as ABC\n");
    let k = by_a("k.py", &old, &format!("{old}{STOP}"));
    assert_silent("a module named ABC", &[k, user("main.py", MAIN, T)]);
}

#[test]
fn silent_when_the_merge_did_not_break_it() {
    let files = [
        abc_file("k.py"),
        by_a("main.py", MAIN, &format!("{MAIN}{T}")),
        by_b("z.py", "x = 1\n", "x = 2\n"),
    ];
    assert_silent("one side did both", &files);
    let old = format!("{K}{STOP}");
    let files = [also("k.py", &old), user("main.py", MAIN, T)];
    assert_silent("abstract in base already", &files);
    let files = [
        also("k.py", &old),
        user("main.py", &format!("{MAIN}{T}"), "\n\ny = 1\n"),
    ];
    assert_silent("broken in base already", &files);
}
