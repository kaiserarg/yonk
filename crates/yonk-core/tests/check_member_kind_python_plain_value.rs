//! A Python method that one side turns into a property returning `len(..)` or
//! an attribute that `__init__` sets to a literal, while the other side adds a
//! call of it, also outside functions (bead yonk-1lp83.165). Git merges these
//! clean.
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// A file's path and its text in base, on the side that changes the member,
/// and on the side that uses it.
type File = (&'static str, [String; 3]);

const SELF: &str = "class K:
    def __init__(self):
        self._size = 1

    def size(self):
        return self._size
";
const LEN: &str = "class K:
    def __init__(self):
        self.x = []

    def size(self):
        return len(self.x)
";
/// Both proofs, by name.
const BOTH: [(&str, &str); 2] = [("self", SELF), ("len", LEN)];
const CALL: &str = "from a import K\n\nk = K()\nx = k.size()\n";
const HINTED: &str = "from a import K\n\n\ndef use(k: K):\n    return k.size()\n";
const CALLED: &str = "{X} made `K.size` a property, but {Y} added `k.size()`";
const WAS_READ: &str =
    "{X} made `K.size` a method, but {Y} added a read of `k.size` without calling it";

fn file(path: &'static str, base: &str, changed: &str, used: &str) -> File {
    (path, [base, changed, used].map(str::to_string))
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

/// `text` with `size` as a property.
fn property(text: &str) -> String {
    let new = text.replacen("    def size(", "    @property\n    def size(", 1);
    assert_ne!(text, new);
    new
}

/// One side makes `size` of `class` a property; the other rewrites `main.py`.
fn with_user(class: &str, user: &str) -> Vec<File> {
    vec![
        file("a.py", class, &property(class), class),
        file("main.py", "x = 1\n", "x = 1\n", user),
    ]
}

/// [`with_user`], and a file `c.py` that no side changes.
fn with_other(class: &str, user: &str, other: &str) -> Vec<File> {
    let mut files = with_user(class, user);
    files.push(file("c.py", other, other, other));
    files
}

fn assert_called(name: &str, files: &[File]) {
    assert_finds(name, files, "main.py", CALLED);
}

/// Silent for a receiver at the top level and for an annotated one.
fn assert_unproven(name: &str, class: &str) {
    for user in [CALL, HINTED] {
        assert_silent(name, &with_user(class, user));
    }
}

/// [`SELF`] with `init` as the body of `__init__`.
fn with_init(init: &str) -> String {
    SELF.replace("self._size = 1", init)
}

#[test]
fn reports_the_smallest_cases() {
    assert_called("py-property-self", &with_user(SELF, CALL));
    assert_called("py-property-len", &with_user(LEN, CALL));
}

#[test]
fn reports_an_annotated_receiver_and_the_reverse() {
    for (name, class) in BOTH {
        assert_called(name, &with_user(class, HINTED));
        for user in [CALL, HINTED] {
            let files = [
                file("a.py", &property(class), class, &property(class)),
                file("main.py", "x = 1\n", "x = 1\n", &user.replace("size()", "size")),
            ];
            assert_finds(name, &files, "main.py", WAS_READ);
        }
        let object = class.replace("class K:", "class K(object):");
        assert_called(name, &with_user(&object, CALL));
    }
}

#[test]
fn reports_every_literal() {
    for literal in [
        "1", "1.5", "-1", "-1.5", "'a'", "b'a'", "f'{n}'", "'a' 'b'", "True", "False", "[]",
        "[f]", "{}", "{'a': f}", "{1}", "()", "(1, f)",
    ] {
        let class = with_init(&format!("self._size = {literal}"));
        assert_called(literal, &with_user(&class, CALL));
    }
    for (name, init) in [
        ("two stores", "self._size = 1\n        if a:\n            self._size = 2"),
        ("annotated", "self._size: int = 1"),
        ("another attribute", "self._size = 1\n        self.other = make()"),
    ] {
        assert_called(name, &with_user(&with_init(init), CALL));
    }
}

#[test]
fn reports_a_proof_inside_an_expression() {
    for (name, class, from, to) in [
        ("len + 1", LEN, "len(self.x)", "len(self.x) + 1"),
        ("self + len", SELF, "return self._size", "return self._size + len(self.y)"),
        ("one of two", SELF, "return self._size", "return self._size if self.a else 0"),
    ] {
        assert_called(name, &with_user(&class.replace(from, to), CALL));
    }
    let two = LEN.replace("return len(self.x)", "return len(self.x) or self.y");
    assert_unproven("an unknown operand", &two);
}

#[test]
fn ignores_a_len_that_may_not_be_the_builtin() {
    for (name, head) in [
        ("def", "def len(x):\n    return make\n\n\n"),
        ("import", "from b import len\n\n\n"),
        ("import as", "import b as len\n\n\n"),
        ("assignment", "len = make\n\n\n"),
        ("global", "def f():\n    global len\n    len = make\n\n\n"),
        ("builtins", "import builtins\n\nbuiltins.len = make\n\n\n"),
        ("globals", "globals()['len'] = make\n\n\n"),
        ("star import", "from b import *\n\n\n"),
    ] {
        assert_unproven(name, &format!("{head}{LEN}"));
    }
    let parameter = LEN.replace("size(self)", "size(self, len=make)");
    assert_unproven("parameter", &parameter);
    assert_unproven("method", &LEN.replace("return len(", "return self.len("));
    for args in ["", "*self.x", "self.x, 1", "**self.x", "obj=self.x"] {
        assert_unproven(args, &LEN.replace("len(self.x)", &format!("len({args})")));
    }
    for other in ["import a\n\na.len = make\n", "import a\n\nsetattr(a, 'len', make)\n"] {
        assert_silent(other, &with_other(LEN, CALL, other));
    }
}

#[test]
fn ignores_an_attribute_that_may_be_callable() {
    for value in [
        "size", "make()", "make", "lambda: 1", "None", "self.a", "a or 1", "[f][0]", "not a",
        "self.b = 1", "-a",
    ] {
        let class = with_init(&format!("self._size = {value}"));
        assert_unproven(value, &class.replace("__init__(self)", "__init__(self, size=1)"));
    }
    for (name, init) in [
        ("a literal and a name", "self._size = 1\n        self._size = make"),
        ("+=", "self._size = 1\n        self._size += a"),
        ("tuple target", "self._size, b = 1, 2"),
        ("for target", "self._size = 1\n        for self._size in a:\n            pass"),
        ("with target", "self._size = 1\n        with a as self._size:\n            pass"),
        ("deleted", "self._size = 1\n        del self._size"),
        ("only declared", "self._size: int"),
        ("never assigned", "self.other = 1"),
        ("nested function", "def f():\n            self._size = 1\n        f()"),
        ("self rebound", "self = make()\n        self._size = 1"),
        ("another object", "a._size = 1"),
        ("__class__", "self._size = 1\n        self.__class__ = L"),
        ("setattr", "self._size = 1\n        setattr(self, name, make)"),
        ("object.__setattr__", "self._size = 1\n        object.__setattr__(self, name, make)"),
        ("__dict__", "self._size = 1\n        self.__dict__.update(a)"),
        ("vars", "self._size = 1\n        vars(self).update(a)"),
    ] {
        assert_unproven(name, &with_init(init));
    }
    assert_unproven("mangled", &SELF.replace("_size", "__size"));
    let rebound = SELF.replace("return self._size", "self = make()\n        return self._size");
    assert_unproven("self rebound in the property", &rebound);
    let other = SELF.replace("return self._size", "return other._size");
    assert_unproven("another object in the property", &other);
}

#[test]
fn ignores_an_attribute_that_something_else_may_set() {
    let member = |text: &str| format!("{SELF}\n{text}");
    for (name, class) in [
        ("another method", member("    def grow(self):\n        self._size = make\n")),
        ("a literal in another method", member("    def grow(self):\n        self._size = 2\n")),
        ("__setattr__", member("    def __setattr__(self, name, value):\n        pass\n")),
        ("__getattr__", member("    def __getattr__(self, name):\n        return make\n")),
        ("property of that name", member("    @property\n    def _size(self):\n        return make\n")),
        ("in the class body", member("    _size = Descriptor()\n")),
        ("__slots__", member("    __slots__ = ('_size',)\n")),
        ("two __init__", member("    def __init__(self):\n        self._size = 1\n")),
        ("__init__ rebound", member("    __init__ = wrap(__init__)\n")),
        ("__init__ replaced", member("\nK.__init__ = make\n")),
        ("outside the class", member("\ndef f(k):\n    k._size = make\n")),
        ("another class", member("\nclass L:\n    def __init__(self):\n        self._size = 1\n")),
        ("decorated __init__", SELF.replace("    def __init__", "    @wrap\n    def __init__")),
        ("no __init__", SELF.replace("__init__", "start")),
    ] {
        assert_unproven(name, &class);
    }
    for (name, other) in [
        ("stored", "def f(k):\n    k._size = make\n"),
        ("setattr", "def f(k):\n    setattr(k, '_size', make)\n"),
        ("patch", "patch.object(K, '_size', make)\n"),
        ("object.__setattr__", "def f(k):\n    object.__setattr__(k, '_size', make)\n"),
        ("vars", "def f(k):\n    vars(k)['_size'] = make\n"),
    ] {
        assert_silent(name, &with_other(SELF, CALL, other));
        // The names mean nothing in a file that doesn't mention `_size`.
        let elsewhere = other.replace("_size", "_other");
        assert_called(name, &with_other(SELF, CALL, &elsewhere));
    }
}

#[test]
fn ignores_a_class_that_is_unsure() {
    for (name, class) in BOTH {
        for head in ["class K(Base):", "class K(metaclass=M):", "@wrap\nclass K:"] {
            let class = class.replace("class K:", head);
            assert_unproven(&format!("{name}: {head}"), &class);
        }
        let sub = "from a import K\n\n\nclass L(K):\n    def size(self):\n        return make\n";
        assert_silent(name, &with_other(class, HINTED, sub));
    }
    let sub = "from a import K\n\n\nclass L(K):\n    @property\n    def _size(self):\n        return make\n";
    assert_silent("_size overridden", &with_other(SELF, HINTED, sub));
}

/// A file that the check can't read may set the attribute.
#[test]
fn ignores_an_attribute_that_an_unreadable_file_mentions() {
    let new = property(SELF);
    let versions = |notes: &'static str| {
        [
            FileVersions { path: "a.py", base: SELF, ours: &new, theirs: SELF, merged: &new },
            FileVersions { path: "main.py", base: "", ours: "", theirs: CALL, merged: CALL },
            FileVersions { path: "c.pyx", base: notes, ours: notes, theirs: notes, merged: notes },
        ]
    };
    assert_eq!(check_merge(&versions("cdef other")).len(), 1);
    assert_eq!(check_merge(&versions("k._size = make")), []);
}

#[test]
fn reports_a_receiver_at_the_top_level() {
    for (name, user) in [
        ("in an if", "from a import K\n\nk = K()\nif b:\n    x = k.size()\n"),
        ("alias", "from a import K as J\n\nk = J()\nx = k.size()\n"),
        ("arguments", "from a import K\n\nk = K(1, b=2)\nprint(k.size())\n"),
    ] {
        assert_called(name, &with_user(SELF, user));
    }
}

#[test]
fn ignores_a_receiver_at_the_top_level_that_is_unsure() {
    let import = "from a import K\n\n";
    for (name, body) in [
        ("rebound", "k = K()\nk = make()\nx = k.size()\n"),
        ("global", "k = K()\n\ndef f():\n    global k\n    k = make()\n\nf()\nx = k.size()\n"),
        ("bound in an if", "if b:\n    k = K()\nx = k.size()\n"),
        ("another class", "k = L()\nx = k.size()\n"),
        ("not constructed", "k = K\nx = k.size()\n"),
        ("used before", "x = k.size()\nk = K()\n"),
        ("deleted", "k = K()\ndel k\nx = k.size()\n"),
        ("loop", "k = K()\nfor k in b:\n    x = k.size()\n"),
        ("try", "k = K()\ntry:\n    x = k.size()\nexcept TypeError:\n    x = k.size\n"),
        ("raises", "k = K()\nwith raises(TypeError):\n    k.size()\n"),
        ("callable", "k = K()\nx = callable(k.size) and k.size()\n"),
        ("hasattr elsewhere", "k = K()\nassert hasattr(k.size, 'a')\nx = k.size()\n"),
        ("type", "k = K()\nx = type(k) is L and k.size()\n"),
        ("star import", "from b import *\nk = K()\nx = k.size()\n"),
        ("default value", "k = K()\n\ndef f(x=k.size()):\n    return x\n"),
        ("class body", "k = K()\n\nclass L:\n    x = k.size()\n"),
        ("inside a function", "k = K()\n\ndef f():\n    return k.size()\n"),
    ] {
        assert_silent(name, &with_user(SELF, &format!("{import}{body}")));
    }
}

#[test]
fn ignores_what_the_merge_did_not_break() {
    for (name, class) in BOTH {
        let new = property(class);
        let a = |used: &str| file("a.py", class, &new, used);
        let u = |base: &str, changed: &str, used: &str| file("main.py", base, changed, used);
        for (what, files) in [
            // `[base, the side that changes K, the other side]`.
            ("only the property", vec![a(class), u("x = 1\n", "x = 1\n", "x = 1\n")]),
            ("only the call", vec![file("a.py", class, class, class), u("", "", CALL)]),
            ("both by one side", vec![a(class), u("", CALL, "")]),
            ("in base", vec![a(class), u(CALL, CALL, CALL)]),
            ("called on both sides", vec![a(class), u("", CALL, CALL)]),
            ("both made it a property", vec![a(&new), u("", "", CALL)]),
            ("already a property", vec![file("a.py", &new, &new, &new), u("", "", CALL)]),
        ] {
            assert_silent(&format!("{name}: {what}"), &files);
        }
    }
}
