//! A Python named tuple that one side gives another field while the other side
//! adds a call or an unpacking that only works with the old ones (bead
//! yonk-1lp83.258). Git merges these clean.
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::{parse::parse_entities, Language};

/// Git's line merge of the three texts, which must be clean.
fn git_merge(name: &str, base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("yonk-namedtuple-py-{}-{id}", std::process::id()));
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

/// The unchanged files of a repository, all with the same text.
struct Repo(&'static [&'static str]);

impl RepoFiles for Repo {
    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        let has = |p: &String| self.0.contains(&p.as_str());
        paths
            .iter()
            .map(|p| has(p).then(|| "P = 1\n".to_string()))
            .collect()
    }
}

/// A file as (path, base, the side that changes the tuple, the other side).
type File = (&'static str, String, String, String);

/// The findings on git's merge of `files`, once with each side changing the
/// tuple.
fn findings(name: &str, files: &[File], repo: Option<&Repo>) -> [(MergeSide, Vec<Finding>); 2] {
    [MergeSide::Ours, MergeSide::Theirs].map(|side| {
        let sides: Vec<_> = files
            .iter()
            .map(|(path, base, changed, other)| match side {
                MergeSide::Ours => (*path, base, changed, other),
                MergeSide::Theirs => (*path, base, other, changed),
            })
            .collect();
        let merged: Vec<String> = sides
            .iter()
            .map(|(_, base, ours, theirs)| git_merge(name, base, ours, theirs))
            .collect();
        let versions: Vec<FileVersions> = sides
            .iter()
            .zip(&merged)
            .map(|(&(path, base, ours, theirs), merged)| FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            })
            .collect();
        for f in &versions {
            for src in [f.base, f.ours, f.theirs, f.merged] {
                let parsed = parse_entities(Language::Python, src);
                assert!(parsed.is_ok(), "{name}: {parsed:?}\n{src}");
            }
        }
        let found = match repo {
            Some(repo) => check_merge_in(&versions, repo),
            None => check_merge(&versions),
        };
        (side, found)
    })
}

/// One finding, of `kind` about `symbol` in `path`, that blames the side that
/// changed the tuple. `message` follows its name; `{other}` is the other side.
fn reports(name: &str, files: &[File], at: (&str, FindingKind, &str), message: &str) {
    for (side, found) in findings(name, files, None) {
        let (this, other) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        // Every kind but `BothEdited` makes `yonk check` exit 2.
        let want = Finding {
            path: Some(at.0.into()),
            kind: at.1,
            symbol: at.2.into(),
            side: Some(side),
            message: format!("{this} {}", message.replace("{other}", other)),
        };
        assert_eq!(found, [want], "{name}, {side:?}");
    }
}

fn silent(name: &str, files: &[File]) {
    for (side, found) in findings(name, files, None) {
        assert_eq!(found, [], "{name}, {side:?}");
    }
}

/// `path`, which only the side that changes the tuple edits.
fn tuple(path: &'static str, old: &str, new: &str) -> File {
    (path, old.into(), new.into(), old.into())
}

/// `path`, which only the other side edits.
fn user(path: &'static str, old: &str, new: &str) -> File {
    (path, old.into(), old.into(), new.into())
}

const Z: &str = "def z():\n    return 0\n";
const CALL: (&str, FindingKind, &str) = ("b.py", FindingKind::MissingField, "P");
const UNPACK: (&str, FindingKind, &str) = ("b.py", FindingKind::ArityMismatch, "load");
const CALLED: &str = "added the field `w` to the namedtuple `P`, but {other} added `P(1, 2)`";
const UNPACKED: &str =
    "added the field `y` to `P`, which `load` returns, but {other} added `(x,) = load()`";
const CALLER: &str = "from a import P\n\n\ndef z():\n    return P(1, 2)\n";
const UNPACKER: &str = "from a import load\n\n\ndef z():\n    (x,) = load()\n    return x\n";
const HEAD: &str = "from collections import namedtuple\n\n";
const OLD: &str = "P = namedtuple(\"P\", [\"x\", \"y\"])\n";
const NEW: &str = "P = namedtuple(\"P\", [\"x\", \"y\", \"w\"])\n";
const CLASS: &str = "from typing import NamedTuple\n\n\nclass P(NamedTuple):\n    x: int\n";

/// `a.py` with the class and `load`, which returns `value`.
fn class(fields: &str, value: &str) -> String {
    format!("{CLASS}{fields}\n\ndef load():\n    return {value}\n")
}

fn factory_change() -> File {
    tuple("a.py", &format!("{HEAD}{OLD}"), &format!("{HEAD}{NEW}"))
}

fn class_change() -> File {
    let new = class("    y: int\n", "P(1, 2)");
    tuple("a.py", &class("", "P(1)"), &new)
}

#[test]
fn reports_the_beads_cases() {
    reports(
        "py-namedtuple",
        &[factory_change(), user("b.py", Z, CALLER)],
        CALL,
        CALLED,
    );
    reports(
        "py-unpack-namedtuple",
        &[class_change(), user("b.py", Z, UNPACKER)],
        UNPACK,
        UNPACKED,
    );
}

#[rustfmt::skip]
#[test]
fn reports_every_way_to_write_the_fields() {
    let module = "import collections\n\n";
    for (name, head, old, new) in [
        ("string", HEAD, "namedtuple('P', 'x y')", "namedtuple('P', 'x y w')"),
        ("commas", HEAD, "namedtuple('P', 'x, y')", "namedtuple('P', 'x, y, w')"),
        ("tuple", HEAD, "namedtuple('P', ('x', 'y'))", "namedtuple('P', ('x', 'y', 'w'))"),
        ("triple quotes", HEAD, "namedtuple('P', '''x\n  y''')", "namedtuple('P', '''x\n  y\n  w''')"),
        ("comment", HEAD, "namedtuple('P', ['x', 'y'])", "namedtuple('P', [\n    'x',  # One.\n    'y',\n    'w',\n])"),
        ("middle", HEAD, "namedtuple('P', 'x y')", "namedtuple('P', 'x w y')"),
        ("module", module, "collections.namedtuple('P', 'x y')", "collections.namedtuple('P', 'x y w')"),
    ] {
        let a = tuple("a.py", &format!("{head}P = {old}\n"), &format!("{head}P = {new}\n"));
        reports(name, &[a, user("b.py", Z, CALLER)], CALL, CALLED);
    }
}

#[rustfmt::skip]
#[test]
fn reports_calls_and_quotes_them() {
    for (name, call, shown) in [
        ("keywords", "P(x=1, y=2)", "`P(x=1, y=2)`"),
        ("both", "P(1, y=2)", "`P(1, y=2)`"),
        ("lines", "P(\n        1,\n        2,\n    )", "`P(..)`"),
        ("two", "P(1, 2), P(3, 4)", "`P(1, 2)` and 1 more such call"),
        ("three", "P(1, 2), P(3, 4), P(5, 6)", "`P(1, 2)` and 2 more such calls"),
    ] {
        let b = user("b.py", Z, &CALLER.replace("P(1, 2)", call));
        let message = CALLED.replace("`P(1, 2)`", shown);
        reports(name, &[factory_change(), b], CALL, &message);
    }
    let two = NEW.replace("\"w\"", "\"w\", \"v\"");
    let a = tuple("a.py", &format!("{HEAD}{OLD}"), &format!("{HEAD}{two}"));
    let message = CALLED.replace("field `w`", "fields `w`, `v`");
    reports("two fields", &[a, user("b.py", Z, CALLER)], CALL, &message);
}

#[test]
fn reports_a_use_in_the_file_of_the_tuple() {
    let pad = "\n\ndef pad():\n    one()\n    two()\n";
    let file = |p: &str, end: &str| format!("{HEAD}{p}{pad}{end}");
    let end = "\n\ndef z():\n    return P(1, 2)\n";
    let a = (
        "a.py",
        file(OLD, ""),
        file(NEW, ""),
        file(OLD, end),
    );
    reports("call", &[a], ("a.py", CALL.1, CALL.2), CALLED);

    let (old, new) = (class("", "P(1)"), class("    y: int\n", "P(1, 2)"));
    let end = "\n\ndef z():\n    (x,) = load()\n    return x\n";
    let a = (
        "a.py",
        format!("{old}{pad}"),
        format!("{new}{pad}"),
        format!("{old}{pad}{end}"),
    );
    reports("unpacking", &[a], ("a.py", UNPACK.1, UNPACK.2), UNPACKED);
}

/// The side that adds the field updates the calls it knows of.
#[test]
fn reports_a_call_added_beside_one_that_was_updated() {
    let c = tuple("c.py", CALLER, &CALLER.replace("P(1, 2)", "P(1, 2, 3)"));
    let files = [factory_change(), user("b.py", Z, CALLER), c];
    reports("updated", &files, CALL, CALLED);
}

#[rustfmt::skip]
#[test]
fn reports_every_way_to_unpack() {
    for (name, statement, shown) in [
        ("no parentheses", "x, = load()", "`x, = load()`"),
        ("list", "[x] = load()", "`[x] = load()`"),
        ("parentheses", "((x,)) = (load())", "`((x,)) = (load())`"),
        ("arguments", "x, = load(1)", "`x, = load(1)`"),
        ("lines", "(\n        x,\n    ) = load()", "an unpacking of `load(..)`"),
        ("two", "(x,) = load()\n    (y,) = load()", "`(x,) = load()` and 1 more such unpacking"),
    ] {
        let b = user("b.py", Z, &UNPACKER.replace("(x,) = load()", statement));
        let message = UNPACKED.replace("`(x,) = load()`", shown);
        reports(name, &[class_change(), b], UNPACK, &message);
    }
}

#[rustfmt::skip]
#[test]
fn reports_an_unpacking_of_every_tuple_and_function() {
    let same = |old: &str, new: &str| tuple("a.py", old, new);
    for (name, a) in [
        ("default", same(&class("", "P(1)"), &class("    y: int = 0\n", "P(1)"))),
        ("parentheses", same(&class("", "(P(x=1))"), &class("    y: int\n", "(P(x=1, y=2))"))),
        ("before the last statement", same(
            &class("", "P(1)").replace("    return", "    def f():\n        yield 1\n        return 2\n    return"),
            &class("    y: int = 0\n", "P(1)").replace("    return", "    def f():\n        yield 1\n        return 2\n    return"),
        )),
        ("methods", same(
            &class("    N = 1\n\n    def m(self):\n        return 1\n", "P(1)"),
            &class("    y: int = 0\n    N = 1\n\n    def m(self):\n        return 1\n", "P(1)"),
        )),
        ("typing.NamedTuple", same(
            &class("", "P(1)").replace("from typing import NamedTuple", "import typing").replace("(NamedTuple", "(typing.NamedTuple"),
            &class("    y: int = 0\n", "P(1)").replace("from typing import NamedTuple", "import typing").replace("(NamedTuple", "(typing.NamedTuple"),
        )),
        ("namedtuple", same(
            &format!("{HEAD}P = namedtuple('P', 'x')\n\n\ndef load():\n    return P(1)\n"),
            &format!("{HEAD}P = namedtuple('P', 'x y')\n\n\ndef load():\n    return P(1, 2)\n"),
        )),
    ] {
        reports(name, &[a, user("b.py", Z, UNPACKER)], UNPACK, UNPACKED);
    }
    // `load` is in another file than `P`.
    let load = |call: &str| format!("from p import P\n\n\ndef load():\n    return {call}\n");
    let files = [
        tuple("p.py", CLASS, &format!("{CLASS}    y: int\n")),
        tuple("a.py", &load("P(1)"), &load("P(1, 2)")),
        user("b.py", Z, UNPACKER),
    ];
    reports("imported", &files, UNPACK, UNPACKED);
}

#[rustfmt::skip]
#[test]
fn quiet_when_the_tuple_is_unsure() {
    for (name, old, new) in [
        ("defaults", "P = namedtuple('P', 'x y', defaults=(1,))", "P = namedtuple('P', 'x y w', defaults=(1,))"),
        ("defaults added", "P = namedtuple('P', 'x y')", "P = namedtuple('P', 'x y w', defaults=(1,))"),
        ("rename", "P = namedtuple('P', 'x y', rename=True)", "P = namedtuple('P', 'x y w', rename=True)"),
        ("a variable", "F = ['x', 'y']\nP = namedtuple('P', F)", "F = ['x', 'y', 'w']\nP = namedtuple('P', F)"),
        ("a sum", "P = namedtuple('P', F + ['y'])", "P = namedtuple('P', F + ['y', 'w'])"),
        ("a splat", "P = namedtuple('P', [*F, 'y'])", "P = namedtuple('P', [*F, 'y', 'w'])"),
        ("f-string", "P = namedtuple('P', f'x y')", "P = namedtuple('P', f'x y w')"),
        ("f-string item", "P = namedtuple('P', ['x', f'y'])", "P = namedtuple('P', ['x', f'y', 'w'])"),
        ("escape", "P = namedtuple('P', 'x\\x20y')", "P = namedtuple('P', 'x\\x20y w')"),
        ("concatenated", "P = namedtuple('P', 'x ' 'y')", "P = namedtuple('P', 'x ' 'y w')"),
        ("private field", "P = namedtuple('P', 'x y')", "P = namedtuple('P', 'x y _w')"),
        ("keyword field", "P = namedtuple('P', 'x y')", "P = namedtuple('P', 'x y if')"),
        ("field twice", "P = namedtuple('P', 'x y')", "P = namedtuple('P', 'x y w w')"),
        ("subclass with __new__", "class P(namedtuple('P', 'x y')):\n    def __new__(cls, x, y):\n        return 1", "class P(namedtuple('P', 'x y w')):\n    def __new__(cls, x, y):\n        return 1"),
        ("another subclass with __new__", "P = namedtuple('P', 'x y')\n\n\nclass Q(P):\n    def __new__(cls, x, y):\n        return 1", "P = namedtuple('P', 'x y w')\n\n\nclass Q(P):\n    def __new__(cls, x, y):\n        return 1"),
        ("__defaults__", "P = namedtuple('P', 'x y')\nP.__new__.__defaults__ = (0,)", "P = namedtuple('P', 'x y w')\nP.__new__.__defaults__ = (0,)"),
        ("bound twice", "P = namedtuple('P', 'x y')\n\nif A:\n    P = None", "P = namedtuple('P', 'x y w')\n\nif A:\n    P = None"),
        ("annotated", "P: type = namedtuple('P', 'x y')", "P: type = namedtuple('P', 'x y w')"),
        ("second name", "Q = P = namedtuple('P', 'x y')", "Q = P = namedtuple('P', 'x y w')"),
        ("star import", "from c import *\nP = namedtuple('P', 'x y')", "from c import *\nP = namedtuple('P', 'x y w')"),
        ("own namedtuple", "namedtuple = f\nP = namedtuple('P', 'x y')", "namedtuple = f\nP = namedtuple('P', 'x y w')"),
        ("setattr", "P = namedtuple('P', 'x y')\nsetattr(P, A, B)", "P = namedtuple('P', 'x y w')\nsetattr(P, A, B)"),
    ] {
        let a = tuple("a.py", &format!("{HEAD}{old}\n"), &format!("{HEAD}{new}\n"));
        silent(name, &[a, user("b.py", Z, CALLER)]);
    }
    let other = HEAD.replace("collections", "other");
    let a = tuple("a.py", &format!("{other}{OLD}"), &format!("{other}{NEW}"));
    silent("another namedtuple", &[a, user("b.py", Z, CALLER)]);
}

#[rustfmt::skip]
#[test]
fn quiet_when_the_call_is_unsure() {
    for (name, caller) in [
        ("*args", "from a import P\n\nO = P(*A)\n"),
        ("*args after one", "from a import P\n\nO = P(1, *A)\n"),
        ("**kwargs", "from a import P\n\nO = P(1, **A)\n"),
        ("generator", "from a import P\n\nO = P(i for i in A)\n"),
        ("bound twice", "from a import P\n\nP = wrap(P)\nO = P(1, 2)\n"),
        ("parameter", "from a import P\n\n\ndef f(P):\n    return P(1, 2)\n"),
        ("star import", "from a import P\nfrom c import *\n\nO = P(1, 2)\n"),
        ("only a star import", "from a import *\n\nO = P(1, 2)\n"),
        ("alias", "from a import P as Q\n\nO = Q(1, 2)\n"),
        ("module", "import a\n\nO = a.P(1, 2)\n"),
        ("module beside the name", "import a\nfrom a import P\n\nO = P(1, 2), a.P(1, 2)\n"),
        ("import in an if", "if A:\n    from a import P\n\nO = P(1, 2)\n"),
        ("another module", "from c import P\n\nO = P(1, 2)\n"),
        ("own class", "class P:\n    pass\n\n\nO = P(1, 2)\n"),
        ("try", "from a import P\n\ntry:\n    O = P(1, 2)\nexcept TypeError:\n    O = None\n"),
        ("pytest.raises", "from a import P\n\n\ndef test():\n    with pytest.raises(TypeError):\n        P(1, 2)\n"),
        ("lambda", "from a import P\n\nO = lambda: P(1, 2)\n"),
        ("xfail", "from a import P\n\n\n@pytest.mark.xfail\ndef test():\n    P(1, 2)\n"),
        ("pytestmark", "from a import P\n\npytestmark = pytest.mark.xfail\n\n\ndef test():\n    P(1, 2)\n"),
        ("patch", "from a import P\n\npatch('a.P')\nO = P(1, 2)\n"),
        ("no call", "from a import P\n\n\ndef f(p: P) -> P:\n    return p\n"),
    ] {
        silent(name, &[factory_change(), user("b.py", Z, caller)]);
    }
}

#[rustfmt::skip]
#[test]
fn quiet_when_the_unpacking_is_unsure() {
    for (name, caller) in [
        ("starred", "from a import load\n\n(x, *y) = load()\n"),
        ("only starred", "from a import load\n\n*x, = load()\n"),
        ("starred in a list", "from a import load\n\n[x, *y] = load()\n"),
        ("no unpacking", "from a import load\n\nx = load()\n"),
        ("parentheses are no tuple", "from a import load\n\n(x) = load()\n"),
        ("bound twice", "from a import load\n\nload = wrap(load)\n(x,) = load()\n"),
        ("parameter", "from a import load\n\n\ndef f(load):\n    (x,) = load()\n"),
        ("alias", "from a import load as g\n\n(x,) = g()\n"),
        ("module", "import a\n\n(x,) = a.load()\n"),
        ("star import", "from a import *\n\n(x,) = load()\n"),
        ("two calls", "from a import load\n\nx, y = load(), load()\n"),
        ("try", "from a import load\n\ntry:\n    (x,) = load()\nexcept ValueError:\n    x = None\n"),
        ("pytest.raises", "from a import load\n\n\ndef test():\n    with pytest.raises(ValueError):\n        (x,) = load()\n"),
    ] {
        silent(name, &[class_change(), user("b.py", Z, caller)]);
    }
}

#[rustfmt::skip]
#[test]
fn quiet_when_the_function_or_class_is_unsure() {
    let edits: [(&str, &str, &str); 14] = [
        ("two returns", "    return P(1)", "    if A:\n        return None\n    return P(1)"),
        ("nested return", "    return P(1)", "    if A:\n        return P(1)"),
        ("yield", "    return P(1)", "    yield 1\n    return P(1)"),
        ("decorated", "def load", "@wrap\ndef load"),
        ("async", "def load", "async def load"),
        ("another value", "return P(1)", "return [P(1)]"),
        ("*args", "return P(1)", "return P(*A)"),
        ("defined twice", "def load", "def load():\n    return 1\n\n\ndef load"),
        ("P is a parameter", "def load()", "def load(P=P)"),
        ("__iter__", "\n\ndef load", "\n    def __iter__(self):\n        return A\n\n\ndef load"),
        ("__new__", "\n\ndef load", "\n    def __new__(cls, x):\n        return A\n\n\ndef load"),
        ("decorated class", "class P", "@wrap\nclass P"),
        ("generic class", "class P(NamedTuple)", "class P(NamedTuple, Generic[T])"),
        ("another base", "from typing", "from other"),
    ];
    for (name, from, to) in edits {
        let (old, new) = (class("", "P(1)"), class("    y: int = 0\n", "P(1)"));
        let edit = |text: &str| {
            assert!(text.contains(from), "{name}");
            text.replace(from, to)
        };
        let a = tuple("a.py", &edit(&old), &edit(&new));
        silent(name, &[a, user("b.py", Z, UNPACKER)]);
    }
}

#[test]
fn quiet_when_another_module_may_be_meant() {
    let files = |extra: &'static str| {
        let other = user(extra, "A = 1\n", "A = 2\n");
        [factory_change(), user("b.py", Z, CALLER), other]
    };
    silent("package in the merge", &files("a/__init__.py"));
    silent("src in the merge", &files("src/a.py"));
    reports("unrelated file", &files("c.py"), CALL, CALLED);

    let files = [factory_change(), user("t/b.py", Z, CALLER)];
    let count = |repo: &'static [&'static str]| {
        findings("repository", &files, Some(&Repo(repo))).map(|(_, found)| found.len())
    };
    assert_eq!(count(&[]), [1, 1]);
    assert_eq!(count(&["a.py", "t/c.py"]), [1, 1], "the file itself");
    for hides in [&["a/__init__.py"], &["src/a.py"], &["t/a.py"]] {
        assert_eq!(count(hides), [0, 0], "{hides:?}");
    }
}

#[rustfmt::skip]
#[test]
fn quiet_when_the_merge_is_not_the_cause() {
    let (_, a_old, a_new, _) = factory_change();
    let (_, c_old, c_new, _) = class_change();
    let updated = CALLER.replace("P(1, 2)", "P(1, 2, 3)");
    let both = UNPACKER.replace("(x,)", "(x, y)");
    let edited = |s: &str| format!("{s}\n\nN = 1\n");
    for (name, files) in [
        ("one side only, call", vec![factory_change(), tuple("b.py", Z, CALLER)]),
        ("one side only, unpacking", vec![class_change(), tuple("b.py", Z, UNPACKER)]),
        ("in base, call", vec![factory_change(), user("b.py", CALLER, &edited(CALLER))]),
        ("in base, unpacking", vec![class_change(), user("b.py", UNPACKER, &edited(UNPACKER))]),
        ("broken by the changer elsewhere", vec![factory_change(), user("b.py", Z, CALLER), tuple("c.py", Z, CALLER)]),
        ("broken in base", vec![factory_change(), user("b.py", &CALLER.replace("1, 2", "1"), &edited(&CALLER.replace("1, 2", "1")))]),
        ("broken on the calling side", vec![factory_change(), user("b.py", Z, &CALLER.replace("1, 2", "1"))]),
        ("unpacking broken on its side", vec![class_change(), user("b.py", Z, &UNPACKER.replace("(x,)", "(x, y, z)"))]),
        ("both sides change the tuple", vec![("a.py", a_old, a_new.clone(), a_new), user("b.py", Z, &updated)]),
        ("both sides change the class", vec![("a.py", c_old, c_new.clone(), c_new), user("b.py", Z, &both)]),
        ("field removed", vec![tuple("a.py", &format!("{HEAD}{NEW}"), &format!("{HEAD}{OLD}")), user("b.py", Z, &updated)]),
        ("field renamed", vec![tuple("a.py", &format!("{HEAD}{OLD}"), &format!("{HEAD}{}", OLD.replace("\"y\"", "\"w\""))), user("b.py", Z, CALLER)]),
    ] {
        silent(name, &files);
    }
}
