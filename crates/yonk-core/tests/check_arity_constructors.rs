//! A constructor whose parameters one side changed, and a call to it that
//! the other side wrote for the old ones: `new K(1)` in TypeScript and
//! JavaScript, `K(1)` in Python (bead yonk-8lxwe).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, FindingKind, MergeSide};
use yonk_core::{parse::parse_entities, Language};

/// One side replaces the parameters `old` of `class` (its `{P}`) by `new`;
/// the other appends `tail` to the last file.
#[derive(Clone, Copy)]
struct Case<'a> {
    name: &'a str,
    /// The file with the class, a template.
    path: &'a str,
    class: &'a str,
    old: &'a str,
    new: &'a str,
    /// More files (path, text), the same on both sides but for the tail.
    others: &'a [(&'a str, &'a str)],
    tail: &'a str,
}

const TS: Case = Case {
    name: "",
    path: "x.ts",
    class:
        "export class K {\n  constructor({P}) {}\n}\n\nfunction pad1() {\n  one();\n  two();\n}\n",
    old: "a: number",
    new: "a: number, b: number",
    others: &[],
    tail: "\nexport const h = new K(1);\n",
};

const PY: Case = Case {
    name: "",
    path: "x.py",
    class:
        "class K:\n    def __init__(self{P}):\n        pass\n\n\ndef pad():\n    one()\n    two()\n",
    old: ", a",
    new: ", a, b",
    others: &[],
    tail: "\n\nh = K(1)\n",
};

fn assert_parses(name: &str, path: &str, src: &str) {
    let lang = Language::from_path(Path::new(path)).expect("a known language");
    let parsed = parse_entities(lang, src);
    assert!(parsed.is_ok(), "{name}: {path}: {parsed:?}\n{src}");
}

/// The arity findings of `case`, as (path, symbol, side), with the class
/// changed by `side`.
fn findings(case: &Case, side: MergeSide) -> Vec<(String, String, MergeSide)> {
    // Per file: path, base, the class changed, the call added, both.
    let mut files: Vec<(&str, [String; 4])> = Vec::new();
    let (old, new) = (
        case.class.replace("{P}", case.old),
        case.class.replace("{P}", case.new),
    );
    files.push((case.path, [old.clone(), new.clone(), old, new]));
    for &(path, text) in case.others {
        files.push((path, [(); 4].map(|()| text.to_string())));
    }
    let last = files.last_mut().expect("a file");
    last.1[2].push_str(case.tail);
    last.1[3].push_str(case.tail);
    for (path, versions) in &files {
        for src in versions {
            assert_parses(case.name, path, src);
        }
    }
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|(path, [base, class, call, merged])| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (class, call),
                MergeSide::Theirs => (call, class),
            };
            FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            }
        })
        .collect();
    check_merge(&versions)
        .into_iter()
        .filter(|f| f.kind == FindingKind::ArityMismatch)
        .map(|f| {
            (
                f.path.expect("a path"),
                f.symbol,
                f.side.expect("the changing side"),
            )
        })
        .collect()
}

fn one_finding(cases: &[Case]) {
    for case in cases {
        let path = case.others.last().map_or(case.path, |o| o.0);
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            assert_eq!(
                findings(case, side),
                [(path.to_string(), "K".to_string(), side)],
                "{} ({side:?} changed the class)",
                case.name
            );
        }
    }
}

fn no_finding(cases: &[Case]) {
    for case in cases {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            assert_eq!(
                findings(case, side),
                [],
                "{} ({side:?} changed the class)",
                case.name
            );
        }
    }
}

#[rustfmt::skip]
#[test]
fn a_call_for_the_old_constructor_is_reported() {
    one_finding(&[
        Case { name: "ts: parameter added", ..TS },
        Case { name: "ts: parameter removed", old: "a: number, b: number", new: "a: number", tail: "\nexport const h = new K(1, 2);\n", ..TS },
        Case { name: "ts: no argument list", old: "", new: "a: number", tail: "\nexport const h = new K;\n", ..TS },
        Case { name: "ts: type arguments", class: "export class K<T> {\n  constructor({P}) {}\n}\n", tail: "\nexport const h = new K<string>(1);\n", ..TS },
        Case { name: "ts: parameter properties", old: "private a: number", new: "private a: number, readonly b: number", ..TS },
        Case { name: "ts: not exported, with a base", class: "class B {}\nclass K extends B {\n  constructor({P}) {\n    super();\n  }\n}\n", ..TS },
        Case { name: "ts: a static method called constructor beside it", class: "class K {\n  static constructor() {}\n  constructor({P}) {}\n}\n", ..TS },
        Case { name: "js", path: "x.js", old: "a", new: "a, b", ..TS },
        Case { name: "ts: in a function", tail: "\nfunction g() {\n  return new K(1);\n}\n", ..TS },
        Case { name: "py: parameter added", ..PY },
        Case { name: "py: parameter removed", old: ", a, b", new: ", a", tail: "\n\nh = K(1, 2)\n", ..PY },
        Case { name: "py: in a function", tail: "\n\ndef g():\n    return K(1)\n", ..PY },
        Case { name: "py: docstring, constant and other methods", class: "class K:\n    \"\"\"Has an __init__.\"\"\"\n\n    # not __new__\n    n = 1\n\n    def __init__(self{P}):\n        pass\n\n    @classmethod\n    def make(cls):\n        return cls.__new__(cls)\n", ..PY },
        Case { name: "py: plain base in the file", class: "class B(object):\n    pass\n\n\nclass K(B):\n    def __init__(self{P}):\n        pass\n", ..PY },
        Case { name: "py: Exception, caught elsewhere", class: "try:\n    import q\nexcept Exception:\n    q = None\n\n\nclass K(Exception):\n    def __init__(self{P}):\n        pass\n", ..PY },
        Case { name: "py: ABC", class: "from abc import ABC\n\n\nclass K(ABC):\n    def __init__(self{P}):\n        pass\n", ..PY },
        Case { name: "py: abc.ABC", class: "import abc\n\n\nclass K(abc.ABC):\n    def __init__(self{P}):\n        pass\n", ..PY },
    ]);
}

#[rustfmt::skip]
#[test]
fn a_call_in_a_file_that_imports_the_class_is_reported() {
    let default = "export default class K {\n  constructor({P}) {}\n}\n";
    let listed = "class K {\n  constructor({P}) {}\n}\nexport { K };\n";
    one_finding(&[
        Case { name: "ts", others: &[("y.ts", "import { K } from \"./x\";\n")], ..TS },
        Case { name: "ts: extension", others: &[("y.ts", "import { J, K } from './x.js';\n")], ..TS },
        Case { name: "ts: up and down", path: "src/a/x.ts", others: &[("src/b/y.ts", "import { K } from \"../a/x\";\n")], ..TS },
        Case { name: "ts: index", path: "src/a/index.ts", others: &[("src/y.ts", "import { K } from \"./a\";\n")], ..TS },
        Case { name: "ts: parent index", path: "src/index.ts", others: &[("src/a/y.ts", "import { K } from \"..\";\n")], ..TS },
        Case { name: "ts: default", class: default, others: &[("y.ts", "import K from \"./x\";\n")], ..TS },
        Case { name: "ts: export list", class: listed, others: &[("y.ts", "import { K } from \"./x\";\n")], ..TS },
        Case { name: "py", others: &[("y.py", "from x import K\n")], ..PY },
        Case { name: "py: relative", path: "app/x.py", others: &[("app/y.py", "from .x import J, K\n")], ..PY },
        Case { name: "py: in the function", others: &[("y.py", "import os\n")], tail: "\n\ndef g():\n    from x import K\n\n    return K(1)\n", ..PY },
    ]);
}

#[rustfmt::skip]
#[test]
fn an_unrelated_name_is_no_finding() {
    let renamed = "class K {\n  constructor({P}) {}\n}\nexport { K as J };\n";
    no_finding(&[
        Case { name: "ts: function K in another file", others: &[("y.ts", "function K(a: number) {}\n")], ..TS },
        Case { name: "ts: function K in a function", tail: "\nfunction g() {\n  function K(a: number) {}\n  return new K(1);\n}\n", ..TS },
        Case { name: "ts: class K in another file", others: &[("y.ts", "class K {\n  constructor(a: number) {}\n}\n")], ..TS },
        Case { name: "ts: K of a package", others: &[("y.ts", "import { K } from \"x\";\n")], ..TS },
        Case { name: "ts: K of another file", others: &[("y.ts", "import { K } from \"./z\";\n")], ..TS },
        Case { name: "ts: above the root", others: &[("y.ts", "import { K } from \"../x\";\n")], ..TS },
        Case { name: "ts: global K", others: &[("y.ts", "import { L } from \"./x\";\n")], ..TS },
        Case { name: "ts: another export as K", others: &[("y.ts", "import { J as K } from \"./x\";\n")], ..TS },
        Case { name: "ts: default export that is not K", others: &[("y.ts", "import K from \"./x\";\n")], ..TS },
        Case { name: "ts: exported under another name", class: renamed, others: &[("y.ts", "import { K } from \"./x\";\n")], ..TS },
        Case { name: "ts: member", tail: "\nexport const h = new a.K(1);\n", ..TS },
        Case { name: "ts: without new", tail: "\nexport const h = K(1);\n", ..TS },
        Case { name: "js: reassigned", path: "x.js", class: "class K {\n  constructor({P}) {}\n}\nK = wrap(K);\n", old: "a", new: "a, b", ..TS },
        Case { name: "py: def K in the file", class: "class K:\n    def __init__(self{P}):\n        pass\n\n\ndef K(a):\n    pass\n", ..PY },
        Case { name: "py: def K in another file", others: &[("y.py", "def K(a):\n    pass\n")], ..PY },
        Case { name: "py: class K in another file", others: &[("y.py", "class K:\n    def __init__(self, a):\n        pass\n")], ..PY },
        Case { name: "py: K of another module", others: &[("y.py", "from z import K\n")], ..PY },
        Case { name: "py: K of either module", others: &[("y.py", "try:\n    from fast import K\nexcept ImportError:\n    from x import K\n")], ..PY },
        Case { name: "py: no import", others: &[("y.py", "import os\n")], ..PY },
        Case { name: "py: wildcard import", others: &[("y.py", "from x import K\nfrom z import *\n")], ..PY },
        Case { name: "py: another name as K", others: &[("y.py", "from x import J as K\n")], ..PY },
        Case { name: "py: module K", others: &[("y.py", "import K\n")], ..PY },
        Case { name: "py: member", tail: "\n\nh = a.K(1)\n", ..PY },
    ]);
}

#[rustfmt::skip]
#[test]
fn a_call_with_uncountable_arguments_is_no_finding() {
    no_finding(&[
        Case { name: "ts: spread", tail: "\nexport const h = new K(...xs);\n", ..TS },
        Case { name: "ts: spread after one", tail: "\nexport const h = new K(1, ...xs);\n", ..TS },
        Case { name: "py: splat", tail: "\n\nh = K(*xs)\n", ..PY },
        Case { name: "py: keyword", tail: "\n\nh = K(a=1)\n", ..PY },
        Case { name: "py: keyword splat", tail: "\n\nh = K(**kw)\n", ..PY },
    ]);
}

#[rustfmt::skip]
#[test]
fn a_name_a_local_hides_is_no_finding() {
    no_finding(&[
        Case { name: "ts: parameter", tail: "\nfunction g(K: any) {\n  return new K(1);\n}\n", ..TS },
        Case { name: "ts: const", tail: "\nfunction g() {\n  const K = pick();\n  return new K(1);\n}\n", ..TS },
        Case { name: "ts: loop variable", tail: "\nfor (const K of ks) {\n  new K(1);\n}\n", ..TS },
        Case { name: "ts: local class", tail: "\nfunction g() {\n  class K {\n    constructor(a: number) {}\n  }\n  return new K(1);\n}\n", ..TS },
        Case { name: "py: parameter", tail: "\n\ndef g(K):\n    return K(1)\n", ..PY },
        Case { name: "py: assignment", tail: "\n\ndef g():\n    K = pick()\n    return K(1)\n", ..PY },
        Case { name: "py: loop variable", tail: "\n\ndef g():\n    for K in ks:\n        K(1)\n", ..PY },
        Case { name: "py: comprehension", tail: "\n\nh = [K(1) for K in ks]\n", ..PY },
        Case { name: "py: local class", tail: "\n\ndef g():\n    class K:\n        def __init__(self, a):\n            pass\n\n    return K(1)\n", ..PY },
        Case { name: "py: loop variable of the module", tail: "\n\nfor K in ks:\n    K(1)\n", ..PY },
        Case { name: "py: rebound through global", tail: "\n\ndef g():\n    global K\n    K = pick()\n\n\nh = K(1)\n", ..PY },
    ]);
}

#[rustfmt::skip]
#[test]
fn an_unknown_constructor_is_no_finding() {
    let ts = |name, class| Case { name, class, ..TS };
    let py = |name, class| Case { name, class, ..PY };
    no_finding(&[
        ts("ts: inherited", "class B {\n  constructor({P}) {}\n}\nclass K extends B {}\n"),
        ts("ts: overloads", "class K {\n  constructor(s: string);\n  constructor({P});\n  constructor(...a: any[]) {}\n}\n"),
        ts("ts: reads arguments", "class K {\n  constructor({P}) {\n    use(arguments);\n  }\n}\n"),
        ts("ts: only a static method called constructor", "class K {\n  static constructor({P}) {}\n}\n"),
        ts("ts: abstract", "abstract class K {\n  constructor({P}) {}\n}\n"),
        ts("ts: declared", "declare class K {\n  constructor({P});\n}\n"),
        ts("ts: in a namespace", "namespace N {\n  export class K {\n    constructor({P}) {}\n  }\n}\n"),
        ts("ts: class expression", "const J = class K {\n  constructor({P}) {}\n};\n"),
        py("py: metaclass", "class K(metaclass=M):\n    def __init__(self{P}):\n        pass\n"),
        py("py: __new__", "class K:\n    def __new__(cls, *a):\n        return object.__new__(cls)\n\n    def __init__(self{P}):\n        pass\n"),
        py("py: __new__ in a base", "class B:\n    def __new__(cls, *a):\n        return object.__new__(cls)\n\n\nclass K(B):\n    def __init__(self{P}):\n        pass\n"),
        py("py: metaclass of a base", "class B(metaclass=M):\n    pass\n\n\nclass K(B):\n    def __init__(self{P}):\n        pass\n"),
        py("py: dataclass", "@dataclass\nclass K:\n    def __init__(self{P}):\n        pass\n"),
        py("py: another decorator", "@register(\"k\")\nclass K:\n    def __init__(self{P}):\n        pass\n"),
        py("py: no __init__", "class B:\n    def __init__(self{P}):\n        pass\n\n\nclass K(B):\n    pass\n"),
        py("py: decorated __init__", "class K:\n    @inject\n    def __init__(self{P}):\n        pass\n"),
        py("py: two __init__", "class K:\n    def __init__(self):\n        pass\n\n    def __init__(self{P}):\n        pass\n"),
        py("py: __init__ under a condition", "class K:\n    def __init__(self{P}):\n        pass\n\n    if fast:\n        def __init__(self, a):\n            pass\n"),
        py("py: assigned __init__", "class K:\n    def __init__(self{P}):\n        pass\n\n    __init__ = wrap(__init__)\n"),
        py("py: Enum", "from enum import Enum\n\n\nclass K(Enum):\n    A = 1\n\n    def __init__(self{P}):\n        pass\n"),
        py("py: bases in a cycle, one foreign", "class A(B):\n    pass\n\n\nclass B(A, z.C):\n    pass\n\n\nclass K(A):\n    def __init__(self{P}):\n        pass\n"),
        py("py: rebound base", "class B:\n    pass\n\n\nB = wrap(B)\n\n\nclass K(B):\n    def __init__(self{P}):\n        pass\n"),
        py("py: fallback class", "try:\n    from fast import K\nexcept ImportError:\n    class K:\n        def __init__(self{P}):\n            pass\n"),
        py("py: replaced by a faster one", "class K:\n    def __init__(self{P}):\n        pass\n\n\ntry:\n    from fast import K\nexcept ImportError:\n    pass\n"),
        py("py: wrapped", "class K:\n    def __init__(self{P}):\n        pass\n\n\nK = wrap(K)\n"),
        Case { name: "py: wrapped, called from another file", others: &[("y.py", "from x import K\n")], ..py("", "class K:\n    def __init__(self{P}):\n        pass\n\n\nK = wrap(K)\n") },
    ]);
}

#[rustfmt::skip]
#[test]
fn a_call_that_still_fits_is_no_finding() {
    no_finding(&[
        Case { name: "ts: optional", new: "a: number, b?: number", ..TS },
        Case { name: "ts: default", new: "a: number, b = 1", ..TS },
        Case { name: "ts: rest", new: "a: number, ...b: number[]", ..TS },
        Case { name: "ts: the new number", tail: "\nexport const h = new K(1, 2);\n", ..TS },
        Case { name: "py: default", new: ", a, b=1", ..PY },
        Case { name: "py: variadic", new: ", a, *b", ..PY },
        Case { name: "py: keyword-only", new: ", a, *, b", ..PY },
        Case { name: "same constructor", new: TS.old, ..TS },
    ]);
}

#[test]
fn only_a_change_of_one_side_that_the_merge_kept_counts() {
    for case in [TS, PY] {
        let old = case.class.replace("{P}", case.old);
        let new = case.class.replace("{P}", case.new);
        let called = |class: &str| format!("{class}{}", case.tail);
        for (name, ours, theirs, merged) in [
            ("both changed it", new.clone(), called(&new), called(&new)),
            ("the merge kept the old", new, called(&old), called(&old)),
        ] {
            for (ours, theirs) in [(&ours, &theirs), (&theirs, &ours)] {
                let found = check_merge(&[FileVersions {
                    path: case.path,
                    base: &old,
                    ours,
                    theirs,
                    merged: &merged,
                }]);
                assert!(
                    found.iter().all(|f| f.kind != FindingKind::ArityMismatch),
                    "{}: {name}: {found:?}",
                    case.path
                );
            }
        }
    }
}
