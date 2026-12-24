//! A Python `self.x` one side removes while the other adds a read of it in
//! the same class: git merges it clean and the read raises `AttributeError`
//! (bead yonk-dkrel). Every case runs in both side orders, on git's merged
//! text.
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// The bead's case. A [`Case`] edits it by replacing text.
const BASE: &str = "\
class A:
    def __init__(self):
        self.a = 1
        self.b = 2

    def p(self):
        one()
        two()
";

const STORE: &str = "        self.b = 2\n";
const READ: &str = "\n    def h(self):\n        return self.b\n";

/// `base`; one side replaces `remove.0` with `remove.1`, the other appends
/// `add`.
struct Case {
    name: &'static str,
    base: String,
    remove: (&'static str, &'static str),
    add: &'static str,
}

fn case(name: &'static str, base: impl Into<String>) -> Case {
    Case {
        name,
        base: base.into(),
        remove: (STORE, ""),
        add: READ,
    }
}

/// [`BASE`] with one replacement.
fn with(from: &str, to: &str) -> String {
    assert!(BASE.contains(from), "{from}");
    BASE.replacen(from, to, 1)
}

/// The bead's case with another read.
fn reading(name: &'static str, add: &'static str) -> Case {
    Case {
        add,
        ..case(name, BASE)
    }
}

/// `[base, removing, reading]`.
fn sides(c: &Case) -> [String; 3] {
    assert!(c.base.contains(c.remove.0), "{}", c.name);
    [
        c.base.clone(),
        c.base.replacen(c.remove.0, c.remove.1, 1),
        format!("{}{}", c.base, c.add),
    ]
}

/// `[base, ours, theirs, merged]` as git merges it, with the removing side,
/// in both side orders.
fn versions(c: &Case) -> [([String; 4], MergeSide); 2] {
    let [base, removing, reading] = sides(c);
    [
        (&removing, &reading, MergeSide::Ours),
        (&reading, &removing, MergeSide::Theirs),
    ]
    .map(|(o, t, side)| {
        let merged = merge_lines(&base, o, t, &Labels::default());
        assert!(merged.is_clean(), "{}: {}", c.name, merged.text);
        let all = [base.clone(), o.clone(), t.clone(), merged.text];
        for text in &all {
            let parsed = parse_entities(Language::Python, text);
            assert!(parsed.is_ok(), "{}: {parsed:?}\n{text}", c.name);
        }
        (all, side)
    })
}

fn broken(found: Vec<Finding>) -> Vec<Finding> {
    found
        .into_iter()
        .filter(|f| f.kind == FindingKind::BrokenReference)
        .collect()
}

fn found([b, o, t, m]: &[String; 4]) -> Vec<Finding> {
    broken(check(Language::Python, b, o, t, m))
}

fn assert_one(c: &Case, symbol: &str) {
    for (v, side) in versions(c) {
        let found = found(&v);
        assert_eq!(found.len(), 1, "{}: {found:?}\n{}", c.name, v[3]);
        assert_eq!(found[0].symbol, symbol, "{}", c.name);
        assert_eq!(found[0].side, Some(side), "{}", c.name);
    }
}

fn assert_none(c: &Case) {
    for (v, _) in versions(c) {
        let found = found(&v);
        assert!(found.is_empty(), "{}: {found:?}\n{}", c.name, v[3]);
    }
}

#[test]
fn a_removed_attribute_the_other_side_reads_is_reported_once() {
    let cases = [
        case("the bead's case", BASE),
        reading(
            "two reads",
            "\n    def h(self):\n        x(self.b)\n        return self.b\n",
        ),
        reading("augmented", "\n    def h(self):\n        self.b += 1\n"),
        reading("item store", "\n    def h(self):\n        self.b[0] = 1\n"),
        reading("inner store", "\n    def h(self):\n        self.b.c = 1\n"),
        reading(
            "closure",
            "\n    def h(self):\n        return lambda y: self.b + y\n",
        ),
        reading(
            "property",
            "\n    @property\n    def h(self):\n        return self.b\n",
        ),
        reading(
            "f-string",
            "\n    def h(self):\n        return f\"{self.b}\"\n",
        ),
        reading(
            "try without except",
            "\n    def h(self):\n        try:\n            return self.b\n        finally:\n            x()\n",
        ),
        reading(
            "first parameter `this`",
            "\n    def h(this, y=1):\n        return this.b\n",
        ),
        case("dataclass", format!("@dataclass\n{BASE}")),
        case(
            "dataclass call",
            format!("@dataclasses.dataclass(frozen=True)\n{BASE}"),
        ),
        case("object", with("class A:", "class A(object):")),
        case(
            "in-file parent",
            format!("class P:\n    c = 1\n\n\n{}", with("class A:", "class A(P):")),
        ),
        Case {
            // `Z` has the same line: take the one in `A`.
            remove: (
                "        self.a = 1\n        self.b = 2\n",
                "        self.a = 1\n",
            ),
            ..case(
                "unrelated class with its own `self.b`",
                format!("class Z:\n    def __init__(self):\n        self.b = 2\n\n\n{BASE}"),
            )
        },
    ];
    for c in &cases {
        assert_one(c, "b");
    }
}

#[test]
fn removed_class_members_are_reported_once() {
    assert_one(
        &Case {
            remove: ("    b = 2\n", ""),
            ..case(
                "class attribute",
                with("class A:\n", "class A:\n    a = 1\n    b = 2\n\n"),
            )
        },
        "b",
    );
    assert_one(
        &Case {
            remove: ("    b: int\n", ""),
            ..case(
                "dataclass field",
                format!(
                    "@dataclass\n{}",
                    with("class A:\n", "class A:\n    a: int\n    b: int\n\n")
                )
                .replace(STORE, ""),
            )
        },
        "b",
    );
    // `broken_references` reports this one already.
    assert_one(
        &Case {
            remove: ("    def m(self):\n        three()\n\n", ""),
            add: "\n    def h(self):\n        return self.m()\n",
            ..case(
                "method",
                with(
                    "    def p(",
                    "    def m(self):\n        three()\n\n    def p(",
                ),
            )
        },
        "m",
    );
}

#[test]
fn check_merge_names_the_file() {
    for (v, side) in versions(&case("the bead's case", BASE)) {
        let [base, ours, theirs, merged] = &v;
        let file = FileVersions {
            path: "pkg/x.py",
            base,
            ours,
            theirs,
            merged,
        };
        let found = broken(check_merge(&[file]));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].path.as_deref(), Some("pkg/x.py"));
        assert_eq!((found[0].symbol.as_str(), found[0].side), ("b", Some(side)));

        // Another merged file that may supply the attribute: no finding.
        for (before, after) in [
            ("def f(a):\n    pass\n", "def f(a):\n    a.b = 1\n"),
            ("x = 1\n", "x = 1\n\n\nclass C(x.A):\n    b = 1\n"),
        ] {
            let other = FileVersions {
                path: "pkg/y.py",
                base: before,
                ours: after,
                theirs: before,
                merged: after,
            };
            assert_eq!(broken(check_merge(&[file, other])), [], "{after}");
        }
        // Nor when a file that can't be read names it.
        let opaque = FileVersions {
            path: "pkg/y.txtpb",
            base: "",
            ours: "b",
            theirs: "",
            merged: "b",
        };
        assert_eq!(broken(check_merge(&[file, opaque])), []);
    }
}

#[test]
fn an_attribute_still_defined_is_not_reported() {
    let two = "        two()\n";
    let also = |name, body: &str| case(name, with(two, &format!("{two}{body}")));
    let cases = [
        also("another method", "\n    def q(self):\n        self.b = 3\n"),
        also("tuple target", "        self.c, (self.b, d) = f()\n"),
        also("with target", "        with f() as self.b:\n            pass\n"),
        also("for target", "        for self.b in f():\n            pass\n"),
        also("annotated", "        self.b: int = 3\n"),
        // These two may stand for a definition elsewhere: no finding.
        also("annotated without a value", "        self.b: int\n"),
        also("deleted", "        del self.b\n"),
        also(
            "a nested function with its own `self`",
            "\n    def q(self):\n        def r(self):\n            self.b = 1\n\n        return r\n",
        ),
        case("class attribute", with("class A:\n", "class A:\n    b = 1\n\n")),
        case(
            "class attribute in a block",
            with("class A:\n", "class A:\n    if X:\n        b = 1\n\n"),
        ),
        also("property", "\n    @property\n    def b(self):\n        return 1\n"),
        case("another receiver", format!("def f(obj):\n    obj.b = 1\n\n\n{BASE}")),
        case(
            "parent",
            format!(
                "class P:\n    def __init__(self):\n        self.b  =  3\n\n\n{}",
                with("class A:", "class A(P):")
            ),
        ),
        case(
            "grandparent",
            format!(
                "class G:\n    b = 1\n\n\nclass P(G):\n    pass\n\n\n{}",
                with("class A:", "class A(P):")
            ),
        ),
        Case {
            add: "\n    def h(self):\n        return self.b\n\n\nclass S(A):\n    b = 1\n",
            ..case("subclass", BASE)
        },
        Case {
            remove: (STORE, "        helper(self)\n"),
            ..case("moved to a helper", BASE)
        },
        Case {
            remove: (STORE, "        self.setup(owner=self)\n"),
            ..case("moved to a helper, keyword", BASE)
        },
        Case {
            remove: (
                "        self.b = 2\n        old(self)\n",
                "        new(self)\n",
            ),
            ..case(
                "one helper for another",
                with(STORE, "        self.b = 2\n        old(self)\n"),
            )
        },
    ];
    for c in &cases {
        assert_none(c);
    }
}

#[test]
fn a_class_the_file_does_not_explain_is_not_reported() {
    let two = "        two()\n";
    let also = |name, body: &str| case(name, with(two, &format!("{two}{body}")));
    let cases = [
        case("unknown base", with("class A:", "class A(Base):")),
        case("dotted base", with("class A:", "class A(m.Base):")),
        case("its own name as base", with("class A:", "class A(A):")),
        case("metaclass", with("class A:", "class A(metaclass=M):")),
        case(
            "unknown base of the parent",
            format!(
                "class P(Q):\n    pass\n\n\n{}",
                with("class A:", "class A(P):")
            ),
        ),
        case("class decorator", format!("@attr.s\n{BASE}")),
        case("two decorators", format!("@dataclass\n@register\n{BASE}")),
        Case {
            remove: ("            self.b = 2\n", ""),
            add: "\n        def h(self):\n            return self.b\n",
            ..case(
                "class in a block",
                format!(
                    "if X:\n    {}",
                    BASE.trim_end().replace('\n', "\n    ") + "\n"
                ),
            )
        },
        case(
            "class name twice",
            format!("class A:\n    pass\n\n\n{BASE}"),
        ),
        case("rebound class", format!("A = None\n\n\n{BASE}")),
        case(
            "__slots__",
            with("class A:\n", "class A:\n    __slots__ = ('a', 'b')\n\n"),
        ),
        also(
            "__getattr__",
            "\n    def __getattr__(self, name):\n        return 1\n",
        ),
        also(
            "__getattribute__",
            "\n    def __getattribute__(self, name):\n        return 1\n",
        ),
        also("setattr", "        setattr(self, k, 1)\n"),
        also(
            "object.__setattr__",
            "        object.__setattr__(self, k, 1)\n",
        ),
        also("__dict__", "        self.__dict__.update(k)\n"),
        also("vars", "        vars(self).update(k)\n"),
        also(
            "hasattr",
            "        if hasattr(self, 'b'):\n            pass\n",
        ),
        also("getattr", "        getattr(self, \"b\", None)\n"),
        also("computed hasattr", "        hasattr(self, k)\n"),
        also(
            "AttributeError",
            "        try:\n            pass\n        except AttributeError:\n            pass\n",
        ),
    ];
    for c in &cases {
        assert_none(c);
    }
}

#[test]
fn a_read_that_may_not_be_of_the_attribute_is_not_reported() {
    let cases = [
        reading("other.b", "\n    def h(self, other):\n        return other.b\n"),
        reading("store", "\n    def h(self):\n        self.b = 3\n        return self.b\n"),
        reading(
            "hasattr",
            "\n    def h(self):\n        return hasattr(self, 'b') and self.b\n",
        ),
        reading(
            "try",
            "\n    def h(self):\n        try:\n            return self.b\n        except Exception:\n            return 1\n",
        ),
        reading(
            "suppress",
            "\n    def h(self):\n        with suppress(Exception):\n            return self.b\n",
        ),
        reading(
            "staticmethod",
            "\n    @staticmethod\n    def h(self):\n        return self.b\n",
        ),
        reading(
            "classmethod",
            "\n    @classmethod\n    def h(cls):\n        return cls.b\n",
        ),
        reading(
            "unknown decorator",
            "\n    @safe\n    def h(self):\n        return self.b\n",
        ),
        reading("__new__", "\n    def __new__(cls):\n        return cls.b\n"),
        reading(
            "nested function with its own `self`",
            "\n    def h(self):\n        def g(self):\n            return self.b\n\n        return g\n",
        ),
        reading(
            "lambda with its own `self`",
            "\n    def h(self):\n        return lambda *self: self.b\n",
        ),
        reading(
            "rebound",
            "\n    def h(self):\n        self = f()\n        return self.b\n",
        ),
        reading(
            "rebound by walrus",
            "\n    def h(self):\n        f(self := g())\n        return self.b\n",
        ),
        reading(
            "rebound by a comprehension",
            "\n    def h(self):\n        return [self.b for self in f()]\n",
        ),
        reading(
            "rebound by a match",
            "\n    def h(self):\n        match f():\n            case [1, *self]:\n                return self.b\n            case C(x=1) as self:\n                return self.b\n",
        ),
        reading("dunder", "\n    def h(self):\n        return self.__doc__\n"),
        reading("no first parameter", "\n    def h():\n        return self.b\n"),
        reading("only *args", "\n    def h(*args):\n        return args.b\n"),
        Case {
            remove: ("        self.__b__ = 2\n", ""),
            add: "\n    def h(self):\n        return self.__b__\n",
            ..case("removed dunder", BASE.replace("self.b", "self.__b__"))
        },
    ];
    for c in &cases {
        assert_none(c);
    }
}

#[test]
fn a_problem_the_merge_did_not_cause_is_not_reported() {
    let two = "        two()\n";
    // Base already reads an attribute nothing ever set; the sides change
    // other lines.
    assert_none(&Case {
        remove: ("        self.a = 1\n", ""),
        add: "\n    def k(self):\n        return 1\n",
        ..case(
            "already in base",
            BASE.replace(STORE, "        three()\n") + READ,
        )
    });
    // Or one side adds a second such read.
    assert_none(&Case {
        remove: ("        self.a = 1\n", ""),
        add: "\n    def k(self):\n        return self.b\n",
        ..case(
            "already in base, read again",
            BASE.replace(STORE, "        three()\n") + READ,
        )
    });
    // Only the reading side has the problem, and has it alone.
    assert_none(&Case {
        remove: ("        self.a = 1\n", ""),
        ..case(
            "already on the reading side",
            BASE.replace(STORE, "        three()\n"),
        )
    });
    // Neither gives the attribute a value, so the reading side was broken
    // before the other removed it.
    for (name, line) in [
        ("only annotated", "        self.b: int\n"),
        ("only deleted", "        del self.b\n"),
        ("only deleted, in a list", "        del self.c, self.b\n"),
        ("only deleted, in a tuple", "        del (self.c, self.b)\n"),
    ] {
        assert_none(&Case {
            remove: (line, ""),
            ..case(name, with(STORE, line))
        });
    }
    // The removing side still reads it itself, so it was broken alone.
    assert_none(&case(
        "already broken on the removing side",
        with(two, &format!("{two}        three(self.b)\n")),
    ));
    assert_none(&case(
        "still matched on the removing side",
        with(
            two,
            &format!("{two}        match x:\n            case self.b:\n                pass\n"),
        ),
    ));
    // The attribute was only named in the class, never defined there.
    assert_none(&Case {
        remove: ("    c = b\n", ""),
        ..case(
            "only mentioned",
            with("class A:\n", "class A:\n    a = 1\n    c = b\n\n").replace(STORE, ""),
        )
    });
}

#[test]
fn merged_text_that_does_not_parse_is_not_reported() {
    for (mut v, _) in versions(&case("broken", BASE)) {
        v[3].push_str("def (((\n");
        assert!(parse_entities(Language::Python, &v[3]).is_err());
        assert_eq!(found(&v), []);
    }
}

/// Many classes that all extend [`BASE`]'s `A`, each reading `self.a`.
/// Rebuilding the family for each class took minutes at this size.
#[test]
fn a_large_family_is_checked_in_reasonable_time() {
    let mut classes = String::new();
    for i in 0..2000 {
        classes.push_str(&format!(
            "class S{i}(A):\n    def f(self):\n        return self.a\n\n\n"
        ));
    }
    let base = format!("{classes}{BASE}");
    let last = Case {
        add: "\n    def h(self):\n        return self.b\n",
        ..case("large family", base.clone())
    };
    let defined = case(
        "large family, one member defines it",
        base.replacen("return self.a", "self.b = 3", 1),
    );
    let start = std::time::Instant::now();
    assert_one(&last, "b");
    assert_none(&defined);
    let took = start.elapsed();
    // Far above what it takes, even unoptimized on a busy machine.
    assert!(took.as_secs() < 60, "{took:?}");
}

#[test]
fn odd_input_does_not_panic_or_hang() {
    assert_none(&case(
        "cyclic bases with an unknown one",
        format!(
            "class B(A, Q):\n    pass\n\n\n{}",
            with("class A:", "class A(B):")
        ),
    ));
    // Cyclic but otherwise plain: any answer will do.
    let cyclic = case(
        "cyclic",
        format!(
            "class B(A):\n    pass\n\n\n{}",
            with("class A:", "class A(B):")
        ),
    );
    for (v, _) in versions(&cyclic) {
        found(&v);
    }
    for (v, _) in versions(&case("empty versions", BASE)) {
        for i in 0..4 {
            let mut v = v.clone();
            v[i].clear();
            assert_eq!(found(&v), [], "version {i} empty");
        }
    }
}
