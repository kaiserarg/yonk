//! A Python method one side turns into a property while the other side adds a
//! call of it, or a property turned into a method while the other side adds a
//! read (bead yonk-b44yj). Git merges these clean.
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// A file's path and its text in base, on the side that changes the member,
/// and on the side that uses it.
type File = (&'static str, [String; 3]);

const METHOD: &str = "class K:\n    def size(self):\n        return 1\n";
const PROPERTY: &str = "class K:\n    @property\n    def size(self):\n        return 1\n";
const CALL: &str = "from a import K\n\n\ndef use(k: K):\n    return k.size() + 1\n";
const READ: &str = "from a import K\n\n\ndef use(k: K):\n    return k.size + 1\n";

fn file(path: &'static str, base: &str, changed: &str, used: &str) -> File {
    (path, [base, changed, used].map(str::to_string))
}

/// `a.py` changes from `old` to `new` on one side; the other adds `b.py`.
fn two_files(old: &str, new: &str, user: &str) -> Vec<File> {
    vec![file("a.py", old, new, old), file("b.py", "", "", user)]
}

/// Every finding on the line merge of `files`, which must be clean, in both
/// side orders, with the side that changed the member.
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

/// Exactly one finding, in `path`; `message` has `{X}` for the side that
/// changed the member and `{Y}` for the other.
fn assert_finds(name: &str, files: &[File], path: &str, message: &str) {
    for (side, found) in findings(name, files) {
        let (x, y) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.to_string()),
            // Any kind but `BothEdited` makes `yonk check` exit 2.
            kind: FindingKind::ArityMismatch,
            symbol: "size".to_string(),
            side: Some(side),
            message: message.replace("{X}", x).replace("{Y}", y),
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

const CALLED: &str = "{X} made `K.size` a property, but {Y} added `k.size()`";
const WAS_READ: &str =
    "{X} made `K.size` a method, but {Y} added a read of `k.size` without calling it";

#[test]
fn reports_a_call_of_a_new_property() {
    let files = two_files(METHOD, PROPERTY, CALL);
    assert_finds("the bead's case", &files, "b.py", CALLED);
}

#[test]
fn reports_a_read_of_a_new_method() {
    let files = two_files(PROPERTY, METHOD, READ);
    assert_finds("the reverse", &files, "b.py", WAS_READ);
}

#[test]
fn reports_every_sure_property() {
    // Everything from the member's decorator on; the import is in base too.
    let cases = [
        ("cached_property", "from functools import cached_property\n\n\n", "@cached_property", "", "return 1"),
        ("functools.cached_property", "import functools\n\n\n", "@functools.cached_property", "", "return 1"),
        ("annotated", "", "@property", " -> int", "return self._size"),
        ("annotated optional", "", "@property", " -> int | None", "return self._size"),
        ("annotated generic", "", "@property", " -> dict[str, int]", "return self._size"),
        ("comparison", "", "@property", "", "return self.a == self.b"),
        ("f-string", "", "@property", "", "return f'{self.a}'"),
        ("conditional", "", "@property", "", "return 1 if self.a else (2 + 3)"),
        ("override", "", "@override\n    @property", "", "return 1"),
    ];
    for (name, import, decorator, returns, body) in cases {
        let member = format!("    def size(self){returns}:\n        {body}\n");
        let method = format!("{import}class K:\n{member}");
        let property = format!("{import}class K:\n    {decorator}\n{member}");
        assert_finds(name, &two_files(&method, &property, CALL), "b.py", CALLED);
        assert_finds(name, &two_files(&property, &method, READ), "b.py", WAS_READ);
    }
}

#[test]
fn reports_every_sure_receiver() {
    let cases = [
        ("constructed", "from a import K\n\n\ndef use():\n    k = K()\n    return k.size()\n"),
        ("alias", "from a import K as J\n\n\ndef use(k: J):\n    return k.size()\n"),
        ("relative", "from .a import K\n\n\ndef use(k: K):\n    return k.size()\n"),
        ("default", "from a import K\n\n\ndef use(k: K = None):\n    return k.size()\n"),
        ("closure free", "from a import K\n\n\ndef use(k: K, xs: list[K]):\n    return [k.size() for x in xs]\n"),
        ("async", "from a import K\n\n\nasync def use(k: K):\n    return k.size()\n"),
        ("try finally", "from a import K\n\n\ndef use(k: K):\n    try:\n        return k.size()\n    finally:\n        end()\n"),
    ];
    for (name, user) in cases {
        assert_finds(name, &two_files(METHOD, PROPERTY, user), "b.py", CALLED);
    }
    let twice = "from a import K\n\n\ndef use(k: K):\n    return k.size() + k.size()\n";
    let message = format!("{CALLED} (2 such uses)");
    assert_finds("twice", &two_files(METHOD, PROPERTY, twice), "b.py", &message);
}

#[test]
fn reports_self_in_the_same_file() {
    let pad = "\n    def pad(self):\n        one()\n        two()\n";
    let add = |body: &str| format!("\n    def more(self):\n        return {body}\n");
    let call = "{X} made `K.size` a property, but {Y} added `self.size()`";
    let read = "{X} made `K.size` a method, but {Y} added a read of `self.size` without calling it";
    for (old, new, body, message) in [
        (METHOD, PROPERTY, "self.size()", call),
        (PROPERTY, METHOD, "self.size", read),
    ] {
        let base = format!("{old}{pad}");
        let changed = format!("{new}{pad}");
        let used = format!("{old}{pad}{}", add(body));
        let files = [file("a.py", &base, &changed, &used)];
        assert_finds(body, &files, "a.py", message);
    }
}

#[test]
fn ignores_a_property_that_may_be_callable() {
    let head = "from typing import Any, Callable\nfrom functools import cached_property\n\n\n";
    let cases = [
        ("Callable", "@property", " -> Callable", "return self._size"),
        ("Callable[..]", "@property", " -> Callable[[], int]", "return self._size"),
        ("Any", "@property", " -> Any", "return self._size"),
        ("a class", "@property", " -> Size", "return self._size"),
        ("type", "@property", " -> type[int]", "return int"),
        ("optional", "@property", " -> Callable | None", "return self._size"),
        ("lambda", "@property", "", "return lambda: 1"),
        ("cached lambda", "@cached_property", "", "return lambda: 1"),
        ("cached Callable", "@cached_property", " -> Callable", "return self._size"),
        ("nested", "@property", "", "def f():\n            return 1\n        return f"),
        ("attribute", "@property", "", "return self._size"),
        ("call", "@property", "", "return make()"),
        ("one of two", "@property", "", "if self.a:\n            return 1\n        return self.b"),
        ("no return", "@property", "", "self.a()"),
        ("unknown decorator", "@lazy_property", "", "return 1"),
        ("abstract", "@property\n    @abstractmethod", "", "return 1"),
        ("only raises", "@property", " -> int", "raise NotImplementedError"),
    ];
    for (name, decorator, returns, body) in cases {
        let member = format!("    def size(self){returns}:\n        {body}\n");
        let method = format!("{head}class K:\n{member}");
        let property = format!("{head}class K:\n    {decorator}\n{member}");
        assert_silent(name, &two_files(&method, &property, CALL));
        assert_silent(name, &two_files(&property, &method, READ));
    }
}

#[test]
fn ignores_a_receiver_that_may_be_something_else() {
    let cases = [
        ("another class", "from a import K\n\n\nclass L:\n    def size(self):\n        return 2\n\n\ndef use(k: L):\n    return k.size()\n"),
        ("not annotated", "from a import K\n\n\ndef use(k):\n    return k.size()\n"),
        ("rebound", "from a import K\n\n\ndef use(k: K):\n    k = other(k)\n    return k.size()\n"),
        ("loop", "from a import K\n\n\ndef use(k: K):\n    for k in k.all():\n        k.size()\n"),
        ("lambda", "from a import K\n\n\ndef use(k: K):\n    return lambda k: k.size()\n"),
        ("comprehension", "from a import K\n\n\ndef use(k: K):\n    return [k.size() for k in all()]\n"),
        ("walrus", "from a import K\n\n\ndef use(k: K):\n    return (k := other()) and k.size()\n"),
        ("case", "from a import K\n\n\ndef use(k: K):\n    match other():\n        case [1, k]:\n            return k.size()\n"),
        ("case as", "from a import K\n\n\ndef use(k: K):\n    match other():\n        case int() as k:\n            return k.size()\n"),
        ("star", "from a import K\n\n\ndef use(*k: K):\n    return k.size()\n"),
        ("list", "from a import K\n\n\ndef use(k: list[K]):\n    return k.size()\n"),
        ("union", "from a import K\n\n\ndef use(k: K | L):\n    return k.size()\n"),
        ("default value", "from a import K\n\n\ndef use(k: K, n=k.size()):\n    return n\n"),
        ("star import", "from a import *\nfrom a import K\n\n\ndef use(k: K):\n    return k.size()\n"),
        ("another module", "from c import K\n\n\ndef use(k: K):\n    return k.size()\n"),
        ("rebound class", "from a import K\n\nK = wrap(K)\n\n\ndef use(k: K):\n    return k.size()\n"),
        ("type parameter", "from a import K\n\n\ndef use[K](k: K):\n    return k.size()\n"),
        ("local import", "def use():\n    from a import K\n    k = K()\n    return k.size()\n"),
        ("subclass", "from a import K\n\n\nclass L(K):\n    def size(self):\n        return 2\n\n\ndef use(k: K):\n    return k.size()\n"),
        ("stored", "from a import K\n\n\ndef use(k: K):\n    k.size = make\n    return k.size()\n"),
        ("patched", "from a import K\n\n\ndef use(k: K):\n    patch(K, 'size')\n    return k.size()\n"),
        ("try", "from a import K\n\n\ndef use(k: K):\n    try:\n        return k.size()\n    except TypeError:\n        return k.size\n"),
        ("raises", "from a import K\n\n\ndef test(k: K):\n    with pytest.raises(TypeError):\n        k.size()\n"),
        ("raises lambda", "from a import K\n\n\nclass T(TestCase):\n    def test(self, k: K):\n        self.assertRaises(TypeError, lambda: k.size())\n"),
        ("xfail", "from a import K\n\n\n@pytest.mark.xfail\ndef test(k: K):\n    k.size()\n"),
        ("expected failure", "from a import K\n\n\n@unittest.expectedFailure\ndef test(k: K):\n    k.size()\n"),
        ("xfail file", "from a import K\n\npytestmark = pytest.mark.xfail\n\n\ndef test(k: K):\n    k.size()\n"),
        ("callable", "from a import K\n\n\ndef use(k: K):\n    return k.size() if callable(k.size) else k.size\n"),
        ("type", "from a import K\n\n\ndef use(k: K):\n    return k.size() if type(k) is L else 0\n"),
        ("isinstance", "from a import K\n\n\ndef use(k: K):\n    return k.size() if isinstance(k, L) else 0\n"),
    ];
    for (name, user) in cases {
        assert_silent(name, &two_files(METHOD, PROPERTY, user));
        let read = user.replace("k.size()", "k.size");
        assert_silent(name, &two_files(PROPERTY, METHOD, &read));
    }
}

#[test]
fn ignores_a_class_that_is_unsure() {
    let pair = |head: &str, tail: &str| {
        let member = "    def size(self):\n        return 1\n";
        (
            format!("{head}{member}{tail}"),
            format!("{head}    @property\n{member}{tail}"),
        )
    };
    let cases = [
        ("metaclass", "class K(metaclass=M):\n", ""),
        ("Protocol", "class K(Protocol):\n", ""),
        ("decorated", "@wrap\nclass K:\n", ""),
        ("defined twice", "class K:\n    pass\n\n\nclass K:\n", ""),
        ("rebound", "class K:\n", "\n\nK = wrap(K)\n"),
        ("splat bases", "if A:\n    pass\n\n\nclass O:\n    pass\n\n\nclass K(*bases):\n", ""),
        ("property rebound", "from x import property\n\n\nclass K:\n", ""),
        ("star import", "from x import *\n\n\nclass K:\n", ""),
        ("setattr", "class K:\n", "\n\nsetattr(K, name, 1)\n"),
        ("__new__", "class K:\n    def __new__(cls):\n        return L()\n\n", ""),
        ("body binds it", "class K:\n", "\n    size = wrap(size)\n"),
        ("assigned", "class K:\n", "\n\nK.size = make\n"),
    ];
    for (name, head, tail) in cases {
        let (method, property) = pair(head, tail);
        assert_silent(name, &two_files(&method, &property, CALL));
        assert_silent(name, &two_files(&property, &method, READ));
    }
    let setter = "\n    @size.setter\n    def size(self, n):\n        pass\n";
    let with_setter = format!("{PROPERTY}{setter}");
    assert_silent("setter", &two_files(METHOD, &with_setter, CALL));
    // `K()` may give anything a base decides.
    let sub = |text: &str| text.replace("class K", "class K(Base)");
    let user = "from a import K\n\n\ndef use():\n    k = K()\n    return k.size()\n";
    assert_silent("base", &two_files(&sub(METHOD), &sub(PROPERTY), user));
}

#[test]
fn ignores_what_the_merge_did_not_break() {
    let other = CALL.replace("use", "more");
    for (name, files) in [
        // `[base, the side that changes K, the other side]`.
        ("one side only", vec![file("a.py", METHOD, PROPERTY, METHOD), file("b.py", "", CALL, "")]),
        ("in base", vec![file("a.py", METHOD, PROPERTY, METHOD), file("b.py", CALL, CALL, CALL)]),
        ("broken on both sides", vec![file("a.py", METHOD, PROPERTY, METHOD), file("b.py", "", CALL, CALL)]),
        ("moved", vec![
            file("a.py", METHOD, PROPERTY, METHOD),
            file("b.py", CALL, CALL, ""),
            file("c.py", "", "", CALL),
        ]),
        ("both changed it", vec![file("a.py", METHOD, PROPERTY, PROPERTY), file("b.py", "", "", CALL)]),
        ("already a property", vec![file("a.py", PROPERTY, PROPERTY, PROPERTY), file("b.py", "", "", CALL)]),
        ("fits the property", two_files(METHOD, PROPERTY, READ)),
        ("fits the method", two_files(PROPERTY, METHOD, CALL)),
        ("no change of kind", two_files(METHOD, &METHOD.replace('1', "2"), &other)),
    ] {
        assert_silent(name, &files);
    }
}

/// The other side only makes the receiver of an old use readable: the side
/// that changed the kind has the same broken use.
#[test]
fn ignores_an_old_use_whose_receiver_became_readable() {
    let import = "from a import K\n\n\n";
    let hinted = format!("{import}def use(k: K):\n    return k.size() + 1\n");
    let bare = hinted.replace("k: K", "k");
    let package = file("p.py", "from a import K\n", "from a import K\n", "from a import K\n");
    let cases = [
        ("annotated", bare.clone(), hinted.clone()),
        (
            "guard removed",
            format!("{import}def use(k: K):\n    if isinstance(k, K):\n        return k.size() + 1\n"),
            hinted.clone(),
        ),
        (
            "try removed",
            format!("{import}def use(k: K):\n    try:\n        return k.size() + 1\n    except TypeError:\n        return 0\n"),
            hinted.clone(),
        ),
        (
            "rebinding removed",
            format!("{import}def use(k: K):\n    k = k or K()\n    return k.size() + 1\n"),
            hinted.clone(),
        ),
        ("import path", hinted.replace("from a", "from p"), hinted.clone()),
        ("star import", hinted.replace("import K", "import *"), hinted.clone()),
        ("renamed", bare.replace("(k)", "(q)").replace("k.size", "q.size"), hinted.clone()),
        (
            "annotated, and an unsure use added",
            bare.clone(),
            format!("{hinted}\n\ndef more(k):\n    return k.size()\n"),
        ),
        (
            "annotated and renamed, and an unsure use added",
            bare.clone(),
            format!("{}\n\ndef more(k):\n    return k.size()\n", hinted.replace("use", "used")),
        ),
    ];
    for (name, old, new) in &cases {
        let files = |a: File, old: &str, new: &str| vec![a, package.clone(), file("b.py", old, old, new)];
        assert_silent(name, &files(file("a.py", METHOD, PROPERTY, METHOD), old, new));
        let read = |text: &str| text.replace("size()", "size");
        let a = file("a.py", PROPERTY, METHOD, PROPERTY);
        assert_silent(name, &files(a, &read(old), &read(new)));
    }
    let moved = [
        file("a.py", METHOD, PROPERTY, METHOD),
        file("b.py", &bare, &bare, ""),
        file("c.py", "", "", &hinted),
    ];
    assert_silent("annotated and moved", &moved);
}

#[test]
fn reports_only_the_new_use_beside_old_ones() {
    let bare = CALL.replace("k: K", "k");
    let new = "\n\ndef more(j: K):\n    return j.size()\n";
    let message = CALLED.replace("k.size", "j.size");
    let a = || file("a.py", METHOD, PROPERTY, METHOD);
    // The old use stays unreadable, or becomes readable.
    for old in [&bare, CALL] {
        let files = [a(), file("b.py", &bare, &bare, &format!("{old}{new}"))];
        assert_finds("beside an old use", &files, "b.py", &message);
    }
    // One moves to `c.py`, which is not reported, and `d.py` has a new one.
    let files = [
        a(),
        file("b.py", &bare, &bare, ""),
        file("c.py", "", "", CALL),
        file("d.py", "", "", &format!("from a import K\n{new}")),
    ];
    assert_finds("beside a moved use", &files, "d.py", &message);
}

#[test]
fn an_unreadable_file_that_may_override_it_silences() {
    let versions = |notes: &'static str| {
        [
            FileVersions { path: "a.py", base: METHOD, ours: PROPERTY, theirs: METHOD, merged: PROPERTY },
            FileVersions { path: "b.py", base: "", ours: "", theirs: CALL, merged: CALL },
            FileVersions { path: "c.pyx", base: notes, ours: notes, theirs: notes, merged: notes },
        ]
    };
    assert_eq!(check_merge(&versions("cdef other")).len(), 1);
    assert_eq!(check_merge(&versions("class L(K):\n    size = 1")), []);
}
