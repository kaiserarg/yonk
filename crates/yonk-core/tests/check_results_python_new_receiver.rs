//! A Python method that one side makes return another number of values while
//! the other side unpacks the old number from a call on a new instance,
//! `x, y = K().f()`, or `x, y = k.f()` after `k = K()` (bead
//! yonk-1lp83.270). Git merges these clean.
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// A file's path and its text in base, on the side that changes the method,
/// and on the side that calls it.
type File = (&'static str, [String; 3]);

const METHOD: &str = "class K:\n    def f(self):\n        return 1, 2\n";
const NO_USE: &str = "def z():\n    return 0\n";
const NEW: &str = "x, y = K().f()";
const LOCAL: &str = "k = K()\n    x, y = k.f()";
/// Both receivers, as the body of a function.
const BOTH: [&str; 2] = [NEW, LOCAL];

fn file(path: &'static str, base: &str, changed: &str, used: &str) -> File {
    (path, [base, changed, used].map(str::to_string))
}

/// Every finding on the line merge of `files`, which must be clean, in both
/// side orders, with the side that changed the method.
fn findings(name: &str, files: &[File]) -> [(MergeSide, Vec<Finding>); 2] {
    [MergeSide::Ours, MergeSide::Theirs].map(|side| {
        let texts: Vec<_> = files
            .iter()
            .map(|(path, [base, changed, used])| {
                let (ours, theirs) = match side {
                    MergeSide::Ours => (changed, used),
                    MergeSide::Theirs => (used, changed),
                };
                let merge = merge_lines(base, ours, theirs, &Labels::default());
                assert!(merge.is_clean(), "{name}: {path} conflicts");
                for text in [base, ours, theirs, &merge.text] {
                    let parsed = parse_entities(Language::Python, text);
                    assert!(parsed.is_ok(), "{name}: {parsed:?}\n{text}");
                }
                (*path, base, ours, theirs, merge.text)
            })
            .collect();
        let versions: Vec<_> = texts
            .iter()
            .map(|(path, base, ours, theirs, merged)| FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            })
            .collect();
        (side, check_merge(&versions))
    })
}

/// Exactly one finding, in `path`, that quotes the new unpacking `quote`.
fn assert_finds(name: &str, files: &[File], path: &str, quote: &str) {
    for (side, found) in findings(name, files) {
        let (x, y) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.to_string()),
            // Any kind but `BothEdited` makes `yonk check` exit 2.
            kind: FindingKind::ArityMismatch,
            symbol: "f".to_string(),
            side: Some(side),
            message: format!("{x} made `K.f` return 3 values, but {y} added `{quote}`"),
        };
        assert_eq!(found, [want], "{name}, changed by {side:?}");
    }
}

fn assert_silent(name: &str, files: &[File]) {
    for (side, found) in findings(name, files) {
        // Both sides editing one definition is a review note, not a break.
        let breaks: Vec<_> = found
            .iter()
            .filter(|f| f.kind != FindingKind::BothEdited)
            .collect();
        assert!(breaks.is_empty(), "{name}, changed by {side:?}: {found:?}");
    }
}

/// `text` with an `f` that returns three values.
fn three(text: &str) -> String {
    let new = text.replacen("return 1, 2\n", "return 1, 2, 3\n", 1);
    assert_ne!(text, new);
    new
}

/// One side makes `f` of `class` return three values; the other writes `user`.
fn with_user(class: &str, user: &str) -> Vec<File> {
    vec![
        file("a.py", class, &three(class), class),
        file("b.py", NO_USE, NO_USE, user),
    ]
}

/// [`with_user`], and a file `c.py` that no side changes.
fn with_other(class: &str, user: &str, other: &str) -> Vec<File> {
    let mut files = with_user(class, user);
    files.push(file("c.py", other, other, other));
    files
}

/// A file that imports the class and has a function with `body`.
fn calling(body: &str) -> String {
    format!("from a import K\n\n\ndef z(d=None):\n    {body}\n    return x\n")
}

#[test]
fn the_smallest_cases_are_reported() {
    for (name, body, quote) in [
        ("py-result-newrecv", NEW, "x, y = K().f()"),
        ("py-result-localrecv", LOCAL, "x, y = k.f()"),
    ] {
        let user = format!("from a import K\n\n\ndef z():\n    {body}\n    return x\n");
        assert_finds(name, &with_user(METHOD, &user), "b.py", quote);
    }
}

#[test]
fn other_certain_receivers_are_reported() {
    for (body, quote) in [
        ("x, y = K(1, n=d).f()", "x, y = K(1, n=d).f()"),
        ("r = K().f()\n    x, y = r", "x, y = r"),
        ("k = K()\n    r = k.f()\n    x, y = r", "x, y = r"),
        ("k = K(d)\n    x, y = k.f()", "x, y = k.f()"),
        ("k: K = K()\n    x, y = k.f()", "x, y = k.f()"),
        ("k = K()\n    x = 0\n    if d:\n        x, y = k.f()", "x, y = k.f()"),
        ("k = K()\n    k.n = 1\n    print(k)\n    x, y = k.f()", "x, y = k.f()"),
        ("for x in d:\n        k = K()\n        x, y = k.f()", "x, y = k.f()"),
    ] {
        assert_finds(body, &with_user(METHOD, &calling(body)), "b.py", quote);
    }
    for (body, quote) in [(NEW, NEW), ("k = K()\nx, y = k.f()", "x, y = k.f()")] {
        let user = format!("from a import K\n\n{body}\n");
        assert_finds("module level", &with_user(METHOD, &user), "b.py", quote);
    }
    let object = METHOD.replace("class K:", "class K(object):");
    for (body, quote) in [(NEW, NEW), (LOCAL, "x, y = k.f()")] {
        assert_finds("object", &with_user(&object, &calling(body)), "b.py", quote);
        // The call is in the file of the class.
        let base = format!("{METHOD}\n\ndef w():\n    return 0\n");
        let used = format!("{base}\n\ndef z():\n    {body}\n    return x\n");
        let files = [file("a.py", &base, &three(&base), &used)];
        assert_finds("same file", &files, "a.py", quote);
    }
}

#[test]
fn an_awaited_call_is_reported() {
    let class = METHOD.replace("def f", "async def f");
    for (body, quote) in [
        ("x, y = await K().f()", "x, y = await K().f()"),
        ("k = K()\n    x, y = await k.f()", "x, y = await k.f()"),
    ] {
        let user = calling(body).replace("def z", "async def z");
        assert_finds(body, &with_user(&class, &user), "b.py", quote);
    }
}

#[test]
fn a_class_that_may_run_something_else_is_silent() {
    let head = |line: &str| METHOD.replace("class K:", line);
    let tail = |text: &str| format!("{METHOD}\n{text}");
    for (name, class) in [
        ("base", head("class K(Base):")),
        ("metaclass", head("class K(metaclass=M):")),
        ("decorator", head("@wrap\nclass K:")),
        ("__new__", tail("    def __new__(cls):\n        return J()\n")),
        ("__getattr__", tail("    def __getattr__(self, n):\n        return n\n")),
        ("__getattribute__", tail("    def __getattribute__(self, n):\n        return n\n")),
        ("on the instance", tail("    def __init__(self, d=None):\n        self.f = d\n")),
    ] {
        for body in BOTH {
            assert_silent(name, &with_user(&class, &calling(body)));
        }
    }
}

#[test]
fn a_variable_that_may_be_something_else_is_silent() {
    for body in [
        // Bound more than once.
        "k = K()\n    k = K()\n    x, y = k.f()",
        "k = K()\n    k = d\n    x, y = k.f()",
        "k = K()\n    x, y = k.f()\n    k = d",
        "k = K()\n    k, y = k.f()\n    x = k",
        "k = K()\n    for k in d:\n        x, y = k.f()",
        "k = K()\n    with d as k:\n        x, y = k.f()",
        "k = K()\n    try:\n        d()\n    except OSError as k:\n        x, y = k.f()",
        "k = K()\n    print(k := d)\n    x, y = k.f()",
        "k = K()\n    del k\n    x, y = k.f()",
        "k = K()\n    import k\n    x, y = k.f()",
        "k = K()\n    k += d\n    x, y = k.f()",
        "global k\n    k = K()\n    x, y = k.f()",
        "k = K()\n    def g():\n        nonlocal k\n        k = d\n    g()\n    x, y = k.f()",
        // Not only the new instance, or not certainly before the call.
        "k = K() if d else J()\n    x, y = k.f()",
        "k = d or K()\n    x, y = k.f()",
        "j = k = K()\n    x, y = k.f()",
        "k, j = K(), d\n    x, y = k.f()",
        "if d:\n        k = K()\n    x, y = k.f()",
        "for x in d:\n        x, y = k.f()\n        k = K()",
        // Used for something else.
        "k = K()\n    j = k\n    x, y = k.f()",
        "k = K()\n    if k:\n        x, y = k.f()",
        // Another scope.
        "k = K()\n    def g():\n        x, y = k.f()\n    x = g",
        "k = K()\n    class C:\n        x, y = k.f()\n    x = C",
    ] {
        assert_silent(body, &with_user(METHOD, &calling(body)));
    }
    let parameter = calling(LOCAL).replace("d=None", "k");
    assert_silent("parameter", &with_user(METHOD, &parameter));
    let module = calling("x, y = k.f()").replace("\n\n\n", "\n\nk = K()\n\n\n");
    assert_silent("bound in the module", &with_user(METHOD, &module));
}

#[test]
fn a_subclass_that_overrides_the_method_is_silent() {
    let other = "from a import K\n\n\nclass S(K):\n    def f(self):\n        return 1, 2\n";
    for body in BOTH {
        assert_silent(body, &with_other(METHOD, &calling(body), other));
    }
    let typed = calling("x, y = k.f()").replace("d=None", "k: K");
    assert_silent("typed", &with_other(METHOD, &typed, other));
    // Without the subclass, all three are reported.
    let plain = "def other():\n    return 0\n";
    for (user, quote) in [
        (calling(NEW), NEW),
        (calling(LOCAL), "x, y = k.f()"),
        (typed, "x, y = k.f()"),
    ] {
        assert_finds(quote, &with_other(METHOD, &user, plain), "b.py", quote);
    }
}

#[test]
fn every_other_doubt_is_silent() {
    for body in BOTH {
        for (name, from, to) in [
            ("starred", "x, y =", "x, *y ="),
            ("three targets", "x, y =", "x, y, w ="),
            ("another module", "from a import K", "from c import K"),
            ("no import", "from a import K", "import os"),
            ("rebound class", "import K\n", "import K\n\nK = wrap(K)\n"),
            ("replaced", "import K\n", "import K\n\nK.f = fake\n"),
            ("module", "from a import K", "import a"),
        ] {
            let mut user = calling(body);
            assert!(user.contains(from), "{name}");
            user = user.replace(from, to);
            if name == "module" {
                user = user.replace("K()", "a.K()");
            }
            assert_silent(name, &with_user(METHOD, &user));
        }
    }
    for body in [
        "try:\n        x, y = K().f()\n    except ValueError:\n        x = 0",
        "k = K()\n    try:\n        x, y = k.f()\n    except ValueError:\n        x = 0",
        "x, y = (K()).f()",
        "x, y = K.f()",
        "x, y = K()().f()",
    ] {
        assert_silent(body, &with_user(METHOD, &calling(body)));
    }
}

#[test]
fn nothing_new_is_silent() {
    let changed = three(METHOD);
    for body in BOTH {
        let user = calling(body);
        let class = || file("a.py", METHOD, &changed, METHOD);
        let more = format!("{user}\n\ndef w():\n    return 1\n");
        for (name, files) in [
            ("in base", vec![class(), file("b.py", &user, &user, &more)]),
            ("only the changing side", vec![class(), file("b.py", NO_USE, &user, NO_USE)]),
            ("both sides", vec![class(), file("b.py", NO_USE, &user, &user)]),
            (
                "no change",
                vec![
                    file("a.py", METHOD, METHOD, METHOD),
                    file("b.py", NO_USE, NO_USE, &user),
                ],
            ),
            (
                "one side does both",
                vec![
                    file("a.py", METHOD, METHOD, &changed),
                    file("b.py", NO_USE, NO_USE, &user),
                ],
            ),
            (
                "moved",
                vec![
                    class(),
                    file("b.py", &user, &user, NO_USE),
                    file("c.py", NO_USE, NO_USE, &user),
                ],
            ),
        ] {
            assert_silent(name, &files);
        }
    }
}
