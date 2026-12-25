//! A Python keyword argument one side renames or removes while the other side
//! adds a call that passes it (bead yonk-mqph9), also for constructors and
//! `self.method(..)` calls (bead yonk-7oo9h) and calls through a module
//! (`x.k(..)`, bead yonk-fsoae), and functions whose decorator comes from an
//! unchanged module (bead yonk-uaol5), and `super().__init__(..)` calls (bead
//! yonk-1lp83.68). Git merges these clean.
use std::cell::RefCell;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{
    check, check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::{merge_files, parse::parse_entities, Language, MergeOptions, MergeOutcome};

/// Git's line merge of the three texts, which must be clean.
fn git_merge(name: &str, base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("yonk-kwargs-py-{}-{id}", std::process::id()));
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

/// Every finding, as (path, kind, symbol, side).
type Found = (Option<String>, FindingKind, String, Option<MergeSide>);

fn found(findings: Vec<Finding>) -> Vec<Found> {
    findings
        .into_iter()
        .map(|f| (f.path, f.kind, f.symbol, f.side))
        .collect()
}

fn mismatch(path: Option<&str>, symbol: &str, side: MergeSide) -> Found {
    let path = path.map(str::to_string);
    (path, FindingKind::ArityMismatch, symbol.into(), Some(side))
}

/// A template with `{A}`, which one side changes, and `{B}`, which the other
/// side does; each pair is (old, new).
struct Case {
    name: &'static str,
    text: &'static str,
    a: (&'static str, &'static str),
    b: (&'static str, &'static str),
}

impl Case {
    fn versions(&self) -> [String; 3] {
        [
            (self.a.0, self.b.0),
            (self.a.1, self.b.0),
            (self.a.0, self.b.1),
        ]
        .map(|(a, b)| self.text.replace("{A}", a).replace("{B}", b))
    }

    /// Run `check` on git's merge in both side orders; the whole output must
    /// be one finding for each of `symbols`, blamed on the side that made the
    /// `a` change.
    fn assert_finds(&self, symbols: &[&str]) {
        let name = self.name;
        let [base, changed, called] = self.versions();
        for (side, ours, theirs) in [
            (MergeSide::Ours, &changed, &called),
            (MergeSide::Theirs, &called, &changed),
        ] {
            let merged = git_merge(name, &base, ours, theirs);
            for src in [&base, ours, theirs, &merged] {
                let parsed = parse_entities(Language::Python, src);
                assert!(parsed.is_ok(), "{name}: {parsed:?}\n{src}");
            }
            let want: Vec<Found> = symbols.iter().map(|s| mismatch(None, s, side)).collect();
            assert_eq!(
                found(check(Language::Python, &base, ours, theirs, &merged)),
                want,
                "{name}, changed by {side:?}\n{merged}"
            );
        }
    }
}

const fn case(
    name: &'static str,
    text: &'static str,
    a: (&'static str, &'static str),
    b: (&'static str, &'static str),
) -> Case {
    Case { name, text, a, b }
}

const K: &str = "def k({A}):\n    return a\n\n\ndef pad():\n    one()\n    two()\n{B}";
const RENAME: (&str, &str) = ("a, b=1", "a, c=1");
const CALL: (&str, &str) = ("", "\n\ndef h():\n    return k(1, b=2)\n");

#[test]
fn reports_a_lost_keyword_argument() {
    let cases = [
        case("the bead's case", K, RENAME, CALL),
        case("removed", K, ("a, b=1", "a"), CALL),
        case("made positional-only", K, ("a, b=1", "a, b=1, /"), CALL),
        case("keyword-only renamed", K, ("a, *, b=1", "a, *, c=1"), CALL),
        case("after *args", K, ("a, *r, b=1", "a, *r, c=1"), CALL),
        case("typed", K, ("a, b: int = 1", "a, c: int = 1"), CALL),
        case("reordered", K, ("a, b=1", "b, a=1"), CALL),
        case("new required parameter", K, ("a, b=1", "a, c, b=1"), CALL),
        case(
            "async function",
            "async def k({A}):\n    return a\n\n\ndef pad():\n    one()\n    two()\n{B}",
            RENAME,
            ("", "\n\nasync def h():\n    return await k(1, b=2)\n"),
        ),
        case(
            "functools.lru_cache",
            "import functools\n\n\n@functools.lru_cache(maxsize=None)\ndef k({A}):\n    return a\n\n\ndef pad():\n    one()\n    two()\n{B}",
            RENAME,
            CALL,
        ),
        case(
            "two new calls",
            K,
            RENAME,
            ("", "\n\ndef h():\n    return k(1, b=2) + k(a=1, b=3)\n"),
        ),
        case(
            "beside an existing call and a reference",
            "def k({A}):\n    return a\n\n\ndef pad():\n    k(1)\n    use(k)\n    two()\n{B}",
            RENAME,
            CALL,
        ),
    ];
    for c in cases {
        c.assert_finds(&["k"]);
    }
}

#[test]
fn message_names_the_keyword_and_both_sides() {
    let message = |a: (&'static str, &'static str), b| {
        let [base, ours, theirs] = case("message", K, a, b).versions();
        let merged = git_merge("message", &base, &ours, &theirs);
        let found = check(Language::Python, &base, &ours, &theirs, &merged);
        assert_eq!(found.len(), 1, "{found:?}");
        found[0].message.clone()
    };
    assert_eq!(
        message(RENAME, CALL),
        "ours changed the parameters of `k`, but theirs added 1 call with keyword arguments \
         it no longer accepts (`b`), and the merge kept it"
    );
    let two = ("", "\n\ndef h():\n    return k(1, b=2) + k(a=1, b=3)\n");
    assert!(message(RENAME, two).contains("theirs added 2 calls with"));
    let missing = message(("a, b=1", "a, c, b=1"), CALL);
    assert!(
        missing.contains("1 call whose arguments no longer fit, and"),
        "{missing}"
    );
}

#[test]
fn quiet_when_unsure_or_not_caused_by_the_merge() {
    let h = |new| ("", new);
    let cases = [
        case("**kwargs", K, ("a, b=1, **kw", "a, c=1, **kw"), CALL),
        case("**kwargs added", K, ("a, b=1", "a, **kw"), CALL),
        case(
            "another module's function",
            "import other\n\n\ndef k({A}):\n    return a\n\n\ndef pad():\n    one()\n    two()\n{B}",
            RENAME,
            h("\n\ndef h():\n    return other.k(1, b=2)\n"),
        ),
        case(
            "unknown decorator",
            "from lib import deco\n\n\n@deco\ndef k({A}):\n    return a\n\n\ndef pad():\n    one()\n    two()\n{B}",
            RENAME,
            CALL,
        ),
        case(
            "hidden by a parameter",
            K,
            RENAME,
            h("\n\ndef h(k):\n    return k(1, b=2)\n"),
        ),
        case(
            "hidden by a local",
            K,
            RENAME,
            h("\n\ndef h():\n    k = make()\n    return k(1, b=2)\n"),
        ),
        case(
            "hidden by a loop variable",
            K,
            RENAME,
            h("\n\ndef h():\n    for k in fs:\n        k(1, b=2)\n"),
        ),
        case(
            "hidden by a local import",
            K,
            RENAME,
            h("\n\ndef h():\n    from other import k\n\n    return k(1, b=2)\n"),
        ),
        case(
            "rebound at module level",
            "def k({A}):\n    return a\n\n\nk = wrap(k)\n\n\ndef pad():\n    one()\n    two()\n{B}",
            RENAME,
            CALL,
        ),
        case(
            "defined twice",
            "def k({A}):\n    return a\n\n\nif old:\n\n    def k(a, b=1):\n        return b\n\n\ndef pad():\n    one()\n    two()\n{B}",
            RENAME,
            CALL,
        ),
        case(
            "star import",
            "from other import *\n\n\ndef k({A}):\n    return a\n\n\ndef pad():\n    one()\n    two()\n{B}",
            RENAME,
            CALL,
        ),
        case(
            "the same problem in base",
            "def k({A}):\n    return a\n\n\ndef g():\n    return k(1, b=2)\n\n\ndef pad():\n    one()\n    two()\n{B}",
            ("a, c=1", "a, d=1"),
            CALL,
        ),
        case(
            "the changing side left a bad call",
            "def k({A}):\n    return a\n\n\ndef g():\n    return k(1, b=2)\n\n\ndef pad():\n    one()\n    two()\n{B}",
            RENAME,
            CALL,
        ),
        case(
            "a keyword both signatures take",
            K,
            ("a, b=1, c=1", "a, c=1"),
            h("\n\ndef h():\n    return k(1, c=2)\n"),
        ),
        case(
            "*args call",
            K,
            RENAME,
            h("\n\ndef h(*xs):\n    return k(*xs, b=2)\n"),
        ),
        case(
            "**kwargs call",
            K,
            RENAME,
            h("\n\ndef h(**kw):\n    return k(1, b=2, **kw)\n"),
        ),
        case(
            "TypeError is handled",
            K,
            RENAME,
            h("\n\ndef h():\n    try:\n        return k(1, b=2)\n    except TypeError:\n        return k(1)\n"),
        ),
        case(
            "TypeError is expected",
            K,
            RENAME,
            h("\n\ndef h():\n    with pytest.raises(TypeError):\n        k(1, b=2)\n"),
        ),
    ];
    for c in cases {
        c.assert_finds(&[]);
    }
}

#[test]
fn quiet_when_both_sides_make_the_change() {
    let [base, ours, _] = case("", K, RENAME, CALL).versions();
    let theirs = format!("{ours}\n\ndef h():\n    return k(1, c=2)\n");
    for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
        let merged = git_merge("both", &base, o, t);
        assert_eq!(found(check(Language::Python, &base, o, t, &merged)), []);
    }
}

/// `check_merge` on `x.py`, whose `k` one side changes, and a second file
/// that the other side changes from `old` to `new`, in both side orders.
fn two_files(path: &str, old: &str, new: &str, expected: Option<&str>) {
    let [base, changed, _] = case("", K, RENAME, CALL).versions();
    two_files_of(
        [&base, &changed],
        path,
        [old, new],
        expected.map(|p| (p, "k")),
    );
}

/// `check_merge` on `x.py`, changed by one side, and the file at `path`,
/// changed by the other, each as [old, new], in both side orders. The finding
/// is `expected`, as (path, symbol).
fn two_files_of(
    versions: [&str; 2],
    path: &str,
    caller: [&str; 2],
    expected: Option<(&str, &str)>,
) {
    let found = files_of("x.py", versions, path, caller, &[]);
    for (side, findings) in found {
        let want: Vec<Found> = expected
            .map(|(p, symbol)| mismatch(Some(p), symbol, side))
            .into_iter()
            .collect();
        assert_eq!(self::found(findings), want, "{path}, {side:?}\n{}", caller[1]);
    }
}

/// The findings of `check_merge` on the file at `home`, changed by one side,
/// the file at `path`, changed by the other, each as [old, new], and the
/// `extra` unchanged files, as (path, text). Once with each side making the
/// change to `home`, which is the one named.
fn files_of(
    home: &str,
    [base, changed]: [&str; 2],
    path: &str,
    [old, new]: [&str; 2],
    extra: &[(&str, &str)],
) -> [(MergeSide, Vec<Finding>); 2] {
    files_in(home, [base, changed], path, [old, new], extra, None)
}

/// [`files_of`], with `check_merge_in` if there is a repository.
fn files_in(
    home: &str,
    [base, changed]: [&str; 2],
    path: &str,
    [old, new]: [&str; 2],
    extra: &[(&str, &str)],
    repo: Option<&Repo>,
) -> [(MergeSide, Vec<Finding>); 2] {
    [MergeSide::Ours, MergeSide::Theirs].map(|side| {
        let ours_changed = side == MergeSide::Ours;
        let pick = |a, b| if ours_changed { (a, b) } else { (b, a) };
        let (ours, theirs) = pick(changed, base);
        let (caller_ours, caller_theirs) = pick(old, new);
        let merged = git_merge(home, base, ours, theirs);
        let caller_merged = git_merge(path, old, caller_ours, caller_theirs);
        let mut files = vec![
            FileVersions {
                path: home,
                base,
                ours,
                theirs,
                merged: &merged,
            },
            FileVersions {
                path,
                base: old,
                ours: caller_ours,
                theirs: caller_theirs,
                merged: &caller_merged,
            },
        ];
        files.extend(extra.iter().map(|&(path, text)| FileVersions {
            path,
            base: text,
            ours: text,
            theirs: text,
            merged: text,
        }));
        for f in &files {
            for src in [f.base, f.ours, f.theirs, f.merged] {
                let parsed = parse_entities(Language::Python, src);
                assert!(parsed.is_ok(), "{}: {parsed:?}\n{src}", f.path);
            }
        }
        let findings = match repo {
            Some(repo) => check_merge_in(&files, repo),
            None => check_merge(&files),
        };
        (side, findings)
    })
}

#[test]
fn follows_an_import_from_the_functions_file() {
    let old = "from x import k\n\n\ndef g():\n    return k(1)\n";
    let new = format!("{old}\n\ndef h():\n    return k(1, b=2)\n");
    two_files("y.py", old, &new, Some("y.py"));
    let relative = |s: &str| s.replace("from x", "from .x");
    two_files("y.py", &relative(old), &relative(&new), Some("y.py"));
    // A file the other side adds.
    two_files("y.py", "", &new, Some("y.py"));
}

#[test]
fn quiet_when_an_import_is_not_the_function() {
    let call = "\n\ndef h():\n    return k(1, b=2)\n";
    for import in [
        "from other import k\n",
        "import other\nfrom other import k\n",
        "from other import j as k\n",
        "from x import k\nfrom other import k\n",
        "from x import *\n",
        "import k\n",
    ] {
        let old = format!("{import}\n\ndef g():\n    pass\n");
        two_files("y.py", &old, &format!("{old}{call}"), None);
    }
}

#[test]
fn quiet_when_the_merged_text_does_not_parse() {
    let [base, changed, called] = case("", K, RENAME, CALL).versions();
    let merged = "def k(a, c=1:\n    return a\n\n\ndef h():\n    return k(1, b=2)\n";
    assert!(parse_entities(Language::Python, merged).is_err());
    for (ours, theirs) in [(&changed, &called), (&called, &changed)] {
        assert_eq!(check(Language::Python, &base, ours, theirs, merged), []);
    }
}

/// The finding makes no conflict git doesn't have: `yonk check` reports it.
#[test]
fn merge_stays_as_clean_as_git() {
    let cases = [
        case("function", K, RENAME, CALL),
        case("constructor", CLASS, INIT, NEW),
        case("method", METHOD, INIT, SELF),
        case("super call", CLASS, INIT, SUPER),
    ];
    for c in cases {
        let [base, changed, called] = c.versions();
        for (ours, theirs) in [(&changed, &called), (&called, &changed)] {
            let git = git_merge(c.name, &base, ours, theirs);
            let path = Path::new("x.py");
            let merged = merge_files(path, &base, ours, theirs, &MergeOptions::default()).unwrap();
            assert_eq!(merged, MergeOutcome::Clean(git), "{}", c.name);
        }
    }
}

// Constructors.

const CLASS: &str =
    "class K:\n    def __init__({A}):\n        pass\n\n\ndef pad():\n    one()\n    two()\n{B}";
/// Renames `b` of a constructor or method.
const INIT: (&str, &str) = ("self, a, b=1", "self, a, c=1");
const NEW: (&str, &str) = ("", "\n\ndef h():\n    return K(1, b=2)\n");

// Methods.

const METHOD: &str =
    "class C:\n    def k({A}):\n        return a\n\n    def pad(self):\n        one()\n        two()\n{B}";
const SELF: (&str, &str) = ("", "\n    def h(self):\n        return self.k(1, b=2)\n");

#[rustfmt::skip]
#[test]
fn reports_a_lost_keyword_argument_of_a_constructor() {
    for c in [
        case("renamed", CLASS, INIT, NEW),
        case("removed", CLASS, ("self, a, b=1", "self, a"), NEW),
        case("made positional-only", CLASS, ("self, a, b=1", "self, a, b=1, /"), NEW),
        case("keyword-only renamed", CLASS, ("self, a, *, b=1", "self, a, *, c=1"), NEW),
        case("no arguments before", CLASS, ("self, b=1", "self, c=1"), ("", "\n\ndef h():\n    return K(b=2)\n")),
        case("self in *args", CLASS, ("*r, b=1", "*r, c=1"), NEW),
        case("Exception", "class K(Exception):\n    def __init__({A}):\n        pass\n\n\ndef pad():\n    one()\n    two()\n{B}", INIT, NEW),
        case("Exception that is also caught", "try:\n    import x\nexcept Exception:\n    pass\n\n\nclass K(Exception):\n    def __init__({A}):\n        pass\n\n\ndef pad():\n    one()\n    two()\n{B}", INIT, NEW),
        case("ABC", "from abc import ABC, abstractmethod\n\n\nclass K(ABC):\n    def __init__({A}):\n        pass\n\n\ndef pad():\n    one()\n    two()\n{B}", INIT, NEW),
        case("a plain local class", "__all__ = [\"B\", \"K\"]\n\n\nclass B(object):\n    \"\"\"B has an __init__.\"\"\"\n\n    def __init__(self):\n        pass\n\n\nclass K(B):\n    def __init__({A}):\n        pass\n\n\ndef pad():\n    one()\n    two()\n{B}", INIT, NEW),
        case("cyclic bases, all of this file", "class B(K):\n    pass\n\n\nclass K(B):\n    def __init__({A}):\n        pass\n\n\ndef pad():\n    one()\n    two()\n{B}", INIT, NEW),
        case("annotations", "class K:\n    def __init__({A}):\n        pass\n\n\nx: K = None\n\n\ndef g(x: K, y: K = None) -> K:\n    pass\n\n\ndef pad():\n    one()\n    two()\n{B}", INIT, NEW),
        case("a method calls it", CLASS, INIT, ("", "\n\nclass F:\n    def make(self):\n        return K(1, b=2)\n")),
    ] {
        c.assert_finds(&["K"]);
    }
}

#[rustfmt::skip]
#[test]
fn quiet_when_a_constructor_is_unsure() {
    for c in [
        case("**kwargs", CLASS, ("self, a, b=1, **kw", "self, a, c=1, **kw"), NEW),
        case("__new__", "class K:\n    def __new__(cls, *a, **kw):\n        return object.__new__(cls)\n\n    def __init__({A}):\n        pass\n\n\ndef pad():\n    one()\n    two()\n{B}", INIT, NEW),
        case("__new__ in a base", "class B:\n    def __new__(cls, *a, **kw):\n        return object.__new__(cls)\n\n\nclass K(B):\n    def __init__({A}):\n        pass\n\n\ndef pad():\n    one()\n    two()\n{B}", INIT, NEW),
        case("metaclass", "class K(metaclass=M):\n    def __init__({A}):\n        pass\n\n\ndef pad():\n    one()\n    two()\n{B}", INIT, NEW),
        case("metaclass of a base", "class B(metaclass=M):\n    pass\n\n\nclass K(B):\n    def __init__({A}):\n        pass\n\n\ndef pad():\n    one()\n    two()\n{B}", INIT, NEW),
        case("external base", "from lib import B\n\n\nclass K(B):\n    def __init__({A}):\n        pass\n\n\ndef pad():\n    one()\n    two()\n{B}", INIT, NEW),
        case("base of a module", "import lib\n\n\nclass K(lib.B):\n    def __init__({A}):\n        pass\n\n\ndef pad():\n    one()\n    two()\n{B}", INIT, NEW),
        case("another module's ABC", "from lib import ABC\n\n\nclass K(ABC):\n    def __init__({A}):\n        pass\n\n\ndef pad():\n    one()\n    two()\n{B}", INIT, NEW),
        case("cyclic bases, one external", "class A(B):\n    pass\n\n\nclass B(A, z.C):\n    pass\n\n\nclass K(A):\n    def __init__({A}):\n        pass\n\n\ndef pad():\n    one()\n    two()\n{B}", INIT, NEW),
        case("rebound base", "class B:\n    pass\n\n\nB = wrap(B)\n\n\nclass K(B):\n    def __init__({A}):\n        pass\n\n\ndef pad():\n    one()\n    two()\n{B}", INIT, NEW),
        case("decorated base", "@deco\nclass B:\n    pass\n\n\nclass K(B):\n    def __init__({A}):\n        pass\n\n\ndef pad():\n    one()\n    two()\n{B}", INIT, NEW),
        case("rebound Exception", "Exception = wrap()\n\n\nclass K(Exception):\n    def __init__({A}):\n        pass\n\n\ndef pad():\n    one()\n    two()\n{B}", INIT, NEW),
        case("decorated class", "@deco\nclass K:\n    def __init__({A}):\n        pass\n\n\ndef pad():\n    one()\n    two()\n{B}", INIT, NEW),
        case("dataclass", "@dataclass\nclass K:\n    def __init__({A}):\n        pass\n\n\ndef pad():\n    one()\n    two()\n{B}", INIT, NEW),
        case("decorated __init__", "class K:\n    @inject\n    def __init__({A}):\n        pass\n\n\ndef pad():\n    one()\n    two()\n{B}", INIT, NEW),
        case("two __init__", "class K:\n    def __init__({A}):\n        pass\n\n    def __init__(self, a, b=1):\n        pass\n\n\ndef pad():\n    one()\n    two()\n{B}", INIT, NEW),
        case("__init__ under a condition", "class K:\n    def __init__({A}):\n        pass\n\n    if old:\n\n        def __init__(self, a, b=1):\n            pass\n\n\ndef pad():\n    one()\n    two()\n{B}", INIT, NEW),
        case("wrapped class", "class K:\n    def __init__({A}):\n        pass\n\n\nK = wrap(K)\n\n\ndef pad():\n    one()\n    two()\n{B}", INIT, NEW),
        case("assigned __init__", "class K:\n    def __init__({A}):\n        pass\n\n\nK.__init__ = f\n\n\ndef pad():\n    one()\n    two()\n{B}", INIT, NEW),
        case("setattr", "class K:\n    def __init__({A}):\n        pass\n\n\nsetattr(K, name, f)\n\n\ndef pad():\n    one()\n    two()\n{B}", INIT, NEW),
        case("same name as a function", "class K:\n    def __init__({A}):\n        pass\n\n\ndef K(a, b=1):\n    pass\n\n\ndef pad():\n    one()\n    two()\n{B}", INIT, NEW),
        case("defined twice", "class K:\n    def __init__({A}):\n        pass\n\n\nclass K:\n    pass\n\n\ndef pad():\n    one()\n    two()\n{B}", INIT, NEW),
        case("a parameter hides it", CLASS, INIT, ("", "\n\ndef h(K):\n    return K(1, b=2)\n")),
        case("a local hides it", CLASS, INIT, ("", "\n\ndef h():\n    K = pick()\n    return K(1, b=2)\n")),
        case("a local class hides it", CLASS, INIT, ("", "\n\ndef h():\n    class K(J):\n        pass\n\n    return K(1, b=2)\n")),
        case("a type parameter hides it", CLASS, INIT, ("", "\n\ndef h[K](x):\n    return K(1, b=2)\n")),
        case("a type alias hides it", CLASS, INIT, ("", "\n\ntype K = J\nx = K(1, b=2)\n")),
        case("*args call", CLASS, INIT, ("", "\n\ndef h(*xs):\n    return K(*xs, b=2)\n")),
        case("TypeError is expected", CLASS, INIT, ("", "\n\ndef h():\n    with pytest.raises(TypeError):\n        K(1, b=2)\n")),
        case("new required parameter: a known gap", CLASS, ("self, a, b=1", "self, a, c, b=1"), NEW),
        case("the changing side left a bad call", "class K:\n    def __init__({A}):\n        pass\n\n\ndef g():\n    return K(1, b=2)\n\n\ndef pad():\n    one()\n    two()\n{B}", INIT, NEW),
    ] {
        c.assert_finds(&[]);
    }
}

#[test]
fn follows_an_import_of_the_class() {
    let [base, changed, _] = case("", CLASS, INIT, NEW).versions();
    let old = "from x import K\n\n\ndef g():\n    return K(1)\n";
    let new = format!("{old}{}", NEW.1);
    let want = Some(("y.py", "K"));
    two_files_of([&base, &changed], "y.py", [old, &new], want);
    let other = |s: &str| s.replace("from x", "from z");
    two_files_of([&base, &changed], "y.py", [&other(old), &other(&new)], None);
}

#[rustfmt::skip]
#[test]
fn reports_a_lost_keyword_argument_of_a_method() {
    for c in [
        case("renamed", METHOD, INIT, SELF),
        case("removed", METHOD, ("self, a, b=1", "self, a"), SELF),
        case("new required parameter", METHOD, ("self, a, b=1", "self, a, c, b=1"), SELF),
        case("async", "class C:\n    async def k({A}):\n        return a\n\n    def pad(self):\n        one()\n        two()\n{B}", INIT, ("", "\n    async def h(self):\n        return await self.k(1, b=2)\n")),
        case("staticmethod", "class C:\n    @staticmethod\n    def k({A}):\n        return a\n\n    def pad(self):\n        one()\n        two()\n{B}", RENAME, SELF),
        case("classmethod", "class C:\n    @classmethod\n    def k({A}):\n        return a\n\n    def pad(self):\n        one()\n        two()\n{B}", ("cls, a, b=1", "cls, a, c=1"), SELF),
        case("override", "from typing import override\n\n\nclass C:\n    @override\n    def k({A}):\n        return a\n\n    def pad(self):\n        one()\n        two()\n{B}", INIT, SELF),
        case("functools.cache", "import functools\n\n\nclass C:\n    @functools.cache\n    def k({A}):\n        return a\n\n    def pad(self):\n        one()\n        two()\n{B}", INIT, SELF),
        case("dataclass", "@dataclass(frozen=True)\nclass C:\n    def k({A}):\n        return a\n\n    def pad(self):\n        one()\n        two()\n{B}", INIT, SELF),
        case("in a closure", METHOD, INIT, ("", "\n    def h(self):\n        def g(x):\n            return self.k(x, b=2)\n\n        return g\n")),
        case("in a lambda", METHOD, INIT, ("", "\n    def h(self):\n        return lambda: self.k(1, b=2)\n")),
        case("in a property", METHOD, INIT, ("", "\n    @property\n    def h(self):\n        return self.k(1, b=2)\n")),
        case("external base", "class C(lib.Base):\n    def k({A}):\n        return a\n\n    def pad(self):\n        one()\n        two()\n{B}", INIT, SELF),
        case("a subclass that doesn't override it", "class D(C):\n    def j(self):\n        pass\n\n\nclass C:\n    def k({A}):\n        return a\n\n    def pad(self):\n        one()\n        two()\n{B}", INIT, SELF),
        case("another class's k", "class D:\n    def k(self):\n        pass\n\n\nclass C:\n    def k({A}):\n        return a\n\n    def pad(self):\n        one()\n        two()\n{B}", INIT, SELF),
    ] {
        c.assert_finds(&["k"]);
    }
}

#[test]
fn two_classes_with_the_same_method_are_two_findings() {
    const TWO: &str = "class C:\n    def k({A}):\n        return a\n\n    def pad(self):\n        one()\n        two()\n\n    def h(self):\n        return self.k({B})\n\n    def end(self):\n        one()\n        two()\n\n\nclass D:\n    def k({A}):\n        return a\n\n    def pad(self):\n        one()\n        two()\n\n    def h(self):\n        return self.k({B})\n";
    case("C.k and D.k", TWO, INIT, ("1", "1, b=2")).assert_finds(&["k", "k"]);
}

#[rustfmt::skip]
#[test]
fn quiet_when_a_method_is_unsure() {
    for c in [
        case("**kwargs", METHOD, ("self, a, b=1, **kw", "self, a, c=1, **kw"), SELF),
        case("another object's k", METHOD, INIT, ("", "\n    def h(self, other):\n        return other.k(1, b=2)\n")),
        case("an attribute's k", METHOD, INIT, ("", "\n    def h(self):\n        return self.x.k(1, b=2)\n")),
        case("self.k in another class", METHOD, INIT, ("", "\n\nclass D(Base):\n    def h(self):\n        return self.k(1, b=2)\n")),
        case("self.k in a function", METHOD, INIT, ("", "\n\ndef h(self):\n    return self.k(1, b=2)\n")),
        case("assigned to the instance", "class C:\n    def k({A}):\n        return a\n\n    def pad(self):\n        self.k = f\n        two()\n{B}", INIT, SELF),
        case("assigned in a tuple", "class C:\n    def k({A}):\n        return a\n\n    def pad(self):\n        self.j, self.k = f\n        two()\n{B}", INIT, SELF),
        case("assigned to the class", "def f(c):\n    c.k = f\n\n\nclass C:\n    def k({A}):\n        return a\n\n    def pad(self):\n        one()\n        two()\n{B}", INIT, SELF),
        case("setattr", "class C:\n    def k({A}):\n        return a\n\n    def pad(self):\n        setattr(self, n, f)\n        two()\n{B}", INIT, SELF),
        case("__getattribute__", "class C:\n    def __getattribute__(self, n):\n        return f\n\n    def k({A}):\n        return a\n\n    def pad(self):\n        one()\n        two()\n{B}", INIT, SELF),
        case("property", "class C:\n    @property\n    def k({A}):\n        return a\n\n    def pad(self):\n        one()\n        two()\n{B}", INIT, SELF),
        case("unknown decorator", "class C:\n    @deco\n    def k({A}):\n        return a\n\n    def pad(self):\n        one()\n        two()\n{B}", INIT, SELF),
        case("wrapped in the class", "class C:\n    def k({A}):\n        return a\n\n    k = wrap(k)\n\n    def pad(self):\n        one()\n        two()\n{B}", INIT, SELF),
        case("defined twice", "class C:\n    def k({A}):\n        return a\n\n    def k(self, a, b=1):\n        return b\n\n    def pad(self):\n        one()\n        two()\n{B}", INIT, SELF),
        case("class defined twice", "class C:\n    pass\n\n\nclass C:\n    def k({A}):\n        return a\n\n    def pad(self):\n        one()\n        two()\n{B}", INIT, SELF),
        case("decorated class", "@deco\nclass C:\n    def k({A}):\n        return a\n\n    def pad(self):\n        one()\n        two()\n{B}", INIT, SELF),
        case("metaclass", "class C(metaclass=M):\n    def k({A}):\n        return a\n\n    def pad(self):\n        one()\n        two()\n{B}", INIT, SELF),
        case("overriding subclass", "class D(C):\n    def k(self, a, b=1):\n        return b\n\n\nclass C:\n    def k({A}):\n        return a\n\n    def pad(self):\n        one()\n        two()\n{B}", INIT, SELF),
        case("subclass with a mixin", "class M:\n    def k(self, a, b=1):\n        return b\n\n\nclass D(M, C):\n    pass\n\n\nclass C:\n    def k({A}):\n        return a\n\n    def pad(self):\n        one()\n        two()\n{B}", INIT, SELF),
        case("subclass that assigns it", "class D(C):\n    k = f\n\n\nclass C:\n    def k({A}):\n        return a\n\n    def pad(self):\n        one()\n        two()\n{B}", INIT, SELF),
        case("a nested def has its own self", METHOD, INIT, ("", "\n    def h(self):\n        def g(self):\n            return self.k(1, b=2)\n\n        return g\n")),
        case("a lambda has its own self", METHOD, INIT, ("", "\n    def h(self):\n        return lambda self: self.k(1, b=2)\n")),
        case("a nested class", METHOD, INIT, ("", "\n    def h(self):\n        class D:\n            def g(this):\n                return self.k(1, b=2)\n\n        return D\n")),
        case("self is rebound", METHOD, INIT, ("", "\n    def h(self):\n        self = other()\n        return self.k(1, b=2)\n")),
        case("self is rebound by a loop", METHOD, INIT, ("", "\n    def h(self):\n        for self in xs:\n            self.k(1, b=2)\n")),
        case("the calling method is static", METHOD, INIT, ("", "\n    @staticmethod\n    def h(self):\n        return self.k(1, b=2)\n")),
        case("the calling method is a classmethod", METHOD, INIT, ("", "\n    @classmethod\n    def h(self):\n        return self.k(1, b=2)\n")),
        case("self is not the first parameter", METHOD, INIT, ("", "\n    def h(this, self):\n        return self.k(1, b=2)\n")),
        case("*args call", METHOD, INIT, ("", "\n    def h(self, *xs):\n        return self.k(*xs, b=2)\n")),
        case("TypeError is handled", METHOD, INIT, ("", "\n    def h(self):\n        try:\n            return self.k(1, b=2)\n        except TypeError:\n            return None\n")),
        case("the changing side left a bad call", "class C:\n    def k({A}):\n        return a\n\n    def pad(self):\n        self.k(1, b=2)\n        two()\n{B}", INIT, SELF),
        case("the same problem in base", "class C:\n    def k({A}):\n        return a\n\n    def pad(self):\n        self.k(1, b=2)\n        two()\n{B}", ("self, a, c=1", "self, a, d=1"), SELF),
    ] {
        c.assert_finds(&[]);
    }
}

#[test]
fn quiet_when_a_subclass_in_another_file_may_override_the_method() {
    let [base, changed, called] = case("", METHOD, INIT, SELF).versions();
    let sub = |import: &str, base: &str, method: &str| {
        format!("{import}\n\n\nclass D({base}):\n    def {method}(self, a, b=1):\n        pass\n")
    };
    for (file, found_one) in [
        (sub("from x import C", "C", "k"), false),
        (sub("from x import C as B", "B", "k"), false),
        (sub("import x", "x.C", "k"), false),
        (sub("from x import C", "C", "j"), true),
        (sub("from x import E", "E", "k"), true),
    ] {
        let edited = format!("{file}\n\ny = 1\n");
        for (side, ours, theirs) in [
            (MergeSide::Ours, &changed, &called),
            (MergeSide::Theirs, &called, &changed),
        ] {
            let files = [
                FileVersions {
                    path: "x.py",
                    base: &base,
                    ours,
                    theirs,
                    merged: &git_merge("subclass", &base, ours, theirs),
                },
                FileVersions {
                    path: "y.py",
                    base: &file,
                    ours: &edited,
                    theirs: &file,
                    merged: &edited,
                },
            ];
            let want: Vec<Found> = found_one
                .then(|| mismatch(Some("x.py"), "k", side))
                .into_iter()
                .collect();
            assert_eq!(found(check_merge(&files)), want, "{side:?}\n{file}");
        }
    }
}

#[test]
fn quiet_when_both_sides_change_the_class() {
    for (c, call) in [
        (case("constructor", CLASS, INIT, NEW), NEW.1),
        (case("method", METHOD, INIT, SELF), SELF.1),
    ] {
        let [base, ours, _] = c.versions();
        let theirs = format!("{ours}{}", call.replace("b=2", "c=2"));
        for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
            let merged = git_merge(c.name, &base, o, t);
            assert_eq!(found(check(Language::Python, &base, o, t, &merged)), []);
        }
    }
}

#[test]
fn message_names_the_class_of_a_method() {
    for (c, shown) in [
        (case("constructor", CLASS, INIT, NEW), "`K`"),
        (case("method", METHOD, INIT, SELF), "`C.k`"),
    ] {
        let [base, ours, theirs] = c.versions();
        let merged = git_merge(c.name, &base, &ours, &theirs);
        let found = check(Language::Python, &base, &ours, &theirs, &merged);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(
            found[0].message,
            format!(
                "ours changed the parameters of {shown}, but theirs added 1 call with keyword \
                 arguments it no longer accepts (`b`), and the merge kept it"
            )
        );
    }
}

// Calls through a module.

/// Asserts on the findings in `y.py`, to which one side adds `call`, below
/// `head`, while the other renames `b` of `k` in `home`: one if `finds`.
fn module_case(home: &str, head: &str, call: &str, extra: &[(&str, &str)], finds: bool) {
    let [base, changed, _] = case("", K, RENAME, CALL).versions();
    let old = format!("{head}\n\ndef g():\n    one()\n    two()\n");
    let new = format!("{old}\n\n{call}");
    for (side, findings) in files_of(home, [&base, &changed], "y.py", [&old, &new], extra) {
        let want: Vec<Found> = finds
            .then(|| mismatch(Some("y.py"), "k", side))
            .into_iter()
            .collect();
        assert_eq!(found(findings), want, "{home}, {side:?}\n{new}");
    }
}

#[rustfmt::skip]
#[test]
fn follows_a_call_through_a_module() {
    for (home, head, call) in [
        ("x.py", "import x\n", "def h():\n    return x.k(1, b=2)\n"),
        ("x.py", "import x as m\n", "def h():\n    return m.k(1, b=2)\n"),
        ("x.py", "import os, x\n", "def h():\n    return x.k(1, b=2)\n"),
        ("x/__init__.py", "import x\n", "def h():\n    return x.k(1, b=2)\n"),
        ("pkg/x.py", "import pkg.x\n", "def h():\n    return pkg.x.k(1, b=2)\n"),
        ("pkg/x.py", "import pkg.x as m\n", "def h():\n    return m.k(1, b=2)\n"),
        ("src/pkg/x.py", "import pkg.x\n", "def h():\n    return pkg.x.k(1, b=2)\n"),
        ("src/pkg/x.py", "import pkg.x as m\n", "def h():\n    return m.k(1, b=2)\n"),
        ("pkg/x.py", "import pkg.x\nimport pkg.z\n", "def h():\n    return pkg.x.k(1, b=2)\n"),
        // The bare name `k` is unsure in these two.
        ("x.py", "import x\n", "class C:\n    def k(self):\n        return x.k(1, b=2)\n"),
        ("x.py", "import x\n", "k = x.k(1, b=2)\n"),
        // Uses of the name `x` that leave the module alone.
        ("x.py", "import x\nfrom x import j\nfrom z import x as w\n", "def h(p):\n    p.x = f(x=1)\n    return x.k(1, b=2)\n"),
        ("x.py", "import x\n", "def h():\n    x.j = 1\n    return x.k(1, b=2)\n"),
    ] {
        module_case(home, head, call, &[], true);
    }
    // An `__init__.py` that doesn't mention the module.
    let init = [("pkg/__init__.py", "from .z import j\n")];
    module_case("pkg/x.py", "import pkg.x\n", "def h():\n    return pkg.x.k(1, b=2)\n", &init, true);
    // A file the other side adds.
    two_files("y.py", "", "import x\n\n\ndef h():\n    return x.k(1, b=2)\n", Some("y.py"));
}

#[test]
fn follows_a_call_of_a_class_through_a_module() {
    let old = "import x\n\n\ndef g():\n    return x.K(1)\n";
    let new = format!("{old}\n\ndef h():\n    return x.K(1, b=2)\n");
    let [base, changed, _] = case("", CLASS, INIT, NEW).versions();
    let want = Some(("y.py", "K"));
    two_files_of([&base, &changed], "y.py", [old, &new], want);
    // `__new__` decides what the call accepts.
    let with_new = |s: &str| {
        let new = "class K:\n    def __new__(cls, *a, **kw):\n        return object.__new__(cls)\n\n";
        s.replace("class K:\n", new)
    };
    let versions = [&*with_new(&base), &with_new(&changed)];
    two_files_of(versions, "y.py", [old, &new], None);
    // The caller replaces the constructor.
    let assigns = |s: &str| s.replace("import x\n", "import x\n\nx.K.__init__ = f\n");
    let caller = [&*assigns(old), &assigns(&new)];
    two_files_of([&base, &changed], "y.py", caller, None);
}

#[test]
fn both_ways_to_call_make_one_finding() {
    let [base, changed, _] = case("", K, RENAME, CALL).versions();
    let old = "import x\nfrom x import k\n";
    let new = format!("{old}\n\ndef h():\n    return k(1, b=2) + x.k(1, b=2)\n");
    for (side, findings) in files_of("x.py", [&base, &changed], "y.py", [old, &new], &[]) {
        assert_eq!(findings.len(), 1, "{side:?}: {findings:?}");
        let message = &findings[0].message;
        assert!(message.contains("added 2 calls with"), "{message}");
        assert!(message.contains("(`b`)"), "{message}");
    }
}

#[rustfmt::skip]
#[test]
fn quiet_when_a_module_call_is_unsure() {
    const H: &str = "def h():\n    return x.k(1, b=2)\n";
    for (head, call) in [
        // Another target.
        ("import other\n", "def h():\n    return other.k(1, b=2)\n"),
        ("import x\n", "class C:\n    def h(self):\n        return self.x.k(1, b=2)\n"),
        ("import x\n", "def h():\n    return x.y.k(1, b=2)\n"),
        // The name is bound to something else.
        ("import x\n", "def h(x):\n    return x.k(1, b=2)\n"),
        ("import x\n", "def h():\n    x = make()\n    return x.k(1, b=2)\n"),
        ("import x\n", "def h():\n    for x in xs:\n        x.k(1, b=2)\n"),
        ("import x\n", "h = [x.k(1, b=2) for x in xs]\n"),
        ("import x\n", "h = lambda x: x.k(1, b=2)\n"),
        ("import x\n", "def h():\n    with f() as x:\n        x.k(1, b=2)\n"),
        ("import x\n", "def h():\n    global x\n    return x.k(1, b=2)\n"),
        ("import x\n", "def h():\n    from z import x\n\n    return x.k(1, b=2)\n"),
        ("import x\n", "def h():\n    import z as x\n\n    return x.k(1, b=2)\n"),
        ("import x\nfrom z import x\n", H),
        ("import x\nimport z as x\n", H),
        ("import x\nfrom z import *\n", H),
        // The import may not run.
        ("", "def h():\n    import x\n\n    return x.k(1, b=2)\n"),
        ("try:\n    import x\nexcept ImportError:\n    pass\n", H),
        ("if old:\n    import x\n", H),
        // Not followed.
        ("from . import x\n", H),
        // `x.k` may be replaced.
        ("import x\n\nx.k = f\n", H),
        ("import x\n\ndel x.k\n", H),
        ("import x\n\nx.j, x.k = f\n", H),
        ("import x\n", "def h(monkeypatch):\n    monkeypatch.setattr(x, \"k\", f)\n    x.k(1, b=2)\n"),
        ("import x\n", "@patch(\"x.k\")\ndef h(m):\n    x.k(1, b=2)\n"),
        ("import sys\nimport x\n\nsys.modules[\"x\"] = f\n", H),
        ("import x\n\nuse(x)\n", H),
        // The call.
        ("import x\n", "def h(*xs):\n    return x.k(*xs, b=2)\n"),
        ("import x\n", "def h(**kw):\n    return x.k(1, b=2, **kw)\n"),
        ("import x\n", "def h():\n    try:\n        return x.k(1, b=2)\n    except TypeError:\n        return None\n"),
        ("import x\n", "def h():\n    return x.k(a=1)\n"),
    ] {
        module_case("x.py", head, call, &[], false);
    }
    // Two files may be the module.
    let package = [("x/__init__.py", "one()\n")];
    module_case("x.py", "import x\n", H, &package, false);
    // The package may bind `x` to something else, or the caller does.
    let call = "def h():\n    return pkg.x.k(1, b=2)\n";
    let init = [("pkg/__init__.py", "from .x import x\n")];
    module_case("pkg/x.py", "import pkg.x\n", call, &init, false);
    module_case("pkg/x.py", "import pkg.x\n\npkg.x = f\n", call, &[], false);
    module_case("pkg/x.py", "import pkg.x\nimport z as pkg\n", call, &[], false);
}

#[test]
fn quiet_when_the_module_call_was_already_there() {
    let old = "import x\n\n\ndef g():\n    return x.k(1, b=2)\n";
    let new = format!("{old}\n\ndef h():\n    return x.k(1, b=3)\n");
    two_files("y.py", old, &new, None);
}

// Decorators from modules the merge does not change.

/// The unchanged files of a repository, as (path, text), and the paths each
/// `read` asked for.
struct Repo<'a> {
    files: &'a [(&'a str, &'a str)],
    reads: RefCell<Vec<Vec<String>>>,
}

impl<'a> Repo<'a> {
    fn new(files: &'a [(&'a str, &'a str)]) -> Self {
        let reads = RefCell::default();
        Repo { files, reads }
    }
}

impl RepoFiles for Repo<'_> {
    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        self.reads.borrow_mut().push(paths.to_vec());
        let text = |p: &String| self.files.iter().find(|(path, _)| path == p);
        paths
            .iter()
            .map(|p| text(p).map(|(_, text)| text.to_string()))
            .collect()
    }
}

const LOGGED: &str = "import functools\n\n\ndef logged(fn):\n    @functools.wraps(fn)\n    def w(*args, **kwargs):\n        return fn(*args, **kwargs)\n\n    return w\n";
/// The same name, but it passes one more argument.
const SHIFTS: &str = "def logged(fn):\n    return lambda *a: fn(1, *a)\n";
const FROM: &str = "from deco import logged";

/// Asserts on the findings when one side renames `b` of `k` in `x.py`, which
/// starts with `import` and decorates `k` with `@{decorator}`, and the other
/// adds `x.k(1, b=2)` to `y.py`: one if `finds`.
fn decorated_case(
    import: &str,
    decorator: &str,
    extra: &[(&str, &str)],
    repo: Option<&[(&str, &str)]>,
    finds: bool,
) {
    let home = |params: &str| {
        format!("{import}\n\n\n@{decorator}\ndef k({params}):\n    return a\n\n\ndef pad():\n    one()\n    two()\n")
    };
    let (base, changed) = (home(RENAME.0), home(RENAME.1));
    let old = "import x\n\n\ndef g():\n    one()\n    two()\n";
    let new = format!("{old}\n\ndef h():\n    return x.k(1, b=2)\n");
    let repo = repo.map(Repo::new);
    let runs = files_in(
        "x.py",
        [&base, &changed],
        "y.py",
        [old, &new],
        extra,
        repo.as_ref(),
    );
    for (side, findings) in runs {
        let want: Vec<Found> = finds
            .then(|| mismatch(Some("y.py"), "k", side))
            .into_iter()
            .collect();
        assert_eq!(found(findings), want, "{side:?}\n{base}");
    }
    if let Some(repo) = repo {
        // At most one read for each of the two side orders.
        let reads = repo.reads.borrow();
        assert!(reads.len() <= 2, "{reads:?}");
    }
}

#[test]
fn reads_an_unchanged_decorator_module() {
    let module: &[(&str, &str)] = &[("deco.py", LOGGED)];
    let package: &[(&str, &str)] = &[("deco/__init__.py", LOGGED)];
    for (import, decorator, repo) in [
        (FROM, "logged", module),
        ("from .deco import logged", "logged", module),
        ("from deco import logged as l", "l", module),
        (FROM, "logged", package),
    ] {
        decorated_case(import, decorator, &[], Some(repo), true);
    }
}

#[test]
fn reads_an_unchanged_decorator_module_for_a_method() {
    let home = |params: &str, added: &str| {
        format!("{FROM}\n\n\nclass C:\n    @logged\n    def k(self, {params}):\n        return a\n\n    def pad(self):\n        one()\n        two()\n{added}")
    };
    let call = "\n    def h(self):\n        return self.k(1, b=2)\n";
    let base = home(RENAME.0, "");
    let changed = home(RENAME.1, "");
    let called = home(RENAME.0, call);
    for (deco, finds) in [(LOGGED, true), (SHIFTS, false)] {
        let files = [("deco.py", deco)];
        for (side, ours, theirs) in [
            (MergeSide::Ours, &changed, &called),
            (MergeSide::Theirs, &called, &changed),
        ] {
            let merged = git_merge("method", &base, ours, theirs);
            let versions = FileVersions {
                path: "x.py",
                base: &base,
                ours,
                theirs,
                merged: &merged,
            };
            let want: Vec<Found> = finds
                .then(|| mismatch(Some("x.py"), "k", side))
                .into_iter()
                .collect();
            let findings = check_merge_in(&[versions], &Repo::new(&files));
            assert_eq!(found(findings), want, "{side:?}\n{merged}");
        }
    }
}

#[test]
fn quiet_when_the_decorator_module_is_unsure() {
    let repos: [&[(&str, &str)]; 4] = [
        &[("deco.py", SHIFTS)],
        &[("deco.py", "def logged(fn:\n    return fn\n")],
        &[],
        // Either may be the module.
        &[("deco.py", LOGGED), ("src/deco.py", LOGGED)],
    ];
    for repo in repos {
        decorated_case(FROM, "logged", &[], Some(repo), false);
    }
}

#[test]
fn the_merge_wins_over_the_repository() {
    let repo = [("deco.py", LOGGED)];
    decorated_case(FROM, "logged", &[("deco.py", SHIFTS)], Some(&repo), false);
}

#[test]
fn quiet_without_a_repository() {
    decorated_case(FROM, "logged", &[], None, false);
}

// `super().__init__(..)` in a direct subclass.

const SUPER: (&str, &str) = (
    "",
    "\n\nclass D(K):\n    def __init__(self):\n        super().__init__(1, b=2)\n",
);
/// The bead's case.
const B: [&str; 2] = [
    "class B:\n    def __init__(self, size=1):\n        self.size = size\n",
    "class B:\n    def __init__(self, width=1):\n        self.size = width\n",
];
const D: &str =
    "from a import B\n\n\nclass D(B):\n    def __init__(self):\n        super().__init__(size=2)\n";

/// Asserts on the findings when one side changes `a.py` and the other `u.py`,
/// each as [old, new], beside the `extra` files: one in `u.py` if `finds`.
fn super_case(name: &str, a: [&str; 2], u: [&str; 2], extra: &[(&str, &str)], finds: bool) {
    for (side, findings) in files_of("a.py", a, "u.py", u, extra) {
        let want: Vec<Found> = finds
            .then(|| mismatch(Some("u.py"), "B", side))
            .into_iter()
            .collect();
        assert_eq!(found(findings), want, "{name}, {side:?}\n{}\n{}", a[1], u[1]);
    }
}

#[rustfmt::skip]
#[test]
fn reports_a_keyword_super_passes_to_a_changed_constructor() {
    let u = "u = 0\n";
    super_case("the bead's case", B, [u, D], &[], true);
    super_case("a new file", B, ["", D], &[], true);
    super_case("relative import", B, [u, &D.replace("from a", "from .a")], &[], true);
    super_case("removed", [B[0], "class B:\n    def __init__(self):\n        pass\n"], [u, D], &[], true);
    let keyword_only = "class B:\n    def __init__(self, *, width=1):\n        self.size = width\n";
    super_case("keyword-only under a new name", [B[0], keyword_only], [u, D], &[], true);
    super_case("under an if", B, [u, &D.replace("        super()", "        if u:\n            super()")], &[], true);
    super_case("a comment beside the base", B, [u, &D.replace("(B)", "(\n    B,  # base\n)")], &[], true);
    super_case("a subclass of it", B, [u, &format!("{D}\n\nclass E(D):\n    pass\n")], &[], true);
    super_case("another subclass, without super", B, [u, &format!("{D}\n\nclass E(B, C):\n    pass\n")], &[], true);
    // Several bases, but not `D` or one of its subclasses.
    let other = [("c.py", "class X(Y, Z):\n    pass\n"), ("s.py", "class S:\n    def __init__(self):\n        setattr(self, \"n\", 1)\n")];
    super_case("unrelated classes", B, [u, D], &other, true);
    for c in [
        case("one file", CLASS, INIT, SUPER),
        case("removed, one file", CLASS, ("self, a, b=1", "self, a"), SUPER),
        case("ABC", "from abc import ABC\n\n\nclass K(ABC):\n    def __init__({A}):\n        pass\n\n\ndef pad():\n    one()\n    two()\n{B}", INIT, SUPER),
        case("beside an old call that fits", "class K:\n    def __init__({A}):\n        pass\n\n\nclass C(K):\n    def __init__(self):\n        super().__init__(1)\n\n\ndef pad():\n    one()\n    two()\n{B}", INIT, SUPER),
    ] {
        c.assert_finds(&["K"]);
    }
}

#[test]
fn a_super_call_beside_a_plain_call_is_one_finding() {
    let u = format!("{D}\n\nx = B(size=2)\n");
    for (side, findings) in files_of("a.py", B, "u.py", ["u = 0\n", &u], &[]) {
        assert_eq!(findings.len(), 1, "{side:?}: {findings:?}");
        let message = &findings[0].message;
        assert!(message.contains("added 2 calls with"), "{message}");
    }
}

#[test]
fn message_of_a_super_call_names_both_changes() {
    for (side, findings) in files_of("a.py", B, "u.py", ["u = 0\n", D], &[]) {
        let (changed, called) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(
            findings[0].message,
            format!(
                "{changed} changed the parameters of `B`, but {called} added 1 call with keyword \
                 arguments it no longer accepts (`size`), and the merge kept it"
            )
        );
    }
}

#[rustfmt::skip]
#[test]
fn quiet_when_a_super_call_is_unsure() {
    let u = "u = 0\n";
    let quiet = |name: &str, new: &str| super_case(name, B, [u, new], &[], false);
    let class = |head: &str| D.replace("class D(B):\n", head);
    let body = |call: &str| D.replace("super().__init__(size=2)", call);

    // The calling class.
    for (name, new) in [
        ("two bases", class("class D(B, C):\n")),
        ("two bases, the other first", class("class D(C, B):\n")),
        ("metaclass", class("class D(B, metaclass=M):\n")),
        ("class keyword", class("class D(B, k=1):\n")),
        ("splat bases", class("class D(B, *bases):\n")),
        ("another base", class("class D(C):\n")),
        ("type parameter", class("class D[T](B):\n")),
        ("decorated class", class("@wrap\nclass D(B):\n")),
        ("decorated __init__", class("class D(B):\n    @wrap\n")),
        ("two __init__", class("class D(B):\n    def __init__(self):\n        pass\n\n")),
        ("wrapped __init__", format!("{D}\n    __init__ = wrap(__init__)\n")),
        ("__new__", class("class D(B):\n    def __new__(cls):\n        return object.__new__(cls)\n\n")),
        ("defined twice", format!("{D}\n\nclass D(B):\n    pass\n")),
        ("conditional", D.replace("class D(B):\n    def __init__(self):\n        super", "if u:\n    class D(B):\n        def __init__(self):\n            super")),
        ("another method", D.replace("def __init__", "def reset")),
        ("base from another module", D.replace("from a", "from z")),
        ("base under another name", D.replace("import B", "import C as B")),
        ("star import", D.replace("import B", "import *")),
        ("star import beside it", format!("from z import *\n{D}")),
        ("base rebound", D.replace("import B\n", "import B\n\nB = wrap(B)\n")),
        ("base patched", D.replace("import B\n", "import B\n\nB.__init__ = f\n")),
        ("super imported", format!("from z import super\n{D}")),
        ("super defined", format!("def super():\n    pass\n\n\n{D}")),
        ("super a parameter", D.replace("(self)", "(self, super)")),
        ("setattr", format!("{D}\n\nsetattr(D, n, f)\n")),
    ] {
        quiet(name, &new);
    }

    // The call.
    for (name, call) in [
        ("**kwargs", "super().__init__(size=2, **kw)"),
        ("*args", "super().__init__(*xs, size=2)"),
        ("super with arguments", "super(D, self).__init__(size=2)"),
        ("try", "try:\n            super().__init__(size=2)\n        except Exception:\n            pass"),
        ("with", "with suppress(E):\n            super().__init__(size=2)"),
        ("lambda", "self.f = lambda: super().__init__(size=2)"),
        ("nested def", "def f():\n            super().__init__(size=2)"),
        ("nested class", "class E(Z):\n            def __init__(self):\n                super().__init__(size=2)"),
        ("comprehension", "[super().__init__(size=2) for _ in xs]"),
        ("super shadowed", "super = pick()\n        super().__init__(size=2)"),
        ("another method of super", "super().reset(size=2)"),
        ("another object", "other().__init__(size=2)"),
    ] {
        quiet(name, &body(call));
    }

    // A class with several bases below `D`.
    quiet("diamond", &format!("{D}\n\nclass E(D, C):\n    pass\n"));
    quiet("diamond further down", &format!("{D}\n\nclass M(D):\n    pass\n\n\nclass E(M, C):\n    pass\n"));
    quiet("diamond with splat bases", &format!("{D}\n\nclass E(D, *C):\n    pass\n"));
    for (name, text) in [
        ("diamond in another file", "from u import D\n\n\nclass E(D, C):\n    pass\n"),
        ("diamond through a module", "import u\n\n\nclass E(u.D, C):\n    pass\n"),
        ("diamond through an alias", "from u import D as X\n\n\nclass E(X, C):\n    pass\n"),
        ("replaced from another file", "import a\n\na.B.__init__ = f\n"),
        ("setattr in another file", "import a\n\nsetattr(a.B, \"__init__\", f)\n"),
    ] {
        super_case(name, B, [u, D], &[("e.py", text)], false);
    }

    // The base class.
    let base = |from: &str, to: &str| B.map(|s| s.replace(from, to));
    for (name, [old, new]) in [
        ("**kwargs", base("=1)", "=1, **kw)")),
        ("**kwargs added", [B[0].to_string(), B[1].replace("=1)", "=1, **kw)")]),
        ("external base", base("class B:", "class B(z.C):")),
        ("metaclass of the base", base("class B:", "class B(metaclass=M):")),
        ("decorated base", base("class B:", "@wrap\nclass B:")),
        ("rebound at home", base("= size\n", "= size\n\n\nB = wrap(B)\n").map(|s| s.replace("= width\n", "= width\n\n\nB = wrap(B)\n"))),
        ("__init_subclass__", base("class B:\n", "class B:\n    def __init_subclass__(cls):\n        cls.f = None\n\n")),
    ] {
        super_case(name, [&old, &new], [u, D], &[], false);
    }

    // A call that fits both.
    let both = ["class B:\n    def __init__(self, a=0, size=1):\n        pass\n", "class B:\n    def __init__(self, size=1):\n        pass\n"];
    super_case("a keyword both take", both, [u, D], &[], false);
    let required = "class B:\n    def __init__(self, a, size=1):\n        self.size = size\n";
    super_case("only a new required parameter", [B[0], required], [u, D], &[], false);
}

/// One finding would blame the merge for what a side had already.
#[test]
fn quiet_when_the_super_call_was_already_broken() {
    let quiet = |name: &str, a: [&str; 3], u: [&str; 3]| {
        let merged = [("a.py", a), ("u.py", u)]
            .map(|(path, [base, ours, theirs])| git_merge(path, base, ours, theirs));
        for swap in [false, true] {
            let files = [("a.py", a, &merged[0]), ("u.py", u, &merged[1])].map(
                |(path, [base, x, y], merged)| {
                    let (ours, theirs) = if swap { (y, x) } else { (x, y) };
                    FileVersions {
                        path,
                        base,
                        ours,
                        theirs,
                        merged,
                    }
                },
            );
            assert_eq!(found(check_merge(&files)), [], "{name}, swapped: {swap}");
        }
    };
    let (old, new) = (B[0], B[1]);
    let u = "u = 0\n";
    quiet("one side", [old, new, old], [u, D, u]);
    let below = format!("{old}\n\ndef pad():\n    one()\n\n\nx = 1\n");
    let changed = below.replace(old, new);
    let unrelated = below.replace("x = 1", "x = 2");
    quiet("an unrelated edit", [&below, &changed, &unrelated], [u, D, u]);
    quiet("both rename", [old, new, new], [u, u, D]);
    // `D` was broken in base: it passes `size` to a `width`.
    let third = new.replace("width", "depth");
    let more = format!("{D}\n\nv = 1\n");
    quiet("broken in base", [new, &third, new], [D, D, &more]);
    let second = format!("{D}\n\nclass E(B):\n    def __init__(self):\n        super().__init__(size=3)\n");
    quiet("the changing side left a call", [old, new, old], [D, D, &second]);
    for before in [
        "B.__init__(self, size=2)",
        "super(D, self).__init__(size=2)",
        "with lock:\n            super().__init__(size=2)",
    ] {
        let stale = D.replace("super().__init__(size=2)", before);
        quiet(before, [old, new, old], [&stale, &stale, D]);
    }
    quiet("an edit beside it", [old, new, old], [D, D, &more]);
}
