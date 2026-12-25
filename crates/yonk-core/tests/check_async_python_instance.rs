//! Bead yonk-1lp83.162: one side makes a Python method `async def`, the other
//! adds a call on an instance (`k = K()`, then `k.load()["k"]`) that uses its
//! result without `await`. Every case checks git's own merged text, with the
//! async side on either side.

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
/// The body of a function with a broken call.
const USE: &str = "k = K()\n    return k.load()['k']";

/// `git merge-file -p`, which must merge cleanly.
fn git_merge(base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "yonk-async-python-instance-{}-{}",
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

/// `a.py` with a class that is `text` with `async` before `def load`, and a
/// `b.py` that uses it.
fn with_class(text: &str) -> [File; 2] {
    let made = text.replacen("def load(", "async def load(", 1);
    assert_ne!(made, text);
    [
        declares("a.py", text, &made, ""),
        user("b.py", IMPORT, &caller(USE)),
    ]
}

#[test]
fn the_smallest_case_is_reported_once() {
    let base = "class K:\n    def load(self):\n        return {\"k\": 1}\n";
    let made = base.replace("def load", "async def load");
    let main = "from a import K\n\nk = K()\nx = k.load()[\"k\"]\n";
    let files = [
        file("a.py", base, &made, base),
        file("main.py", "x = 1\n", "x = 1\n", main),
    ];
    assert_broken("the smallest case", &files, "main.py");
}

#[test]
fn a_call_in_the_file_of_the_class_is_reported() {
    for added in [
        caller(USE),
        "\n\nk = K()\nx = k.load()['k']\n".to_string(),
    ] {
        let files = [declares("a.py", SYNC, ASYNC, &added)];
        assert_broken(&added, &files, "a.py");
    }
}

#[test]
fn every_scope_and_use_is_reported() {
    for added in [
        caller(USE),
        caller("k = K(1, x=d)\n    return k.load()['k']"),
        caller("k = K()\n    return k.load() + 1"),
        caller("k = K()\n    return [i for i in k.load()]"),
        caller("k = K()\n    r = k.load()\n    return r['k']"),
        caller("k = K()\n    k.load()"),
        caller("k = K()\n    g(k, k=k)\n    if k:\n        return k.load()['k']"),
        caller("if d:\n        k = K()\n        return k.load()['k']"),
        caller("k = K()\n    return lambda: k.load()['k']"),
        caller("k = K()\n    def f():\n        return k.load()['k']\n    return f"),
        // Module variables, seen in a function above or below the statement.
        format!("\n\nk = K()\n{}", caller("return k.load()['k']")),
        format!("{}\n\nk = K()\n", caller("return k.load()['k']")),
        // Another scope has a variable of its own with that name.
        format!("\n\ndef other(k):\n    return k\n{}", caller(USE)),
        format!(
            "\n\nk = K()\n\n\ndef other(k):\n    k = 1\n{}",
            caller("return k.load()['k']")
        ),
        format!("\n\nclass C:\n    k = 1\n{}", caller(USE)),
        "\n\nk = K()\n\n\nclass C:\n    k = 1\n\n    def f(self):\n        return k.load()['k']\n"
            .to_string(),
    ] {
        assert_broken(&added, &with(IMPORT, &added), "b.py");
    }
    let local = caller(&format!("from a import K\n    {USE}"));
    assert_broken("a local import", &with("import os\n", &local), "b.py");
    for head in ["from a import other, K\n", "from a import K\n\n\ndef f(k: K) -> K:\n    g(K)\n"] {
        assert_broken(head, &with(head, &caller(USE)), "b.py");
    }
    let files = with(IMPORT, &caller("k = K()\n    return k.load() + k.load().x"));
    assert_finding("two", &files, "b.py", "K.load", "2 calls that use their result");
}

#[test]
fn a_class_in_a_package_is_reported_through_an_import_that_is_certain() {
    for (import, broken) in [
        ("from .a import K\n", true),
        ("from pkg.a import K\n", true),
        // Only a script finds the file next to it.
        (IMPORT, false),
    ] {
        let files = [
            declares("pkg/a.py", SYNC, ASYNC, ""),
            user("pkg/b.py", import, &caller(USE)),
        ];
        if broken {
            assert_broken(import, &files, "pkg/b.py");
        } else {
            assert_silent(import, &files);
        }
    }
}

#[test]
fn a_generator_method_is_reported_with_the_line_of_its_use() {
    let rows = "class K:\n    def rows(self):\n        yield 1\n";
    let files = [
        declares("a.py", rows, &rows.replace("def rows", "async def rows"), ""),
        user(
            "b.py",
            IMPORT,
            &caller("k = K()\n    for r in k.rows():\n        g(r)"),
        ),
    ];
    for (side, made, added) in [
        (MergeSide::Ours, "ours", "theirs"),
        (MergeSide::Theirs, "theirs", "ours"),
    ] {
        let found = check_files(&files, side);
        assert_eq!(found.len(), 1, "{side:?}: {found:?}");
        assert_eq!(
            found[0].message,
            format!(
                "{made} made the generator `K.rows` async, but {added} added a plain \
                 iteration over it (line 15)"
            )
        );
    }
}

#[test]
fn a_class_that_is_not_plain_is_silent() {
    let load = "    def load(self):\n        return 1\n";
    // The control: the same helper does give a finding.
    assert_broken("plain", &with_class(&format!("class K:\n{load}")), "b.py");
    assert_broken("object", &with_class(&format!("class K(object):\n{load}")), "b.py");
    for text in [
        format!("class K(Base):\n{load}"),
        format!("class K(metaclass=M):\n{load}"),
        format!("@wraps\nclass K:\n{load}"),
        format!("class K:\n    def __getattr__(self, n):\n        return 1\n\n{load}"),
        format!("class K:\n    def __getattribute__(self, n):\n        return 1\n\n{load}"),
        format!("class K:\n    def __new__(cls):\n        return other\n\n{load}"),
        format!("class K:\n    def __setattr__(self, n, v):\n        pass\n\n{load}"),
        format!("class K:\n    def __init__(self):\n        self.load = f\n\n{load}"),
        format!("class K:\n    @wraps\n{load}"),
        format!("class K:\n{load}    load = wraps(load)\n"),
        format!("class K:\n{load}\n\nK = wraps(K)\n"),
        format!("class K:\n{load}\n\nK.load = f\n"),
        format!("class K:\n{load}\n\nclass J:\n{load}"),
        "if x:\n    class K:\n        def load(self):\n            return 1\n".to_string(),
    ] {
        assert_silent(&text, &with_class(&text));
    }
}

#[test]
fn a_method_that_anything_assigns_to_is_silent() {
    for replaced in [
        "k = K()\n    k.load = d\n    return k.load()['k']",
        "K.load = d\n    k = K()\n    return k.load()['k']",
        "k = K()\n    del k.load\n    return k.load()['k']",
        "k = K()\n    setattr(k, 'load', d)\n    return k.load()['k']",
    ] {
        assert_silent(replaced, &with(IMPORT, &caller(replaced)));
    }
    for third in [
        "from a import K\n\nK.load = f\n",
        "def f(k):\n    k.load = f\n",
        "class J:\n    def load(self):\n        return 1\n",
    ] {
        let [a, b] = with(IMPORT, &caller(USE));
        assert_silent(third, &[a, b, user("c.py", third, "\n\nother()\n")]);
    }
}

#[test]
fn a_variable_that_is_not_bound_once_to_an_instance_is_silent() {
    let call = "return k.load()['k']";
    for body in [
        format!("k = K()\n    k = g\n    {call}"),
        format!("k = K()\n    k = K()\n    {call}"),
        format!("if d:\n        k = K()\n    else:\n        k = g\n    {call}"),
        format!("k = K()\n    for k in d:\n        pass\n    {call}"),
        format!("k = K()\n    with d as k:\n        pass\n    {call}"),
        format!("k = K()\n    g(k := d)\n    {call}"),
        format!("k = K()\n    g([1 for x in d if (k := x)])\n    {call}"),
        format!("k = K()\n    k += 1\n    {call}"),
        format!("k = K()\n    del k\n    {call}"),
        format!("k = K()\n    import k\n    {call}"),
        format!("k = K()\n    def k():\n        pass\n    {call}"),
        "k = K()\n    return [k.load()['k'] for k in d]".to_string(),
        "k = K()\n    return lambda k: k.load()['k']".to_string(),
        format!("k = K()\n    def f(k):\n        {call}\n    return f"),
        format!("k = K()\n    def f():\n        nonlocal k\n        k = d\n    {call}"),
        format!("k = K()\n    def f():\n        nonlocal k\n        {call}\n    return f"),
        format!("global k\n    k = K()\n    {call}"),
        format!("for k in d:\n        {call}"),
        format!("with K() as k:\n        {call}"),
        format!("g(k := K())\n    {call}"),
        format!("k = j = K()\n    {call}"),
        "k = j = K()\n    return j.load()['k']".to_string(),
        format!("k, j = K(), 1\n    {call}"),
        format!("k = K() or x\n    {call}"),
        format!("k = K\n    {call}"),
        format!("k = K().copy()\n    {call}"),
        format!("k = await K()\n    {call}"),
        format!("k = make(K())\n    {call}"),
        format!("k: K = K()\n    {call}"),
        "while d:\n        g(k.load()['k'])\n        k = K()".to_string(),
        "k = K()\n    return d.k.load()['k']".to_string(),
        "k = K()\n    return k.k.load()['k']".to_string(),
        "k = K()\n    return j.load()['k']".to_string(),
        call.to_string(),
    ] {
        assert_silent(&body, &with(IMPORT, &caller(&body)));
    }
    let used = caller(call);
    for added in [
        format!("\n\nk = K()\nk = K()\n{used}"),
        format!("\n\nk = K()\n\n\ndef f():\n    global k\n    k = 1\n{used}"),
        format!("\n\nk = K()\n\n\ndef f(k):\n    {call}\n"),
        format!("\n\nk = K()\n\n\ndef f(k=K()):\n    {call}\n"),
        format!("\n\nk = K()\n\n\ndef f():\n    global k\n    {call}\n"),
        // A method doesn't see the variables of its class; a default does.
        format!("\n\nclass C:\n    k = K()\n\n    def f(self):\n        {call}\n"),
        "\n\nk = K()\n\n\nclass C:\n    k = d\n    x = k.load()['k']\n".to_string(),
        "\n\nk = K()\n\n\nclass C:\n    k = d\n\n    def f(self, x=k.load()['k']):\n        pass\n"
            .to_string(),
    ] {
        assert_silent(&added, &with(IMPORT, &added));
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
        "from a import K\n\n\nclass K:\n    pass\n",
        "from a import K\nfrom c import *\n",
        "from a import *\n",
        "import a\nfrom a import K\n\na.K = fake\n",
        "try:\n    from a import K\nexcept ImportError:\n    K = None\n",
        "try:\n    from a import K\nexcept ImportError:\n    pass\n",
        "if TYPE_CHECKING:\n    from a import K\n",
        "def other():\n    from a import K\n",
    ] {
        assert_silent(head, &with(head, &caller(USE)));
    }
    let own = [declares("a.py", SYNC, ASYNC, "\n\ndef f(K):\n    k = K()\n    return k.load()['k']\n")];
    assert_silent("a parameter in the file of the class", &own);
    let made = |new: &str| caller(&format!("k = {new}\n    return k.load()['k']"));
    assert_silent("an alias", &with("from a import K as Q\n", &made("Q()")));
    // The control: through its module, it is certainly the class.
    assert_broken("a.K()", &with("import a\n", &made("a.K()")), "b.py");
}

#[test]
fn a_coroutine_that_is_run_or_handed_on_is_silent() {
    for body in [
        "await k.load()",
        "return (await k.load())['k']",
        "r = await k.load()\n    return r['k']",
        "r = k.load()\n    return (await r)['k']",
        "return k.load()",
        "return g(k.load())",
        "asyncio.run(k.load())",
        "return [k.load()]",
        "k.load().close()",
        "return k.load",
        "try:\n        return k.load()['k']\n    except TypeError:\n        return 0",
    ] {
        let body = caller(&format!("k = K()\n    {body}"));
        assert_silent(&body, &with(IMPORT, &body));
    }
}

#[test]
fn a_call_that_is_not_new_in_the_merge_is_silent() {
    let used = caller(USE);
    let (import, calls) = (format!("{IMPORT}{PADS}"), format!("{IMPORT}{PADS}{used}"));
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
        file("c.py", "", "", &format!("{IMPORT}{used}")),
    ];
    assert_silent("moved to another file", &moved);
    for (what, a) in [
        ("async before", declares("a.py", ASYNC, ASYNC, "\n\nother()\n")),
        ("never async", declares("a.py", SYNC, SYNC, "\n\nother()\n")),
    ] {
        assert_silent(what, &[a, user("b.py", IMPORT, &used)]);
    }
    // The call was there; the edit only made it certain what it calls.
    let certain = format!("{IMPORT}{PADS}{}", caller("k = K()\n    return k.load()['k']"));
    for (what, doubtful) in [
        ("a second binding removed", "k = K()\n    k = K()\n    return k.load()['k']"),
        ("no variable before", "return K().load()['k']"),
        ("a type removed", "k: K = K()\n    return k.load()['k']"),
    ] {
        let old = format!("{IMPORT}{PADS}{}", caller(doubtful));
        assert_silent(what, &[home(), file("b.py", &old, &old, &certain)]);
    }
}

#[test]
fn odd_input_gives_no_panic() {
    let [a, b] = with(IMPORT, &caller("größe = K('é')\n    return größe.load()['é']"));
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
