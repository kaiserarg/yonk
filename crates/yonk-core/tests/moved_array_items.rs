//! An item of a named list (a variable, a field, an attribute) that one side
//! moved and the other removed or moved elsewhere: git's line merge is clean and
//! has the item back, or twice.

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

const LIST: &str = "a b c d e f";

/// Files with a list (`$`, one item a line; `~` if the last has no comma).
const SHELLS: [(&str, &str, &str); 42] = [
    ("first field", "A.java", "class A {\n    static final String[] X = {\n$    };\n\n    int f() {\n        return 1;\n    }\n}\n"),
    ("field with a new", "A.java", "package p;\n\nclass A {\n    int n;\n\n    String[] x = new String[] {\n$    };\n\n    int f() {\n        return 1;\n    }\n}\n"),
    ("only member", "A.java", "class A {\n    String x[] = {\n$    };\n}\n"),
    ("constant of an interface", "A.java", "interface A {\n    int f();\n\n    String[] X = {\n$    };\n}\n"),
    ("nested type", "A.java", "class A {\n    int n;\n\n    static class B {\n        int m;\n        String[] x = {\n$        };\n    }\n}\n"),
    ("field", "A.cs", "class A\n{\n    static readonly string[] X =\n    {\n$    };\n\n    int F()\n    {\n        return 1;\n    }\n}\n"),
    ("field after another", "A.cs", "using System;\n\nnamespace N;\n\nclass A\n{\n    int n;\n\n    string[] x = new string[]\n    {\n$    };\n\n    int F() => 1;\n}\n"),
    ("untyped new", "A.cs", "class A\n{\n    int n;\n\n    string[] x = new[] {\n$    };\n}\n"),
    ("collection expression", "A.cs", "class A\n{\n    int n;\n\n    string[] x =\n    [\n$    ];\n\n    int m;\n}\n"),
    ("list", "A.cs", "class A\n{\n    int n;\n\n    List<string> x = new List<string>()\n    {\n$    };\n\n    int m;\n}\n"),
    ("list of a known type", "A.cs", "class A\n{\n    int n;\n\n    List<string> x = new()\n    {\n$    };\n\n    int m;\n}\n"),
    ("property", "A.cs", "class A\n{\n    int n;\n\n    public string[] X { get; } =\n    {\n$    };\n\n    int m;\n}\n"),
    ("computed property", "A.cs", "class A\n{\n    int n;\n\n    public string[] X => new[]\n    {\n$    };\n\n    int m;\n}\n"),
    ("second branch of an #if", "A.cs", "class A\n{\n    int n;\n#if OLD\n    int o;\n#else\n    string[] x =\n    {\n$    };\n#endif\n    int m;\n}\n"),
    // Go
    ("package var", "a.go", "package a\n\nvar X = []string{\n$}\n\nfunc F() int {\n\treturn 1\n}\n"),
    ("var of a group", "a.go", "package a\n\nvar (\n\tn = 1\n\tX = []string{\n$\t}\n\tm = 2\n)\n"),
    ("array of a known length", "a.go", "package a\n\nvar X = [...]string{\n$}\n"),
    ("local", "a.go", "package a\n\nfunc F() []string {\n\tn := 1\n\tx := []string{\n$\t}\n\tuse(n)\n\treturn x\n}\n"),
    ("local var of a method", "a.go", "package a\n\ntype A struct{}\n\nfunc (a *A) F() []string {\n\tvar x = []string{\n$\t}\n\treturn x\n}\n"),
    // Rust
    ("const slice", "a.rs", "const X: &[&str] = &[\n$];\n\nfn f() -> i32 {\n    1\n}\n"),
    ("static array", "a.rs", "static X: [&str; 6] = [\n$];\n"),
    ("const of an impl", "a.rs", "struct A;\n\nimpl A {\n    const X: &'static [&'static str] = &[\n$    ];\n\n    fn f() -> i32 {\n        1\n    }\n}\n"),
    ("local", "a.rs", "fn f() -> usize {\n    let x = [\n$    ];\n    x.len()\n}\n"),
    ("local vec", "a.rs", "fn f() -> usize {\n    let mut x = vec![\n$    ];\n    x.len()\n}\n"),
    // Python
    ("class attribute", "a.py", "class A:\n    x = [\n$    ]\n\n    def f(self):\n        return 1\n"),
    ("class attribute after another", "a.py", "class A:\n    n = 1\n    x: list[str] = [\n$    ]\n    m = 2\n"),
    ("class tuple", "a.py", "class A:\n    x = (\n$    )\n"),
    ("top-level set", "a.py", "X = {\n$}\n\n\ndef f():\n    return 1\n"),
    ("top-level frozenset", "a.py", "X = frozenset([\n$])\n\n\ndef f():\n    return 1\n"),
    ("local", "a.py", "def f():\n    x = [\n$    ]\n    return x\n"),
    ("attribute of self", "a.py", "class A:\n    def __init__(self):\n        self.x = [\n$        ]\n        self.n = 1\n"),
    // TypeScript and JavaScript
    ("class field", "a.ts", "class A {\n  n = 1;\n\n  private readonly x: string[] = [\n$  ];\n\n  f() {\n    return 1;\n  }\n}\n"),
    ("static class field", "a.js", "class A {\n  static x = [\n$  ];\n\n  f() {\n    return 1;\n  }\n}\n"),
    ("local", "a.ts", "export function f() {\n  const x = [\n$  ];\n  return x;\n}\n"),
    ("local as const", "a.tsx", "export const f = () => {\n  const x = [\n$  ] as const;\n  return x;\n};\n"),
    ("top-level Set", "a.ts", "export const X = new Set([\n$]);\n\nexport function f() {\n  return 1;\n}\n"),
    ("typed Set", "a.ts", "const X: Set<string> = new Set<string>([\n$]);\n"),
    // Java
    ("List.of in a field", "A.java", "class A {\n    int n;\n\n    List<String> x = List.of(\n~    );\n\n    int f() {\n        return 1;\n    }\n}\n"),
    ("array in a method", "A.java", "class A {\n    int f() {\n        String[] x = {\n$        };\n        return x.length;\n    }\n}\n"),
    ("new array in a method", "A.java", "class A {\n    int f() {\n        String[] x = new String[] {\n$        };\n        return x.length;\n    }\n}\n"),
    ("array in an annotation", "A.java", "class A {\n    int n;\n\n    @Names({\n$    })\n    int f() {\n        return 1;\n    }\n}\n"),
    ("named array in an annotation", "A.java", "@Names(value = {\n$})\nclass A {\n    int f() {\n        return 1;\n    }\n}\n"),
];

fn filled(shell: &str, items: &str) -> String {
    let rows: String = items
        .split(' ')
        .map(|i| match i {
            "//" => "        // note\n".to_owned(),
            _ => format!("        \"{i}\",\n"),
        })
        .collect();
    let bare = rows.strip_suffix(",\n").map(|r| format!("{r}\n"));
    shell
        .replace('$', &rows)
        .replace('~', bare.as_ref().unwrap_or(&rows))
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
fn a_moved_item_the_other_side_removed_or_moved_conflicts() {
    let mut clean = Vec::new();
    for (name, path, shell) in SHELLS {
        for (ours, theirs) in [
            ("b c d e f a", "b c d e f"),
            ("f a b c d e", "a b c d e"),
            // Moved to two places.
            ("b c d e f a", "b c a d e f"),
            // Moved here, edited there.
            ("b c d e f a", "a2 b c d e f"),
            // A comment doesn't hide it.
            ("b c // d e f a", "b c d e f"),
        ] {
            let texts = [LIST, ours, theirs].map(|l| match path.ends_with(".py") {
                true => filled(shell, l).replace("// note", "# note"),
                false => filled(shell, l),
            });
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
fn other_edits_of_one_array_stay_clean() {
    for (name, path, shell) in SHELLS {
        for (ours, theirs, want) in [
            // Moved here, another removed or edited there.
            ("b a c d e f", "a b c d e", "b a c d e"),
            ("b a c d e f", "a b c d e f2", "b a c d e f2"),
            // Two removed, one added.
            ("b c d e f", "a b c d e", "b c d e"),
            ("n a b c d e f", "a b c d e", "n a b c d e"),
        ] {
            let texts = [LIST, ours, theirs].map(|l| filled(shell, l));
            let texts = texts.each_ref().map(String::as_str);
            assert_clean(name, path, texts, &filled(shell, want));
        }
    }
}

/// The merge falls back to lines here, and the class has another name.
#[test]
fn a_renamed_class_does_not_hide_the_item() {
    for (name, path, shell) in SHELLS {
        let ours = filled(shell, "b c d e f a");
        let ours = ours
            .replace("class A", "class Renamed")
            .replace("interface A", "interface Renamed");
        let [base, theirs] = [LIST, "b c d e f"].map(|l| filled(shell, l));
        assert_conflict(name, path, [&base, &ours, &theirs]);
    }
}

/// Each array is compared with itself, not with one of the same name.
#[test]
fn an_item_may_move_between_arrays() {
    for (path, shell) in [
        ("A.java", "class A {\n    String[] x = {\n$    };\n\n    int n;\n\n    String[] y = {\n%    };\n}\n\nclass B {\n    String[] x = {\n        \"a\",\n    };\n}\n"),
        ("A.cs", "class A\n{\n    string[] x =\n    {\n$    };\n\n    int n;\n\n    string[] y =\n    {\n%    };\n}\n\nclass B\n{\n    string[] x =\n    {\n        \"a\",\n    };\n}\n"),
    ] {
        let file = |x: &str, y: &str| filled(shell, x).replace('%', &filled("$", y));
        let base = file(LIST, "p q r s");
        let ours = file("b c d e f", "p q r s a");
        let theirs = file("a b c d e", "p q r s");
        let want = file("b c d e", "p q r s a");
        assert_clean("two arrays", path, [&base, &ours, &theirs], &want);
        // Only one of the arrays goes wrong.
        let ours = file("b c d e f a", "p q r s a");
        let theirs = file("b c d e f", "p q r s");
        assert_conflict("two arrays", path, [&base, &ours, &theirs]);
    }
}

/// Lists of one name in different functions, methods and tests are told apart.
#[test]
fn an_item_may_move_between_functions() {
    for (path, shell) in [
        ("a.go", "package a\n\nfunc (a A) F() []string {\n\tx := []string{\n$\t}\n\treturn x\n}\n\nfunc (b B) F() []string {\n\tx := []string{\n%\t}\n\treturn x\n}\n"),
        ("a.rs", "impl A {\n    fn f() -> Vec<S> {\n        let x = vec![\n$        ];\n        x\n    }\n}\n\nimpl B {\n    fn f() -> Vec<S> {\n        let x = vec![\n%        ];\n        x\n    }\n}\n"),
        ("a.py", "class A:\n    def f(self):\n        x = [\n$        ]\n        return x\n\n\nclass B:\n    def f(self):\n        x = [\n%        ]\n        return x\n"),
        ("a.ts", "it('one', () => {\n  const x = [\n$  ];\n  use(x);\n});\n\nit('two', () => {\n  const x = [\n%  ];\n  use(x);\n});\n"),
        ("A.java", "class A {\n    void f() {\n        String[] x = {\n$        };\n    }\n\n    void g() {\n        String[] x = {\n%        };\n    }\n}\n"),
    ] {
        let file = |x: &str, y: &str| filled(shell, x).replace('%', &filled("$", y));
        let base = file(LIST, "p q r s");
        let ours = file("b c d e f", "p q r s a");
        let theirs = file("a b c d e", "p q r s");
        let want = file("b c d e", "p q r s a");
        assert_clean("two functions", path, [&base, &ours, &theirs], &want);
        let ours = file("b c d e f a", "p q r s a");
        let theirs = file("b c d e f", "p q r s");
        assert_conflict("two functions", path, [&base, &ours, &theirs]);
    }
}

/// Items that a version has twice can't be told apart.
#[test]
fn copies_are_not_judged() {
    for (name, path, shell) in SHELLS {
        let texts = ["a b a c d e", "a b a c d e2", "b a c d e"].map(|l| filled(shell, l));
        let texts = texts.each_ref().map(String::as_str);
        assert_clean(name, path, texts, &filled(shell, "b a c d e2"));
    }
}
