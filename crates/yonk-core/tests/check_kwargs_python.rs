//! A Python keyword argument one side renames or removes while the other side
//! adds a call that passes it (bead yonk-mqph9). Git merges these clean.
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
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

fn mismatch(path: Option<&str>, side: MergeSide) -> Found {
    let path = path.map(str::to_string);
    (path, FindingKind::ArityMismatch, "k".into(), Some(side))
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
    /// be one finding blamed on the side that made the `a` change, or empty.
    fn assert_finds(&self, one: bool) {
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
            let want: Vec<Found> = one.then(|| mismatch(None, side)).into_iter().collect();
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
        c.assert_finds(true);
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
        c.assert_finds(false);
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
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let ours_changed = side == MergeSide::Ours;
        let pick = |a, b| if ours_changed { (a, b) } else { (b, a) };
        let (ours, theirs) = pick(changed.as_str(), base.as_str());
        let (caller_ours, caller_theirs) = pick(old, new);
        let files = [
            FileVersions {
                path: "x.py",
                base: &base,
                ours,
                theirs,
                merged: &git_merge(path, &base, ours, theirs),
            },
            FileVersions {
                path,
                base: old,
                ours: caller_ours,
                theirs: caller_theirs,
                merged: &git_merge(path, old, caller_ours, caller_theirs),
            },
        ];
        let want: Vec<Found> = expected
            .map(|p| mismatch(Some(p), side))
            .into_iter()
            .collect();
        assert_eq!(found(check_merge(&files)), want, "{path}, {side:?}\n{new}");
    }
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
    let [base, changed, called] = case("", K, RENAME, CALL).versions();
    for (ours, theirs) in [(&changed, &called), (&called, &changed)] {
        let git = git_merge("merge", &base, ours, theirs);
        let path = Path::new("x.py");
        let merged = merge_files(path, &base, ours, theirs, &MergeOptions::default()).unwrap();
        assert_eq!(merged, MergeOutcome::Clean(git));
    }
}
