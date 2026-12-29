//! Bead yonk-1lp83.103: one side drops `@contextmanager` from a Python
//! function, the other adds a `with` over it. Git merges both cleanly and the
//! result raises. Every case checks git's own merged text, with the changing
//! side on either side.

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

const HEAD: &str = "from contextlib import contextmanager\n\n";
const MANAGER: &str = "@contextmanager\ndef lock():\n    yield 1\n";
const PLAIN: &str = "def lock():\n    return 1\n";
const IMPORT: &str = "from a import lock\n";
/// Its `with` is on the fifth line of what is appended.
const WITH: &str = "\n\ndef use(p):\n    with lock() as x:\n        return x\n";

/// `git merge-file -p`, which must merge cleanly.
fn git_merge(base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "yonk-context-python-{}-{}",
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

/// One file: base, the side that drops the decorator, the side that adds the
/// `with`.
struct File {
    path: &'static str,
    base: String,
    dropping: String,
    using: String,
}

fn file(path: &'static str, base: &str, dropping: &str, using: &str) -> File {
    File {
        path,
        base: base.to_string(),
        dropping: dropping.to_string(),
        using: using.to_string(),
    }
}

/// `a.py`, where one side turns `before` into `after` and the other appends
/// `added`.
fn declares(before: &str, after: &str, added: &str) -> File {
    file(
        "a.py",
        &format!("{HEAD}{before}{PADS}"),
        &format!("{HEAD}{after}{PADS}"),
        &format!("{HEAD}{before}{PADS}{added}"),
    )
}

/// `a.py`, whose `lock` loses its decorator.
fn home() -> File {
    declares(MANAGER, PLAIN, "")
}

/// A file with `base`, to which only the other side adds `added`.
fn user(path: &'static str, base: &str, added: &str) -> File {
    file(path, base, base, &format!("{base}{added}"))
}

/// `a.py`, and a `b.py` that imports `lock` and gets `added`.
fn using(added: &str) -> [File; 2] {
    [home(), user("b.py", IMPORT, added)]
}

impl File {
    /// ours, theirs and git's merge, with `side` the dropping one.
    fn sides(&self, side: MergeSide) -> (&str, &str, String) {
        let (ours, theirs) = match side {
            MergeSide::Ours => (&self.dropping, &self.using),
            MergeSide::Theirs => (&self.using, &self.dropping),
        };
        (ours, theirs, git_merge(&self.base, ours, theirs))
    }
}

/// The findings, once every version of every file is known to parse.
fn check_files(what: &str, files: &[File], side: MergeSide) -> Vec<Finding> {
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
    for v in &versions {
        for text in [v.base, v.ours, v.theirs, v.merged] {
            let parsed = parse_entities(Language::Python, text);
            assert!(parsed.is_ok(), "{what}:\n{text}");
        }
    }
    check_merge(&versions)
}

/// Exactly one finding, in the file at `path`, in both orders. `place` is like
/// `line 4`.
fn assert_broken(what: &str, files: &[File], path: &str, place: &str) {
    for side in SIDES {
        let found = check_files(what, files, side);
        assert_eq!(found.len(), 1, "{what} ({side:?}): {found:?}");
        let f = &found[0];
        // Any kind but `BothEdited` makes `yonk check` exit 2.
        assert_eq!(f.kind, FindingKind::ArityMismatch, "{what}");
        assert_eq!(f.symbol, "lock", "{what}");
        assert_eq!(f.side, Some(side), "{what}");
        assert_eq!(f.path.as_deref(), Some(path), "{what}");
        let (made, other) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let message = format!(
            "{made} dropped `@contextmanager` from `lock`, but {other} added `with lock()` on \
             {place}, where it raises"
        );
        assert_eq!(f.message, message, "{what}");
    }
}

/// No finding in either order.
fn assert_silent(what: &str, files: &[File]) {
    for side in SIDES {
        let found = check_files(what, files, side);
        assert!(found.is_empty(), "{what} ({side:?}): {found:?}");
    }
}

#[test]
fn the_smallest_case_is_reported_once() {
    let files = [
        file(
            "a.py",
            "from contextlib import contextmanager\n\n@contextmanager\ndef lock():\n    yield 1\n",
            "from contextlib import contextmanager\n\ndef lock():\n    return 1\n",
            "from contextlib import contextmanager\n\n@contextmanager\ndef lock():\n    yield 1\n",
        ),
        file(
            "u.py",
            "U = 0\n",
            "U = 0\n",
            "from a import lock\n\ndef f():\n    with lock() as x:\n        return x\n",
        ),
    ];
    assert_broken("smallest", &files, "u.py", "line 4");
}

#[test]
fn a_body_that_gives_no_manager_is_reported() {
    for (what, body) in [
        ("still a generator", "yield 1"),
        ("generator that returns a call", "yield 1\n    return Lock()"),
        ("bare return", "return"),
        ("no return", "print(1)"),
        ("integer", "return 1"),
        ("float", "return 1.5"),
        ("string", "return 'a'"),
        ("f-string", "return f'{p}'"),
        ("strings", "return 'a' 'b'"),
        ("bool", "if g():\n        return True\n    return False"),
        ("none", "return None"),
        ("list", "return [Lock()]"),
        ("tuple", "return (1, 2)"),
        ("bare tuple", "return 1, 2"),
        ("dict", "return {'a': 1}"),
        ("set", "return {1, 2}"),
        ("list comprehension", "return [a for a in g()]"),
        ("set comprehension", "return {a for a in g()}"),
        ("dict comprehension", "return {a: 1 for a in g()}"),
        ("parentheses", "return ((1))"),
        ("comment", "return (  # one\n        1)"),
        ("nested def", "def h():\n        return Lock()\n    return 1"),
        ("nested class", "class H:\n        def h(self):\n            return Lock()\n    return 1"),
        ("lambda", "h = lambda: g()\n    return 1"),
        ("raise in a branch", "if g():\n        raise E\n    return 1"),
    ] {
        let after = format!("def lock():\n    {body}\n");
        let files = [declares(MANAGER, &after, ""), user("b.py", IMPORT, WITH)];
        assert_broken(what, &files, "b.py", "line 5");
    }
}

#[test]
fn a_body_that_may_give_a_manager_is_silent() {
    for (what, after) in [
        ("call", "def lock():\n    return Lock()\n"),
        ("name", "def lock():\n    return x\n"),
        ("attribute", "def lock():\n    return x.y\n"),
        ("conditional", "def lock():\n    return 1 if a else open(p)\n"),
        ("one of two", "def lock():\n    if a:\n        return 1\n    return open(p)\n"),
        ("call in parentheses", "def lock():\n    return (Lock())\n"),
        ("nested yield", "def lock():\n    def g():\n        yield 1\n    return g()\n"),
        ("another decorator", "@other\ndef lock():\n    yield 1\n"),
        ("async", "async def lock():\n    return 1\n"),
        ("docstring", "def lock():\n    \"\"\"Lock.\"\"\"\n"),
        ("ellipsis", "def lock():\n    \"\"\"Lock.\"\"\"\n    ...\n"),
        ("raise", "def lock():\n    raise NotImplementedError\n"),
        ("a class", "class lock:\n    pass\n"),
        ("renamed decorator", "@contextlib.contextmanager\ndef lock():\n    yield 1\n"),
    ] {
        let files = [declares(MANAGER, after, ""), user("b.py", IMPORT, WITH)];
        assert_silent(what, &files);
    }
}

#[test]
fn every_plain_use_is_reported() {
    let body = |body: &str| format!("\n\ndef use(p):\n    {body}\n");
    for (what, added, place) in [
        ("no alias", body("with lock():\n        g()"), "line 5"),
        ("arguments", body("with lock(1, p):\n        g()"), "line 5"),
        ("second item", body("with open(p) as g, lock():\n        g()"), "line 5"),
        ("parentheses", body("with (lock()):\n        g()"), "line 5"),
        (
            "items in parentheses",
            body("with (\n        open(p) as g,\n        lock() as x,\n    ):\n        g()"),
            "line 7",
        ),
        ("at the top", "\nwith lock():\n    g()\n".to_string(), "line 3"),
        ("two", format!("{WITH}{}", WITH.replace("use", "use2")), "lines 5 and 10"),
        (
            "two alike",
            body("with lock():\n        g()\n    with lock():\n        g()"),
            "lines 5 and 7",
        ),
        (
            "three",
            body("with lock():\n        with lock():\n            with lock():\n                g()"),
            "lines 5, 6 and 7",
        ),
        (
            "another error",
            body("try:\n        with lock():\n            g()\n    except KeyError:\n        pass"),
            "line 6",
        ),
        (
            "finally",
            body("try:\n        with lock():\n            g()\n    finally:\n        h()"),
            "line 6",
        ),
        (
            "error in the body",
            body("with lock():\n        raise TypeError"),
            "line 5",
        ),
        (
            "own attribute",
            "\n\nclass K:\n    def m(self):\n        self.lock = 1\n        with lock():\n            g()\n"
                .to_string(),
            "line 7",
        ),
    ] {
        assert_broken(what, &using(&added), "b.py", place);
    }
}

#[test]
fn every_way_to_reach_the_function_is_reported() {
    let same = declares(MANAGER, PLAIN, WITH);
    let merged = same.sides(MergeSide::Ours).2;
    let line = merged.lines().position(|l| l.contains("with lock()"));
    let place = format!("line {}", line.unwrap() + 1);
    assert_broken("same file", &[same], "a.py", &place);

    let inside = "\n\ndef use():\n    from a import lock\n    with lock():\n        g()\n";
    let files = [home(), user("b.py", "B = 1\n", inside)];
    assert_broken("import in the function", &files, "b.py", "line 6");

    let mut a = home();
    a.path = "pkg/a.py";
    let files = [a, user("pkg/b.py", "from .a import lock\n", WITH)];
    assert_broken("relative import", &files, "pkg/b.py", "line 5");

    let a = file(
        "a.py",
        "import contextlib\n\n@contextlib.contextmanager\ndef lock():\n    yield 1\n",
        "import contextlib\n\ndef lock():\n    return 1\n",
        "import contextlib\n\n@contextlib.contextmanager\ndef lock():\n    yield 1\n",
    );
    let files = [a, user("b.py", IMPORT, WITH)];
    assert_broken("contextlib.contextmanager", &files, "b.py", "line 5");

    // The import goes too.
    let base = format!("{HEAD}{MANAGER}");
    let files = [
        file("a.py", &base, PLAIN, &base),
        user("b.py", IMPORT, WITH),
    ];
    assert_broken("import dropped", &files, "b.py", "line 5");

    let own = "class K:\n    def __init__(self):\n        self.lock = 1\n";
    let [a, b] = using(WITH);
    let files = [a, b, user("c.py", own, "\n\nC = 1\n")];
    assert_broken("own attribute elsewhere", &files, "b.py", "line 5");
}

#[test]
fn a_name_that_may_mean_something_else_is_silent() {
    let with = |head: &str| format!("\n\ndef use(p):\n    {head}\n    with lock():\n        g()\n");
    let method = "\n\ndef use(k):\n    with k.lock():\n        g()\n";
    for (what, base, added) in [
        ("own function", "def lock():\n    return open(p)\n", WITH.to_string()),
        ("parameter", IMPORT, WITH.replace("(p)", "(lock)")),
        ("local variable", IMPORT, with("lock = p")),
        ("another module", "from c import lock\n", WITH.to_string()),
        ("alias", "from a import lock as lk\n", WITH.replace("lock()", "lk()")),
        ("other name as alias", "from a import x as lock\n", WITH.to_string()),
        ("star import", "from a import lock\nfrom c import *\n", WITH.to_string()),
        ("only a star import", "from a import *\n", WITH.to_string()),
        (
            "conditional import",
            "try:\n    from a import lock\nexcept ImportError:\n    from c import lock\n",
            WITH.to_string(),
        ),
        ("wrapped again", "from a import lock\nlock = contextmanager(lock)\n", WITH.to_string()),
        ("method", IMPORT, method.to_string()),
        ("replaced", "import a\nfrom a import lock\na.lock = fake\n", WITH.to_string()),
        ("setattr", "import a\nfrom a import lock\nsetattr(a, 'lock', g)\n", WITH.to_string()),
    ] {
        assert_silent(what, &[home(), user("b.py", base, &added)]);
    }
    for (what, other) in [
        ("replaced elsewhere", "import a\n\na.lock = fake\n"),
        ("patched elsewhere", "from unittest.mock import patch\n\np = patch('a.lock')\n"),
    ] {
        let [a, b] = using(WITH);
        assert_silent(what, &[a, b, user("c.py", other, "\n\nC = 1\n")]);
    }
    let wrapped = "\n\nlock = contextmanager(lock)\n";
    let after = format!("def lock():\n    yield 1\n{wrapped}");
    let files = [declares(MANAGER, &after, ""), user("b.py", IMPORT, WITH)];
    assert_silent("wrapped by hand", &files);
}

/// The `with` is in `b.py`; `a.py` may bind `lock` to something else.
#[test]
fn a_second_binding_in_the_defining_file_is_silent() {
    for binding in [
        "if FAST:\n    lock = contextmanager(lock)\n",
        "try:\n    from fast import lock\nexcept ImportError:\n    pass\n",
        "from fast import lock\n",
        "import fast as lock\n",
        "from fast import *\n",
        "if FAST:\n    def lock():\n        return open(p)\n",
        "if FAST:\n    class lock:\n        pass\n",
        "def setup():\n    global lock\n    lock = make()\n",
        "lock, other = make()\n",
        "for lock in make():\n    pass\n",
        "with make() as lock:\n    pass\n",
        "print(lock := make())\n",
        "del lock\n",
    ] {
        let old = format!("{HEAD}{MANAGER}{PADS}");
        let new = format!("{HEAD}{PLAIN}{PADS}");
        let bound = |text: &str| format!("{text}\n\n{binding}");
        for (who, a) in [
            ("base", file("a.py", &bound(&old), &bound(&new), &bound(&old))),
            ("dropping side", file("a.py", &old, &bound(&new), &old)),
            ("using side", file("a.py", &old, &new, &bound(&old))),
        ] {
            let what = format!("{who}: {binding}");
            assert_silent(&what, &[a, user("b.py", IMPORT, WITH)]);
        }
    }
}

#[test]
fn other_mentions_in_the_defining_file_are_still_reported() {
    for mention in [
        "__all__ = ['lock']\n",
        "register(lock)\n",
        "def g():\n    return lock()\n",
        "# if FAST: lock = contextmanager(lock)\n",
    ] {
        let a = file(
            "a.py",
            &format!("{HEAD}{MANAGER}{PADS}\n\n{mention}"),
            &format!("{HEAD}{PLAIN}{PADS}\n\n{mention}"),
            &format!("{HEAD}{MANAGER}{PADS}\n\n{mention}"),
        );
        let files = [a, user("b.py", IMPORT, WITH)];
        assert_broken(mention, &files, "b.py", "line 5");
    }
}

#[test]
fn a_use_that_was_already_broken_is_silent() {
    let with_use = format!("{IMPORT}{WITH}");
    let b = file("b.py", IMPORT, &with_use, &with_use);
    assert_silent("both sides add it", &[home(), b]);

    assert_silent(
        "in base",
        &[home(), user("b.py", &with_use, "\n\nB = 1\n")],
    );

    let moved = [
        home(),
        file("b.py", &with_use, &with_use, "B = 1\n"),
        file("c.py", "", "", &with_use),
    ];
    assert_silent("moved to another file", &moved);

    let base = |body: &str| format!("{IMPORT}\n\ndef use(p):\n    {body}\n");
    for (what, before, after) in [
        (
            "guard removed",
            "try:\n        with lock():\n            g()\n    except TypeError:\n        pass",
            "with lock():\n        g()",
        ),
        (
            "variable inlined",
            "cm = lock()\n    with cm:\n        g()",
            "with lock():\n        g()",
        ),
    ] {
        let (before, after) = (base(before), base(after));
        assert_silent(what, &[home(), file("b.py", &before, &before, &after)]);
    }

    let reexport = format!("from c import lock\n{WITH}");
    let files = [
        home(),
        file("b.py", &reexport, &reexport, &with_use),
        file("c.py", IMPORT, IMPORT, IMPORT),
    ];
    assert_silent("import switched", &files);

    // The side with the `with` dropped the decorator as well.
    let (base, plain) = (format!("{HEAD}{MANAGER}"), format!("{HEAD}{PLAIN}"));
    let files = [
        file("a.py", &base, &plain, &plain),
        user("b.py", IMPORT, WITH),
    ];
    assert_silent("dropped on both sides", &files);
}

#[test]
fn a_new_use_beside_a_broken_one_names_the_new_line() {
    let with_use = format!("{IMPORT}{WITH}");
    let files = [
        home(),
        user("b.py", &with_use, &WITH.replace("use", "use2")),
    ];
    assert_broken("second use", &files, "b.py", "line 10");
}

#[test]
fn a_use_that_may_expect_the_error_is_silent() {
    let tried = |except: &str| {
        format!(
            "try:\n        with lock():\n            g()\n    {except}:\n        pass"
        )
    };
    let within = |item: &str| format!("with {item}:\n        with lock():\n            g()");
    for body in [
        tried("except"),
        tried("except TypeError"),
        tried("except AttributeError as e"),
        tried("except (KeyError, Exception)"),
        tried("except BaseException"),
        within("pytest.raises(E)"),
        within("self.assertRaises(E)"),
        within("self.assertRaisesRegex(E, 'a')"),
        within("suppress(E)"),
        within("expect(TypeError)"),
        "with suppress(E), lock():\n        g()".to_string(),
    ] {
        assert_silent(&body, &using(&format!("\n\ndef use(p):\n    {body}\n")));
    }
}

#[test]
fn other_uses_and_decorators_are_silent() {
    for (what, added) in [
        ("async with", "\n\nasync def use():\n    async with lock():\n        g()\n"),
        ("call", "\n\ndef use():\n    return lock()\n"),
        ("argument", "\n\ndef use():\n    with g(lock()):\n        g()\n"),
        ("variable", "\n\ndef use():\n    cm = lock()\n    with cm:\n        g()\n"),
        ("call in the body", "\n\ndef use(p):\n    with p:\n        lock()\n"),
    ] {
        assert_silent(what, &using(added));
    }
    for (what, head) in [
        ("another contextmanager", "from mine import contextmanager\n\n"),
        ("own contextmanager", "def contextmanager(f):\n    return f\n\n\n"),
        (
            "own one over the import",
            "from contextlib import contextmanager\n\n\ndef contextmanager(f):\n    return f\n\n\n",
        ),
    ] {
        let (base, plain) = (format!("{head}{MANAGER}"), format!("{head}{PLAIN}"));
        let files = [
            file("a.py", &base, &plain, &base),
            user("b.py", IMPORT, WITH),
        ];
        assert_silent(what, &files);
    }
    let two = format!("@other\n{MANAGER}");
    let files = [
        declares(&two, &format!("@other\n{PLAIN}"), ""),
        user("b.py", IMPORT, WITH),
    ];
    assert_silent("two decorators", &files);
}
