//! Bead yonk-1lp83.197: one side changes `@contextmanager` on a Python
//! function to `@asynccontextmanager`, or the reverse, and the other adds a
//! `with` of the old kind over it. Git merges both cleanly and the result
//! raises. Every case checks git's own merged text, with the changing side on
//! either side.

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

const SYNC: &str =
    "from contextlib import contextmanager\n\n\n@contextmanager\ndef lock():\n    yield 1\n";
const ASYNC: &str = "from contextlib import asynccontextmanager\n\n\n\
    @asynccontextmanager\nasync def lock():\n    yield 1\n";
const IMPORT: &str = "from a import lock\n";
/// `WITH` stands for the statement of the old kind, `NEW` for that of the new
/// one. In a `b.py` that starts with [`IMPORT`], the `with` is on line 5.
const USE: &str = "\n\nasync def use(p):\n    WITH lock() as x:\n        return x\n";

/// A direction of the change.
struct Way {
    old: &'static str,
    new: &'static str,
    with: &'static str,
    new_with: &'static str,
    change: &'static str,
}

const WAYS: [Way; 2] = [
    Way {
        old: SYNC,
        new: ASYNC,
        with: "with",
        new_with: "async with",
        change: "from `@contextmanager` to `@asynccontextmanager`",
    },
    Way {
        old: ASYNC,
        new: SYNC,
        with: "async with",
        new_with: "with",
        change: "from `@asynccontextmanager` to `@contextmanager`",
    },
];

impl Way {
    fn fill(&self, text: &str) -> String {
        text.replace("WITH", self.with)
            .replace("NEW", self.new_with)
    }

    /// `a.py`, whose `lock` changes its kind.
    fn home(&self) -> File {
        declares(self.old, self.new)
    }

    /// `a.py`, and a `b.py` with `base`, to which the other side adds `added`.
    fn using(&self, base: &str, added: &str) -> [File; 2] {
        [
            self.home(),
            user("b.py", &self.fill(base), &self.fill(added)),
        ]
    }
}

/// `git merge-file -p`, which must merge cleanly.
fn git_merge(base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    // Not the prefix of `check_context_python.rs`, which runs in this process.
    let dir = std::env::temp_dir().join(format!(
        "yonk-context-python-async-{}-{}",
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

/// One file: base, the side that changes the decorator, the side that adds
/// the `with`.
struct File {
    path: &'static str,
    base: String,
    changing: String,
    using: String,
}

fn file(path: &'static str, base: &str, changing: &str, using: &str) -> File {
    File {
        path,
        base: base.to_string(),
        changing: changing.to_string(),
        using: using.to_string(),
    }
}

/// `a.py`, which one side turns from `before` into `after`.
fn declares(before: &str, after: &str) -> File {
    file(
        "a.py",
        &format!("{before}{PADS}"),
        &format!("{after}{PADS}"),
        &format!("{before}{PADS}"),
    )
}

/// A file with `base`, to which only the other side adds `added`.
fn user(path: &'static str, base: &str, added: &str) -> File {
    file(path, base, base, &format!("{base}{added}"))
}

impl File {
    /// ours, theirs and git's merge, with `side` the changing one.
    fn sides(&self, side: MergeSide) -> (&str, &str, String) {
        let (ours, theirs) = match side {
            MergeSide::Ours => (&self.changing, &self.using),
            MergeSide::Theirs => (&self.using, &self.changing),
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
fn assert_broken(what: &str, way: &Way, files: &[File], path: &str, place: &str) {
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
            "{made} changed `lock` {}, but {other} added `{} lock()` on {place}, where it raises",
            way.change, way.with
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
fn the_smallest_cases_are_reported_once() {
    let old = "from contextlib import contextmanager\n\n\n@contextmanager\ndef lock():\n    yield\n";
    let new = "from contextlib import asynccontextmanager\n\n\n\
        @asynccontextmanager\nasync def lock():\n    yield\n";
    let files = [
        file("a.py", old, new, old),
        user("b.py", IMPORT, "\nwith lock():\n    pass\n"),
    ];
    assert_broken("py-async-with", &WAYS[0], &files, "b.py", "line 3");

    let added = "\nasync def f():\n    async with lock():\n        pass\n";
    let files = [file("a.py", new, old, new), user("b.py", IMPORT, added)];
    assert_broken("reverse", &WAYS[1], &files, "b.py", "line 4");
}

#[test]
fn every_way_to_reach_the_function_is_reported() {
    for way in &WAYS {
        let files = way.using(IMPORT, USE);
        assert_broken("import", way, &files, "b.py", "line 5");

        let qualified = |text: &str| {
            text.replace("from contextlib import contextmanager", "import contextlib")
                .replace(
                    "from contextlib import asynccontextmanager",
                    "import contextlib",
                )
                .replace('@', "@contextlib.")
        };
        let a = declares(&qualified(way.old), &qualified(way.new));
        let files = [a, user("b.py", IMPORT, &way.fill(USE))];
        assert_broken("contextlib.", way, &files, "b.py", "line 5");

        let mut same = way.home();
        same.using.push_str(&way.fill(USE));
        let merged = same.sides(MergeSide::Ours).2;
        let line = merged.lines().position(|l| l.contains("with lock()"));
        let place = format!("line {}", line.unwrap() + 1);
        assert_broken("same file", way, &[same], "a.py", &place);

        let inside =
            "\n\nasync def use():\n    from a import lock\n    WITH lock():\n        g()\n";
        let files = way.using("B = 1\n", inside);
        assert_broken("import in the function", way, &files, "b.py", "line 6");

        let second = USE.replace("lock() as x", "g() as y, lock() as x");
        let files = way.using(IMPORT, &second);
        assert_broken("second item", way, &files, "b.py", "line 5");

        // Both names imported at once.
        let both = |text: &str| {
            let (_, def) = text.split_once('\n').unwrap();
            format!("from contextlib import asynccontextmanager, contextmanager\n{def}")
        };
        let files = [
            declares(&both(way.old), &both(way.new)),
            user("b.py", IMPORT, &way.fill(USE)),
        ];
        assert_broken("both imported", way, &files, "b.py", "line 5");
    }
}

/// The changing side also changes its own `with`, as it should.
#[test]
fn a_new_use_beside_one_the_change_kept_up_with_is_reported() {
    for way in &WAYS {
        let base = format!("{IMPORT}{USE}{PADS}");
        let changing = base.replace("WITH", "NEW");
        let using = format!("{base}{}", USE.replace("use", "use2"));
        let b = file(
            "b.py",
            &way.fill(&base),
            &way.fill(&changing),
            &way.fill(&using),
        );
        let line = using.lines().count() - 1;
        let place = format!("line {line}");
        assert_broken("kept up", way, &[way.home(), b], "b.py", &place);
    }
}

#[test]
fn a_use_of_the_new_kind_is_silent() {
    for way in &WAYS {
        let files = way.using(IMPORT, &USE.replace("WITH", "NEW"));
        assert_silent(way.change, &files);
    }
}

#[test]
fn other_decorators_are_silent() {
    for way in &WAYS {
        let other = |text: &str| text.replace('@', "@other\n@");
        let below = |text: &str| {
            text.replace("manager\ndef", "manager\n@other\ndef")
                .replace("manager\nasync def", "manager\n@other\nasync def")
        };
        // The import of the decorator, replaced.
        let head = |text: &str, head: &str| {
            let (_, def) = text.split_once('\n').unwrap();
            format!("{head}\n{def}")
        };
        let word = |text: &str| {
            let (first, _) = text.split_once('\n').unwrap();
            first.rsplit(' ').next().unwrap().to_string()
        };
        let mut cases = vec![
            ("another, always", other(way.old), other(way.new)),
            ("another, before", other(way.old), way.new.to_string()),
            ("another, after", way.old.to_string(), other(way.new)),
            ("another below, before", below(way.old), way.new.to_string()),
            ("another below, after", way.old.to_string(), below(way.new)),
        ];
        for (what, import) in [
            ("another module", "from mine import DECORATOR"),
            (
                "another module beside contextlib",
                "import contextlib\nfrom mine import DECORATOR",
            ),
            (
                "own",
                "import contextlib\n\n\ndef DECORATOR(f):\n    return f\n\n",
            ),
            (
                "own over the import",
                "from contextlib import DECORATOR\n\n\ndef DECORATOR(f):\n    return f\n\n",
            ),
            (
                "import in a try",
                "try:\n    from contextlib import DECORATOR\nexcept ImportError:\n    \
                 from mine import DECORATOR",
            ),
            (
                "a second import in a try",
                "from contextlib import DECORATOR\ntry:\n    from mine import DECORATOR\n\
                 except ImportError:\n    pass",
            ),
            ("alias", "from contextlib import other as DECORATOR"),
            (
                "alias in parentheses",
                "from contextlib import (\n    other as DECORATOR,\n)",
            ),
        ] {
            let with_head = |text: &str| head(text, &import.replace("DECORATOR", &word(text)));
            cases.push((what, with_head(way.old), way.new.to_string()));
            cases.push((what, way.old.to_string(), with_head(way.new)));
        }
        for (what, before, after) in cases {
            let files = [
                declares(&before, &after),
                user("b.py", IMPORT, &way.fill(USE)),
            ];
            assert_silent(&format!("{what}, {}", way.change), &files);
        }
    }
}

#[test]
fn a_decorator_on_the_wrong_kind_of_function_or_dropped_is_silent() {
    let not_async = ASYNC.replace("async def", "def");
    let async_sync = SYNC.replace("def lock", "async def lock");
    for (what, way, before, after) in [
        ("plain def after", &WAYS[0], SYNC, not_async.as_str()),
        ("plain def before", &WAYS[1], not_async.as_str(), SYNC),
        ("async def before", &WAYS[0], async_sync.as_str(), ASYNC),
        ("async def after", &WAYS[1], ASYNC, async_sync.as_str()),
        (
            "dropped",
            &WAYS[1],
            ASYNC,
            "async def lock():\n    yield 1\n",
        ),
        (
            "dropped with async",
            &WAYS[1],
            ASYNC,
            "def lock():\n    return 1\n",
        ),
    ] {
        let files = [
            declares(before, after),
            user("b.py", IMPORT, &way.fill(USE)),
        ];
        assert_silent(what, &files);
    }
}

#[test]
fn a_shadowed_name_is_silent() {
    let local = USE.replace("    WITH", "    lock = p\n    WITH");
    for way in &WAYS {
        for (what, base, added) in [
            ("parameter", IMPORT, USE.replace("(p)", "(lock)")),
            ("local variable", IMPORT, local.clone()),
            (
                "own function",
                "def lock():\n    return g()\n",
                USE.to_string(),
            ),
            ("another module", "from c import lock\n", USE.to_string()),
            (
                "replaced",
                "import a\nfrom a import lock\na.lock = fake\n",
                USE.to_string(),
            ),
        ] {
            let what = format!("{what}, {}", way.change);
            assert_silent(&what, &way.using(base, &added));
        }
        let bound = |text: &str| format!("{text}\n\nif FAST:\n    lock = make()\n");
        let files = [
            declares(&bound(way.old), &bound(way.new)),
            user("b.py", IMPORT, &way.fill(USE)),
        ];
        assert_silent("second binding in a.py", &files);
    }
}

#[test]
fn a_use_in_doubt_is_silent() {
    for way in &WAYS {
        for body in [
            "try:\n        WITH lock():\n            g()\n    except TypeError:\n        pass",
            "try:\n        WITH lock():\n            g()\n    except:\n        pass",
            "with pytest.raises(E):\n        WITH lock():\n            g()",
            "cm = lock()\n    WITH cm:\n        g()",
            "WITH g(lock()):\n        g()",
        ] {
            let added = format!("\n\nasync def use(p):\n    {body}\n");
            assert_silent(body, &way.using(IMPORT, &added));
        }
    }
}

/// `async with` is a syntax error there, so the side was already broken.
#[test]
fn an_async_with_outside_an_async_function_is_silent() {
    for added in [
        "\nasync with lock():\n    g()\n",
        "\n\ndef use():\n    async with lock():\n        g()\n",
        "\n\nasync def use():\n    def inner():\n        async with lock():\n            g()\n",
        "\n\nasync def use():\n    class K:\n        async with lock():\n            g()\n",
    ] {
        assert_silent(added, &WAYS[1].using(IMPORT, added));
    }
}

#[test]
fn a_break_the_merge_did_not_cause_is_silent() {
    for way in &WAYS {
        let base = way.fill(IMPORT);
        let used = way.fill(&format!("{IMPORT}{USE}"));

        let files = [way.home(), user("b.py", &used, "\n\nB = 1\n")];
        assert_silent("in base", &files);

        let files = [way.home(), file("b.py", &base, &used, &used)];
        assert_silent("added by both sides", &files);

        let files = [
            way.home(),
            file("b.py", &used, &used, "B = 1\n"),
            file("c.py", "", "", &used),
        ];
        assert_silent("moved to another file", &files);

        let files = [
            file("a.py", way.old, way.new, way.new),
            file("b.py", &base, &base, &used),
        ];
        assert_silent("changed by both sides", &files);

        let files = [
            file("a.py", way.old, way.new, way.old),
            file("b.py", &base, &used, &base),
        ];
        assert_silent("one side only", &files);

        // The `with` only changes its kind.
        let other = way.fill(&format!("{IMPORT}{USE}").replace("WITH", "NEW"));
        let files = [way.home(), file("b.py", &other, &other, &used)];
        assert_silent("kind of `with` changed", &files);
    }
}
