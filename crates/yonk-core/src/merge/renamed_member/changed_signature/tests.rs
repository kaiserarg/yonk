use super::*;
use crate::merge::{merge_files, MergeOutcome};
use std::cell::Cell;
use std::path::Path;

thread_local! {
    /// The parts of trees read for definitions and calls on this thread.
    static READ: Cell<usize> = const { Cell::new(0) };
}

pub(super) fn count() {
    READ.set(READ.get() + 1);
}

/// A Java file of `methods` methods that all call `make`, with `own` behind
/// the first half of them.
fn java(methods: usize, own: &str) -> String {
    let method = |i| {
        format!("    int m{i}(int a, String b) {{\n        int c = make(a, {i});\n        return list.get(c) + b.size();\n    }}\n\n")
    };
    let half = methods / 2;
    let [first, last] = [0..half, half..methods].map(|r| r.map(method).collect::<String>());
    let make = "    int make(int n, int k) {\n        return n;\n    }\n";
    ["class T {\n", &first, own, &last, make, "}\n"].concat()
}

#[test]
fn a_big_file_is_read_only_where_it_differs() {
    let added = |name: &str| {
        format!("    int {name}(int a) {{\n        return make(a, 7) + list.get(a);\n    }}\n\n")
    };
    let read = [20, 2_000].map(|methods| {
        let base = java(methods, "");
        let [ours, theirs] = ["second", "third"].map(|name| java(methods, &added(name)));
        READ.set(0);
        let merged = merge_files(
            Path::new("T.java"),
            &base,
            &ours,
            &theirs,
            &crate::MergeOptions::default(),
        );
        let clean = matches!(merged, Ok(MergeOutcome::Clean(_)));
        assert!(clean, "{methods} methods: {merged:?}");
        READ.get()
    });
    assert!(read[0] > 0, "the rule wasn't asked");
    assert_eq!(read[0], read[1], "more methods, more reading");
}

/// The names that base and `side` both define with other signatures, from
/// reading both whole.
fn changed<'a>(lang: Language, parses: [&Parsed; 2], texts: [&'a str; 2]) -> Vec<&'a str> {
    let wanted: HashSet<&str> = texts
        .iter()
        .flat_map(|t| t.split(|c| !in_name(c)))
        .collect();
    let [base, side] =
        [0, 1].map(|i| Names::of(lang, parses[i].tree.root_node(), texts[i], &wanted).defined);
    let other = |(key, was): (&Key<'a>, _)| {
        let is = side.get(key)?;
        (is != was).then(|| key.1.trim_start_matches('@'))
    };
    let mut names: Vec<&str> = base.iter().filter_map(other).collect();
    names.sort_unstable();
    names
}

/// A file, what base and a side have in it at `HERE`, and the names whose
/// signatures changed.
type Case = (
    &'static str,
    &'static str,
    [&'static str; 2],
    &'static [&'static str],
);

#[test]
fn finds_every_changed_signature() {
    let cases: &[Case] = &[
        (
            "t.java",
            "class T { HERE }",
            ["void a(int n) {}", "void a(String n) {}"],
            &["a"],
        ),
        (
            "t.java",
            "class T { HERE }",
            ["void a(int n) { b(); }", "void a(int n) { c(); }"],
            &[],
        ),
        // An overload beside one that stays, added and deleted.
        (
            "t.java",
            "class T { void a() {} int x; HERE }",
            ["", "void a(int n) {}"],
            &["a"],
        ),
        (
            "t.java",
            "class T { HERE int x; void a() {} }",
            ["void a(int n) {}", ""],
            &["a"],
        ),
        // Moved, and swapped with an edit beside it.
        (
            "t.java",
            "class T { HERE }",
            [
                "void a(int n) {} void b() {}",
                "void b() { x(); } void a(int n) {}",
            ],
            &[],
        ),
        (
            "t.java",
            "class T { HERE }",
            [
                "void a(int n) {} void a() {} void b() {}",
                "void b() {} void a() {}",
            ],
            &["a"],
        ),
        // In a class that is new to the side, and deep in a method.
        (
            "t.java",
            "class T { void a() {} HERE }",
            ["", "class U { void a(int n) {} }"],
            &["a"],
        ),
        (
            "t.java",
            "class T { void b() { if (x) { new T() { HERE }; } } }",
            ["void a() {}", "void a(int n) {}"],
            &["a"],
        ),
        (
            "T.cs",
            "class T { HERE }",
            ["void @in(int n) {}", "void @in() {}"],
            &["in"],
        ),
        (
            "T.cs",
            "class T { HERE }",
            ["void A() {}", "void A<X>() {}"],
            &["A"],
        ),
        // The name of the class is that of its constructor.
        (
            "t.ts",
            "HERE constructor(n: number) {} }\nclass V { constructor() {} }",
            ["class T {", "class V {"],
            &["V"],
        ),
        (
            "t.ts",
            "class T { HERE }",
            ["constructor() {}", "constructor(n: number) {}"],
            &["T"],
        ),
        ("t.js", "const a = HERE;", ["x => x", "(x, y) => x"], &["a"]),
        ("t.js", "const a = HERE;", ["x => x", "x => x + 1"], &[]),
        // A decorator counts for the function under it, which is the same.
        (
            "t.py",
            "class T:\n    HERE\n    def a(x, y):\n        pass\n",
            ["@classmethod", "@staticmethod"],
            &["a"],
        ),
        (
            "t.py",
            "class T:\n    def __init__(self, HERE):\n        pass\n",
            ["a", "a, b"],
            &["T"],
        ),
        (
            "t.go",
            "package t\n\nfunc (t T) a(HERE) {}\n",
            ["n int", "n string"],
            &["a"],
        ),
        (
            "t.rs",
            "impl T { fn a(&self, HERE) {} }",
            ["n: u8", "n: u8, m: u8"],
            &["a"],
        ),
    ];
    for (path, file, here, expected) in cases {
        let lang = Language::from_path(Path::new(path)).expect("a known language");
        let [base, side] = here.map(|part| file.replace("HERE", part));
        let [b, s] = [&base, &side].map(|text| parse_with_tree(lang, text).expect("it parses"));
        let what = format!("{path}: {here:?}");
        assert_eq!(changed(lang, [&b, &s], [&base, &side]), *expected, "{what}");
        let roots = [&b, &s].map(|p| p.tree.root_node());
        // As ours and as theirs, next to a side that changed nothing.
        for (roots, texts) in [
            ([roots[0], roots[1], roots[0]], [&base, &side, &base]),
            ([roots[0], roots[0], roots[1]], [&base, &base, &side]),
        ] {
            let mut found: Vec<&str> = edited::names(lang, roots, texts.map(String::as_str))
                .into_iter()
                .collect();
            found.sort_unstable();
            assert_eq!(found, *expected, "{what}");
        }
    }
}

/// Nesting past the depth to which parts are compared is read all the same.
#[test]
fn finds_a_signature_changed_very_deep() {
    let lang = Language::from_path(Path::new("t.js")).expect("a known language");
    let file = |params: &str| {
        let (open, close) = ("{".repeat(200), "}".repeat(200));
        format!("{open} function a({params}) {{}} {close}\n")
    };
    let [base, side] = [file("x"), file("x, y")];
    let [b, s] = [&base, &side].map(|text| parse_with_tree(lang, text).expect("it parses"));
    let roots = [&b, &s, &b].map(|p| p.tree.root_node());
    let found = edited::names(lang, roots, [&base, &side, &base]);
    assert_eq!(found.into_iter().collect::<Vec<_>>(), ["a"]);
}
