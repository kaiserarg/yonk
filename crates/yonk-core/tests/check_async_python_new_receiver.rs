//! Bead yonk-1lp83.251: one side makes a Python method `async def`, the other
//! adds a call on a new instance (`K().load() + 1` or `a.K().load() + 1`) that
//! uses its result without `await`. Every case checks git's own merged text,
//! with the async side on either side.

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

const SYNC: &str = "class K:\n    def load(self):\n        return 1\n";
const ASYNC: &str = "class K:\n    async def load(self):\n        return 1\n";
const IMPORT: &str = "from a import K\n";
/// Both ways to name the class: the import, and the start of a call.
const WAYS: [(&str, &str); 2] = [(IMPORT, "K()"), ("import a\n", "a.K()")];

/// `git merge-file -p`, which must merge cleanly.
fn git_merge(base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "yonk-async-python-new-receiver-{}-{}",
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

/// One file: base, the side that makes the function async, the calling side.
struct File {
    path: &'static str,
    base: String,
    making: String,
    calling: String,
}

fn file(path: &'static str, base: &str, making: &str, calling: &str) -> File {
    File {
        path,
        base: base.to_string(),
        making: making.to_string(),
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

/// `a.py` with `K.load` made async.
fn home() -> File {
    declares("a.py", SYNC, ASYNC, "")
}

/// A function with the statement `body`.
fn caller(body: &str) -> String {
    format!("\n\nasync def use(d, g, x):\n    {body}\n")
}

impl File {
    /// ours, theirs and git's merge, with `side` the one that makes it async.
    fn sides(&self, side: MergeSide) -> (&str, &str, String) {
        let (ours, theirs) = match side {
            MergeSide::Ours => (&self.making, &self.calling),
            MergeSide::Theirs => (&self.calling, &self.making),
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

fn message(name: &str, side: MergeSide, calls: &str) -> String {
    let (made, added) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    format!("{made} made `{name}` async, but {added} added {calls} without `await`")
}

/// Exactly one finding, for `name` in the file at `path`, in both orders.
fn assert_finding(what: &str, files: &[File], path: &str, name: &str, calls: &str) {
    for side in SIDES {
        let found = check_files(files, side);
        assert_eq!(found.len(), 1, "{what} ({side:?}): {found:?}");
        let f = &found[0];
        // Any kind but `BothEdited` makes `yonk check` exit 2.
        assert_eq!(f.kind, FindingKind::ArityMismatch, "{what}");
        assert_eq!(f.symbol, "load", "{what}");
        assert_eq!(f.side, Some(side), "{what}");
        assert_eq!(f.path.as_deref(), Some(path), "{what}");
        assert_eq!(f.message, message(name, side, calls), "{what}");
    }
}

fn assert_broken(what: &str, files: &[File], path: &str) {
    assert_finding(what, files, path, "K.load", "a call that uses its result");
}

/// No finding in either order, and not because a file can't be read.
fn assert_silent(what: &str, files: &[File]) {
    for side in SIDES {
        for f in files {
            let merged = f.sides(side).2;
            for text in [&f.base, &f.making, &f.calling, &merged] {
                let parsed = parse_entities(Language::Python, text);
                assert!(parsed.is_ok(), "{what}:\n{text}");
            }
        }
        let found = check_files(files, side);
        assert!(found.is_empty(), "{what} ({side:?}): {found:?}");
    }
}

/// `a.py`, and a `b.py` that starts with `head` and gets `added`.
fn with(head: &str, added: &str) -> [File; 2] {
    [home(), user("b.py", head, added)]
}

/// `a.py` with `text`, where `after` is what the one side makes of it, and a
/// `b.py` that makes an instance in the way of `head` and `new`.
fn with_home(text: &str, after: &str, head: &str, new: &str) -> [File; 2] {
    assert_ne!(text, after);
    [
        declares("a.py", text, after, ""),
        user("b.py", head, &used(new)),
    ]
}

/// `text` with the first `load` made async.
fn made_async(text: &str) -> String {
    text.replacen("def load(", "async def load(", 1)
}

/// A function that indexes the result of `load` on `new`.
fn used(new: &str) -> String {
    caller(&format!("return {new}.load()['k']"))
}

#[test]
fn the_smallest_case_is_reported_once() {
    let before = "def z():\n    return 0\n";
    let after = "from a import K\n\n\ndef z():\n    return K().load() + 1\n";
    let files = [
        file("a.py", SYNC, ASYNC, SYNC),
        file("b.py", before, before, after),
    ];
    assert_broken("the smallest case", &files, "b.py");
}

#[test]
fn every_use_of_a_new_instance_is_reported() {
    for (head, new) in WAYS {
        for body in [
            format!("return {new}.load() + 1"),
            format!("return {new}.load()['k']"),
            format!("return {new}.load().x"),
            format!("for i in {new}.load():\n        g(i)"),
            format!("r = {new}.load()\n    return r['k']"),
            format!("{new}.load()"),
            format!("return lambda: {new}.load()['k']"),
        ] {
            assert_broken(&body, &with(head, &caller(&body)), "b.py");
        }
        let with_arguments = new.replace("()", "(1, x=d)");
        let files = with(head, &used(&with_arguments));
        assert_broken(&with_arguments, &files, "b.py");
        let module = format!("\n\nx = {new}.load()['k']\n");
        assert_broken(&module, &with(head, &module), "b.py");
        let two = caller(&format!("return {new}.load() + {new}.load().x"));
        let calls = "2 calls that use their result";
        assert_finding(&two, &with(head, &two), "b.py", "K.load", calls);
    }
}

#[test]
fn every_way_to_name_the_class_is_reported() {
    let own = [declares("a.py", SYNC, ASYNC, &used("K()"))];
    assert_broken("in the file of the class", &own, "a.py");
    let local = caller("from a import K\n    return K().load()['k']");
    assert_broken("a local import", &with("import os\n", &local), "b.py");
    let files = with("import a as m\n", &used("m.K()"));
    assert_broken("a module under another name", &files, "b.py");
}

#[test]
fn a_coroutine_that_is_run_or_handed_on_is_silent() {
    for (head, new) in WAYS {
        let call = format!("{new}.load()");
        for body in [
            format!("return {call}"),
            format!("return g({call})"),
            format!("return [{call}]"),
            format!("r = {call}\n    return r"),
            format!("x.r = {call}"),
            format!("await {call}"),
            format!("return (await {call})['k']"),
            format!("r = {call}\n    return (await r)['k']"),
            format!("asyncio.run({call})"),
            format!("{call}.close()"),
            format!("return {new}.load"),
            format!("try:\n        return {call}['k']\n    except TypeError:\n        return 0"),
        ] {
            assert_silent(&body, &with(head, &caller(&body)));
        }
    }
    let kept = "\n\nclass C:\n    def f(self):\n        self.r = K().load()\n";
    assert_silent(kept, &with(IMPORT, kept));
    let kept = kept.replace("K()", "a.K()");
    assert_silent(&kept, &with("import a\n", &kept));
}

#[test]
fn a_class_that_is_not_plain_is_silent() {
    let load = "    def load(self):\n        return 1\n";
    for (head, new) in WAYS {
        // The control: the same helper does give a finding.
        let plain = format!("class K(object):\n{load}");
        let files = with_home(&plain, &made_async(&plain), head, new);
        assert_broken("plain", &files, "b.py");
        for text in [
            format!("class K(Base):\n{load}"),
            format!("class K(metaclass=M):\n{load}"),
            format!("@wraps\nclass K:\n{load}"),
            format!("class K:\n    def __new__(cls):\n        return other\n\n{load}"),
            format!("class K:\n    def __getattr__(self, n):\n        return 1\n\n{load}"),
            format!("class K:\n    def __getattribute__(self, n):\n        return 1\n\n{load}"),
            format!("class K:\n    @wraps\n{load}"),
            format!("class K:\n    def __init__(self):\n        self.load = f\n\n{load}"),
            format!("class K:\n{load}\n\nK = wraps(K)\n"),
            format!("class K:\n{load}\n\nclass J:\n{load}"),
        ] {
            let files = with_home(&text, &made_async(&text), head, new);
            assert_silent(&text, &files);
        }
    }
}

#[test]
fn a_class_name_that_may_mean_something_else_is_silent() {
    for head in [
        "import os\n",
        "from c import K\n",
        "from a import J as K\n",
        "from a import K\nfrom c import K\n",
        "from a import K\n\nK = fake\n",
        "from a import K\n\n\ndef other(K):\n    pass\n",
        "from a import K\nfrom c import *\n",
        "from a import *\n",
        "try:\n    from a import K\nexcept ImportError:\n    pass\n",
        "if TYPE_CHECKING:\n    from a import K\n",
        "def other():\n    from a import K\n",
    ] {
        assert_silent(head, &with(head, &used("K()")));
    }
    let parameter = "\n\ndef use(K):\n    return K().load()['k']\n";
    assert_silent(parameter, &with(IMPORT, parameter));
    assert_silent("an alias", &with("from a import K as Q\n", &used("Q()")));
    for new in ["K", "(K())", "K().x", "(await K())", "K()()", "K[0]()"] {
        assert_silent(new, &with(IMPORT, &used(new)));
    }
}

#[test]
fn a_module_name_that_may_mean_something_else_is_silent() {
    for (head, new) in [
        ("import os\n", "a.K()"),
        ("import a\n\na = g\n", "a.K()"),
        ("import a\n\n\ndef other(a):\n    pass\n", "a.K()"),
        ("import a\n\na.K = fake\n", "a.K()"),
        ("import a\n\na.K, b = fake\n", "a.K()"),
        ("import a\n\ndel a.K\n", "a.K()"),
        ("import c as a\n", "a.K()"),
        ("import pkg.a as m\n", "m.K()"),
        ("import pkg.a\n", "pkg.a.K()"),
        ("import a\nfrom c import *\n", "a.K()"),
        ("def other():\n    import a\n", "a.K()"),
        ("try:\n    import a\nexcept ImportError:\n    pass\n", "a.K()"),
        ("import a\n", "x.a.K()"),
        ("import a\n", "(a.K())"),
        ("import a\n", "a.J()"),
    ] {
        assert_silent(&format!("{head}{new}"), &with(head, &used(new)));
    }
    let parameter = "\n\ndef use(a):\n    return a.K().load()['k']\n";
    assert_silent(parameter, &with("import a\n", parameter));
    let local = caller("import a\n    return a.K().load()['k']");
    assert_silent(&local, &with("import os\n", &local));
    for third in ["import a\n\na.K = fake\n", "import a\n\na.K=fake\n"] {
        let [a, b] = with("import a\n", &used("a.K()"));
        assert_silent(third, &[a, b, user("c.py", third, "\n\nother()\n")]);
    }
    // In a package, `pkg/__init__.py` may bind `a` to something else.
    for (import, new) in [("import pkg.a as m\n", "m.K()"), ("from pkg import a\n", "a.K()")] {
        let files = [
            declares("pkg/a.py", SYNC, ASYNC, ""),
            user("b.py", import, &used(new)),
        ];
        assert_silent(import, &files);
    }
}

#[test]
fn a_method_that_returned_an_awaitable_is_silent() {
    for (head, new) in WAYS {
        for (before, after) in [
            (
                "class K:\n    def load(self) -> Awaitable[int]:\n        return f()\n",
                "class K:\n    async def load(self) -> int:\n        return await f()\n",
            ),
            (
                "class K:\n    def load(self):\n        return asyncio.create_task(f())\n",
                "class K:\n    async def load(self):\n        return await f()\n",
            ),
        ] {
            assert_silent(before, &with_home(before, after, head, new));
        }
    }
}

#[test]
fn a_call_that_is_not_new_in_the_merge_is_silent() {
    for (head, new) in WAYS {
        let used = used(new);
        let (import, calls) = (format!("{head}{PADS}"), format!("{head}{PADS}{used}"));
        let edited = format!("import os\n{calls}");
        for (what, b) in [
            ("only the async side", file("b.py", &import, &calls, &import)),
            ("both sides", file("b.py", &import, &calls, &calls)),
            ("in base", file("b.py", &calls, &calls, &calls)),
            ("in base, edited file", file("b.py", &calls, &calls, &edited)),
        ] {
            assert_silent(what, &[home(), b]);
        }
        let moved = [
            home(),
            file("b.py", &calls, &calls, &import),
            file("c.py", "", "", &format!("{head}{used}")),
        ];
        assert_silent("moved to another file", &moved);
        for (what, a) in [
            ("async before", declares("a.py", ASYNC, ASYNC, "\n\nother()\n")),
            ("never async", declares("a.py", SYNC, SYNC, "\n\nother()\n")),
        ] {
            assert_silent(what, &[a, user("b.py", head, &used)]);
        }
    }
}

#[test]
fn a_broken_call_that_is_only_written_in_another_way_is_silent() {
    let text = |body: &str| format!("import a\n{IMPORT}{PADS}{}", caller(body));
    let (name, module) = ("return K().load()['k']", "return a.K().load()['k']");
    let variable = "k = K()\n    return k.load()['k']";
    for (old, new) in [
        (name, module),
        (module, name),
        (variable, name),
        (variable, module),
        ("return (K()).load()['k']", name),
        ("return (a.K()).load()['k']", module),
    ] {
        let (old, new) = (text(old), text(new));
        assert_silent(&new, &[home(), file("b.py", &old, &old, &new)]);
    }
}

#[test]
fn odd_input_gives_no_panic() {
    for (head, new) in [(IMPORT, "K('é')"), ("import a\n", "a.K('é')")] {
        odd_input(head, &caller(&format!("return {new}.load()['é']")));
    }
}

/// Checks the merge cut off at every character.
fn odd_input(head: &str, added: &str) {
    let [a, b] = with(head, added);
    for side in SIDES {
        let (a_ours, a_theirs, a_merged) = a.sides(side);
        let (ours, theirs, merged) = b.sides(side);
        let run = |merged: &str| {
            check_merge(&[
                FileVersions {
                    path: a.path,
                    base: &a.base,
                    ours: a_ours,
                    theirs: a_theirs,
                    merged: &a_merged,
                },
                FileVersions {
                    path: b.path,
                    base: &b.base,
                    ours,
                    theirs,
                    merged,
                },
            ])
        };
        assert_eq!(run(&merged).len(), 1);
        for cut in (0..merged.len()).filter(|&at| merged.is_char_boundary(at)) {
            run(&merged[..cut]);
        }
    }
}
