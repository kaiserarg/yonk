//! A Python local one side removes or renames while the other side adds a use
//! of it in the same function (bead yonk-7dgrv). Git merges these clean.
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check, FindingKind, MergeSide};
use yonk_core::{merge_files, parse::parse_entities, Language, MergeOptions, MergeOutcome};

/// Git's line merge of the three texts, which must be clean.
fn git_merge(name: &str, base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("yonk-locals-py-{}-{id}", std::process::id()));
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

fn broken(base: &str, ours: &str, theirs: &str, merged: &str) -> Vec<(String, Option<MergeSide>)> {
    check(Language::Python, base, ours, theirs, merged)
        .into_iter()
        .filter(|f| f.kind == FindingKind::BrokenReference)
        .map(|f| (f.symbol, f.side))
        .collect()
}

/// A template with `{A}`, which one side changes, and `{B}`, which the other
/// side does; each pair is (old, new).
struct Case {
    name: &'static str,
    text: &'static str,
    a: (&'static str, &'static str),
    b: (&'static str, &'static str),
}

impl Case {
    fn versions(&self) -> [String; 3] {
        [
            (self.a.0, self.b.0),
            (self.a.1, self.b.0),
            (self.a.0, self.b.1),
        ]
        .map(|(a, b)| self.text.replace("{A}", a).replace("{B}", b))
    }

    /// Check git's merge in both side orders for `expected` lost names, each
    /// blamed on the side that made the `a` change.
    fn assert_finds(&self, expected: &[&str]) {
        let name = self.name;
        let [base, removed, used] = self.versions();
        for (side, ours, theirs) in [
            (MergeSide::Ours, &removed, &used),
            (MergeSide::Theirs, &used, &removed),
        ] {
            let merged = git_merge(name, &base, ours, theirs);
            for src in [&base, ours, theirs, &merged] {
                let parsed = parse_entities(Language::Python, src);
                assert!(parsed.is_ok(), "{name}: {parsed:?}\n{src}");
            }
            let want: Vec<_> = expected
                .iter()
                .map(|n| (n.to_string(), Some(side)))
                .collect();
            assert_eq!(
                broken(&base, ours, theirs, &merged),
                want,
                "{name}, removed by {side:?}\n{merged}"
            );
        }
    }
}

const fn case(
    name: &'static str,
    text: &'static str,
    a: (&'static str, &'static str),
    b: (&'static str, &'static str),
) -> Case {
    Case { name, text, a, b }
}

const F: &str = "def f():\n{A}    one()\n    two()\n    three()\n{B}";
const SET: (&str, &str) = ("    x = g()\n", "");
const USE: (&str, &str) = ("    return 1\n", "    return x\n");

#[test]
fn reports_a_lost_local() {
    let cases = [
        case("the bead's case", F, SET, USE),
        case("rename", F, ("    x = g()\n", "    y = g()\n"), USE),
        case(
            "method",
            "class C:\n    x = 0\n\n    def f(self):\n        a()\n{A}        one()\n        two()\n        three()\n{B}",
            ("        x = g()\n", ""),
            ("        return 1\n", "        return x\n"),
        ),
        case(
            "decorated async function",
            "@deco\nasync def f():\n{A}    one()\n    two()\n    three()\n{B}",
            ("    x = await g()\n", ""),
            USE,
        ),
        case(
            "nested function",
            "def f():\n    def inner():\n{A}        one()\n        two()\n        three()\n{B}\n    return inner\n",
            ("        x = g()\n", ""),
            ("        return 1\n", "        return x\n"),
        ),
        case(
            "read from a nested function",
            F,
            SET,
            ("    return 1\n", "    return lambda: x\n"),
        ),
        case(
            "for",
            F,
            ("    for x in g():\n        pass\n", "    pass\n"),
            USE,
        ),
        case(
            "tuple target",
            F,
            ("    x, *y = g()\n", "    y = g()\n"),
            USE,
        ),
        case(
            "with",
            "def f():\n{A}        one()\n    two()\n    three()\n{B}",
            ("    with g() as x:\n", "    with g():\n"),
            ("    return 1\n", "    return x\n"),
        ),
        case(
            "except",
            F,
            (
                "    try:\n        g()\n    except E as x:\n        pass\n",
                "    g()\n",
            ),
            USE,
        ),
        case(
            "walrus",
            F,
            ("    if (x := g()):\n        pass\n", "    g()\n"),
            USE,
        ),
        case(
            "walrus in a comprehension",
            F,
            ("    any((x := i) for i in g())\n", "    g()\n"),
            USE,
        ),
        case(
            "local import",
            F,
            ("    import x\n", ""),
            ("    return 1\n", "    return x.y\n"),
        ),
        case("local import alias", F, ("    from m import a as x\n", ""), USE),
        case(
            "parameter",
            "def f({A}):\n    one()\n    two()\n    three()\n{B}",
            ("x", ""),
            USE,
        ),
        case(
            "typed parameter with a default",
            "def f({A}):\n    one()\n    two()\n    three()\n{B}",
            ("a, x: int = 1", "a"),
            USE,
        ),
        case(
            "augmented assignment",
            F,
            SET,
            ("    return 1\n", "    x += 1\n    return 1\n"),
        ),
        case(
            "f-string",
            F,
            SET,
            ("    return 1\n", "    return f\"{x!r:>4}\"\n"),
        ),
        case(
            "attribute target",
            F,
            SET,
            ("    return 1\n", "    x.a = 1\n"),
        ),
        case(
            "beside a comprehension variable",
            F,
            SET,
            ("    return 1\n", "    return x, [x for x in xs]\n"),
        ),
        case(
            "first iterable of a comprehension",
            F,
            SET,
            ("    return 1\n", "    return [x for x in x]\n"),
        ),
        case(
            "beside a class attribute",
            F,
            SET,
            (
                "    return 1\n",
                "    class K:\n        x = 1\n\n        def m(self):\n            return x\n",
            ),
        ),
        case(
            "a method named eval",
            "class M:\n    def eval(self):\n        self.eval()\n\n\ndef f():\n{A}    one()\n    two()\n    three()\n{B}",
            SET,
            USE,
        ),
    ];
    for c in cases {
        c.assert_finds(&["x"]);
    }
}

#[test]
fn reports_each_lost_local_once() {
    case(
        "two locals, one used twice",
        F,
        ("    x = g()\n    y = g()\n", ""),
        ("    return 1\n", "    return x + x + y\n"),
    )
    .assert_finds(&["x", "y"]);
}

#[test]
fn quiet_when_the_name_may_be_bound() {
    let ret = |new| ("    return 1\n", new);
    let cases = [
        case(
            "module-level assignment",
            "x = 1\n\n\ndef f():\n{A}    one()\n    two()\n    three()\n{B}",
            SET,
            USE,
        ),
        case(
            "module-level import",
            "import x\n\n\ndef f():\n{A}    one()\n    two()\n    three()\n{B}",
            SET,
            USE,
        ),
        case(
            "module-level import in a try",
            "try:\n    import x\nexcept ImportError:\n    x = None\n\n\ndef f():\n{A}    one()\n    two()\n    three()\n{B}",
            SET,
            USE,
        ),
        case("builtin", F, ("    id = g()\n", ""), ret("    return id\n")),
        case(
            "comprehension variable",
            F,
            SET,
            ret("    return [x for x in xs if x]\n"),
        ),
        case(
            "nested comprehension",
            F,
            SET,
            ret("    return {k: x for k in ks for x in k}\n"),
        ),
        case("lambda parameter", F, SET, ret("    return lambda x: x\n")),
        case("attribute", F, SET, ret("    return o.x\n")),
        case("keyword argument", F, SET, ret("    return f(x=1)\n")),
        case(
            "another binding is left",
            "def f():\n    x = 0\n    zero()\n{A}    one()\n    two()\n    three()\n{B}",
            SET,
            USE,
        ),
        case(
            "the using side binds it",
            F,
            SET,
            ret("    x = 2\n    return x\n"),
        ),
        case(
            "case pattern",
            F,
            SET,
            ret("    match o:\n        case [_] as x:\n            return x\n"),
        ),
        case(
            "global",
            "def h():\n    global x\n    x = 1\n\n\ndef f():\n{A}    one()\n    two()\n    three()\n{B}",
            SET,
            USE,
        ),
        case(
            "nonlocal",
            "def h():\n    x = 0\n\n    def i():\n        nonlocal x\n        x = 1\n\n\ndef f():\n{A}    one()\n    two()\n    three()\n{B}",
            SET,
            USE,
        ),
        case(
            "exec",
            "def f():\n    exec(code)\n{A}    one()\n    two()\n    three()\n{B}",
            SET,
            USE,
        ),
        case(
            "locals()",
            "def f():\n    zero(locals())\n{A}    one()\n    two()\n    three()\n{B}",
            SET,
            USE,
        ),
        case(
            "star import",
            "from m import *\n\n\ndef f():\n{A}    one()\n    two()\n    three()\n{B}",
            SET,
            USE,
        ),
        case("annotation", F, SET, ret("    y: x = 1\n    return y\n")),
        case(
            "NameError is handled",
            F,
            SET,
            ret("    try:\n        return x\n    except NameError:\n        return 1\n"),
        ),
        case(
            "already unbound in base",
            "def f():\n    def a():\n{A}        one()\n        two()\n\n    three()\n    print(x)\n    four()\n{B}",
            ("        x = g()\n", ""),
            USE,
        ),
        case(
            "used in another function",
            "def f():\n{A}    one()\n    two()\n    three()\n\n\ndef h():\n{B}",
            SET,
            USE,
        ),
    ];
    for c in cases {
        c.assert_finds(&[]);
    }
}

#[test]
fn quiet_when_the_merged_text_does_not_parse() {
    let [base, removed, used] = case("", F, SET, USE).versions();
    let merged = "def f(:\n    one()\n    two()\n    three()\n    return x\n";
    assert!(parse_entities(Language::Python, merged).is_err());
    assert_eq!(broken(&base, &removed, &used, merged), []);
    assert_eq!(broken(&base, &used, &removed, merged), []);
}

/// The finding makes no conflict git doesn't have: `yonk check` reports it.
#[test]
fn merge_stays_as_clean_as_git() {
    let [base, removed, used] = case("", F, SET, USE).versions();
    for (ours, theirs) in [(&removed, &used), (&used, &removed)] {
        let git = git_merge("merge", &base, ours, theirs);
        let path = Path::new("x.py");
        let merged = merge_files(path, &base, ours, theirs, &MergeOptions::default()).unwrap();
        assert_eq!(merged, MergeOutcome::Clean(git));
    }
}
