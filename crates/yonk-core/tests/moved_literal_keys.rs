//! A key of a named object, dict, map or struct literal that one side moved and
//! the other removed or moved elsewhere: git's line merge is clean and has the
//! key back, or twice.

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

const KEYS: &str = "a b c d e f";

/// Files with a literal (`$`, one entry a line) and an entry of it (`@` is the
/// key, `#` its value).
const SHELLS: [(&str, &str, &str, &str); 20] = [
    ("package map", "a.go", "package a\n\nvar X = map[string]int{\n$}\n\nfunc F() int {\n\treturn 1\n}\n", "\t\"@\": #,\n"),
    ("map of a group", "a.go", "package a\n\nvar (\n\tn = 1\n\tX = map[string]int{\n$\t}\n\tm = 2\n)\n", "\t\t\"@\": #,\n"),
    ("local map", "a.go", "package a\n\nfunc F() {\n\tx := map[string]int{\n$\t}\n\tuse(x)\n}\n", "\t\t\"@\": #,\n"),
    ("map of names", "a.go", "package a\n\nfunc (t *T) F() {\n\tvar x = map[K]int{\n$\t}\n\tuse(x)\n}\n", "\t\tk.@: #,\n"),
    ("package struct", "a.go", "package a\n\nvar X = T{\n$}\n", "\t@: #,\n"),
    ("pointer to a local struct", "a.go", "package a\n\nfunc F() {\n\tx := &T{\n$\t}\n\tuse(x)\n}\n", "\t\t@: #,\n"),
    ("local object", "a.ts", "function f() {\n  const x = {\n$  };\n  use(x);\n}\n", "    @: #,\n"),
    ("typed local object", "a.ts", "export const f = () => {\n  const x: Record<string, number> = {\n$  };\n  use(x);\n};\n", "    '@': #,\n"),
    ("local object as const", "a.tsx", "function f() {\n  const x = {\n$  } as const;\n  use(x);\n}\n", "    @: #,\n"),
    ("object of computed keys", "a.js", "function f() {\n  const x = {\n$  };\n  use(x);\n}\n", "    [K.@]: #,\n"),
    ("object of methods", "a.ts", "function f() {\n  const x = {\n$  };\n  use(x);\n}\n", "    @() { return #; },\n"),
    ("frozen object", "a.js", "function f() {\n  const x = Object.freeze({\n$  });\n  use(x);\n}\n", "    @: #,\n"),
    ("class field", "a.ts", "class A {\n  n = 1;\n\n  private readonly x = {\n$  };\n\n  f() {\n    return 1;\n  }\n}\n", "    @: #,\n"),
    ("top-level object", "a.ts", "export const x = {\n$};\n", "  @: #,\n"),
    ("local dict", "a.py", "def f():\n    x = {\n$    }\n    use(x)\n", "        \"@\": #,\n"),
    ("typed dict of a method", "a.py", "class A:\n    def f(self):\n        x: dict[str, int] = {\n$        }\n        use(x)\n", "            '@': #,\n"),
    ("class attribute", "a.py", "class A:\n    n = 1\n    x = {\n$    }\n    m = 2\n", "        \"@\": #,\n"),
    ("attribute of self", "a.py", "class A:\n    def __init__(self):\n        self.x = {\n$        }\n        self.n = 1\n", "            \"@\": #,\n"),
    ("dict of names", "a.py", "def f():\n    x = {\n$    }\n    use(x)\n", "        K.@: #,\n"),
    ("top-level dict", "a.py", "X = {\n$}\n", "    \"@\": #,\n"),
];

/// `shell` with the entries `keys`; `a=7` has that value, any other key 1.
fn filled(shell: &str, entry: &str, keys: &str) -> String {
    let rows = keys.split(' ').map(|k| {
        let (key, value) = k.split_once('=').unwrap_or((k, "1"));
        entry.replace('@', key).replace('#', value)
    });
    shell.replace('$', &rows.collect::<String>())
}

/// Merges in both side orders, with both diffs and both line endings.
fn each_way([b, o, t]: [&str; 3], path: &str, mut check: impl FnMut(MergeOutcome)) {
    for algorithm in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        for crlf in [false, true] {
            for [b, o, t] in [[b, o, t], [b, t, o]] {
                let [b, o, t] = [b, o, t].map(|s| match crlf {
                    true => s.replace('\n', "\r\n"),
                    false => s.to_owned(),
                });
                let mut opts = MergeOptions::default();
                opts.line.diff_algorithm = algorithm;
                check(merge_files(Path::new(path), &b, &o, &t, &opts).expect("merges"));
            }
        }
    }
}

fn assert_conflict(name: &str, path: &str, texts: [&str; 3]) {
    each_way(texts, path, |got| {
        assert!(got.conflicts() > 0, "{name}, {path}:\n{}", got.text());
    });
}

fn assert_clean(name: &str, path: &str, texts: [&str; 3], want: &str) {
    each_way(texts, path, |got| {
        assert_eq!(got.conflicts(), 0, "{name}, {path}:\n{}", got.text());
        assert_eq!(got.text().replace("\r\n", "\n"), want, "{name}, {path}");
    });
}

#[test]
fn a_moved_key_the_other_side_removed_or_moved_conflicts() {
    let mut clean = Vec::new();
    for (name, path, shell, entry) in SHELLS {
        for (ours, theirs) in [
            ("b c d e f a", "b c d e f"),
            ("f a b c d e", "a b c d e"),
            ("a b d e f c", "a b d e f"),
            // Moved and given another value.
            ("b c d e f a=7", "b c d e f"),
            // Moved to two places.
            ("b c d e f a", "b c a d e f"),
            // Moved here, edited there.
            ("b c d e f a", "a=7 b c d e f"),
        ] {
            let texts = [KEYS, ours, theirs].map(|k| filled(shell, entry, k));
            each_way(texts.each_ref().map(String::as_str), path, |got| {
                if got.conflicts() == 0 {
                    clean.push(format!("{name}, {path}: {ours} | {theirs}"));
                }
            });
        }
    }
    clean.dedup();
    assert!(clean.is_empty(), "clean:\n{}", clean.join("\n"));
}

#[test]
fn other_edits_of_one_literal_stay_clean() {
    for (name, path, shell, entry) in SHELLS {
        for (ours, theirs, want) in [
            // Moved here, another removed or edited there.
            ("b a c d e f", "a b c d e", "b a c d e"),
            ("b a c d e f", "a b c d e f=7", "b a c d e f=7"),
            // Both removed one, and one side another.
            ("b c d e f", "b c d e", "b c d e"),
            ("a=7 b c d e f", "a b c d e", "a=7 b c d e"),
        ] {
            let texts = [KEYS, ours, theirs].map(|k| filled(shell, entry, k));
            let texts = texts.each_ref().map(String::as_str);
            assert_clean(name, path, texts, &filled(shell, entry, want));
        }
    }
}

/// An entry of several lines that both sides edited is one key still there.
#[test]
fn edits_inside_one_value_stay_clean() {
    for (path, shell) in [
        ("a.go", "package a\n\nfunc F() {\n\tx := map[string]T{\n\t\t\"a\": {\n\t\t\tP: 1,\n\t\t\tQ: 2,\n\t\t\tR: 3,\n\t\t},\n\t}\n\tuse(x)\n}\n"),
        ("a.ts", "function f() {\n  const x = {\n    a: {\n      P: 1,\n      Q: 2,\n      R: 3,\n    },\n  };\n  use(x);\n}\n"),
        ("a.py", "def f():\n    x = {\n        \"a\": {\n            \"P\": 1,\n            \"Q\": 2,\n            \"R\": 3,\n        },\n    }\n    use(x)\n"),
    ] {
        let ours = shell.replace(" 1,", " 8,");
        let theirs = shell.replace(" 3,", " 9,");
        let want = ours.replace(" 3,", " 9,");
        assert_clean("nested", path, [shell, &ours, &theirs], &want);
    }
}

/// Each literal is compared with itself: a key may move to another one.
#[test]
fn a_key_may_move_between_literals() {
    for (path, shell, entry) in [
        ("a.go", "package a\n\nfunc F() {\n\tx := map[string]int{\n$\t}\n\ty := map[string]int{\n%\t}\n\tuse(x, y)\n}\n", "\t\t\"@\": #,\n"),
        ("a.ts", "function f() {\n  const x = {\n$  };\n  const y = {\n%  };\n  use(x, y);\n}\n", "    @: #,\n"),
        ("a.py", "def f():\n    x = {\n$    }\n    y = {\n%    }\n    use(x, y)\n", "        \"@\": #,\n"),
    ] {
        let file = |x: &str, y: &str| {
            filled(shell, entry, x).replace('%', &filled("$", entry, y))
        };
        let base = file(KEYS, "p q r s");
        let ours = file("b c d e f", "p q r s a");
        let theirs = file("a b c d e", "p q r s");
        let want = file("b c d e", "p q r s a");
        assert_clean("two literals", path, [&base, &ours, &theirs], &want);
        let ours = file("b c d e f a", "p q r s a");
        let theirs = file("b c d e f", "p q r s");
        assert_conflict("two literals", path, [&base, &ours, &theirs]);
    }
}

/// The spelling of a JavaScript key doesn't count, but in Python `1` and `"1"`
/// are two keys.
#[test]
fn spellings_of_a_key() {
    let ts = |keys: &str| filled("function f() {\n  const x = {\n$  };\n  use(x);\n}\n", "    @: #,\n", keys);
    let [base, ours, theirs] = [KEYS, "b c d e f 'a'", "b c d e f"].map(ts);
    assert_conflict("quoted", "a.ts", [&base, &ours, &theirs]);
    let py = |keys: &str| filled("def f():\n    x = {\n$    }\n    use(x)\n", "        @: #,\n", keys);
    let [base, ours, theirs, want] =
        ["1 2 3 4", "1 2 3 4 \"1\"", "2 3 4", "2 3 4 \"1\""].map(py);
    assert_clean("a string", "a.py", [&base, &ours, &theirs], &want);
}

/// A getter and a setter share a key: where both sides removed the getter, the
/// key is still there.
#[test]
fn a_removed_getter_leaves_its_setter() {
    let file = |rows: &[&str]| {
        let rows = rows.concat();
        format!("function f() {{\n  const x = {{\n{rows}  }};\n  use(x);\n}}\n")
    };
    let (get, set) = ("    get a() { return 1; },\n", "    set a(v) {},\n");
    let (b, c, d) = ("    b: 1,\n", "    c: 1,\n", "    d: 1,\n");
    let base = file(&[get, b, set, c, d]);
    let ours = file(&[b, set, c, d]);
    let theirs = file(&[b, set, c]);
    assert_clean("accessors", "a.ts", [&base, &ours, &theirs], &theirs);
}
