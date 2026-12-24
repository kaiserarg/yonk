//! A Go local or label one side removes or renames while the other side adds a
//! use of it in the same function (bead yonk-pn5cy). Git merges these clean.
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check, check_merge, FileVersions, FindingKind, MergeSide};
use yonk_core::{merge_files, parse::parse_entities, Language, MergeOptions, MergeOutcome};

/// Git's line merge of the three texts, which must be clean.
fn git_merge(name: &str, base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("yonk-locals-go-{}-{id}", std::process::id()));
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
    check(Language::Go, base, ours, theirs, merged)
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
                let parsed = parse_entities(Language::Go, src);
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

/// The bead's first case: a renamed local.
const RENAMED: Case = case(
    "go local renamed",
    "package p\n\nfunc f() {\n{A}\ttwo()\n\tthree()\n{B}}\n",
    ("\tx := g()\n\tone(x)\n", "\ty := g()\n\tone(y)\n"),
    ("", "\tfour(x)\n"),
);

/// The bead's second case: a removed label.
const LABEL: Case = case(
    "go label removed",
    "package p\n\nfunc f() {\n{A}\tfor {\n\t\tone()\n\t\ttwo()\n\t\tthree()\n{B}\t}\n}\n",
    ("L:\n", ""),
    ("", "\t\tbreak L\n"),
);

const F: &str = "package p\n\nfunc f() {\n{A}\tone()\n\ttwo()\n\tthree()\n{B}}\n";
const SET: (&str, &str) = ("\tx := g()\n\tzero(x)\n", "\tzero(g())\n");
const USE: (&str, &str) = ("", "\tfour(x)\n");

#[test]
fn reports_the_beads_cases() {
    RENAMED.assert_finds(&["x"]);
    LABEL.assert_finds(&["L"]);
}

#[test]
fn reports_a_lost_local() {
    let cases = [
        case("var", F, ("\tvar x = g()\n\tzero(x)\n", "\tzero(g())\n"), USE),
        case(
            "second name of a var group",
            F,
            (
                "\tvar (\n\t\ta, x int\n\t)\n\tzero(a, x)\n",
                "\tvar (\n\t\ta int\n\t)\n\tzero(a)\n",
            ),
            USE,
        ),
        case("const", F, ("\tconst x = 1\n", ""), USE),
        case(
            "second name of a const",
            F,
            ("\tconst a, x = 1, 2\n", "\tconst a = 1\n"),
            USE,
        ),
        case(
            "range",
            "package p\n\nfunc f() {\n{A}\t\tone()\n\t\ttwo()\n\t\tthree()\n{B}\t}\n}\n",
            ("\tfor _, x := range g() {\n\t\tzero(x)\n", "\tfor range g() {\n"),
            ("", "\t\tfour(x)\n"),
        ),
        case(
            "for clause",
            "package p\n\nfunc f() {\n{A}\t\tone()\n\t\ttwo()\n\t\tthree()\n{B}\t}\n}\n",
            ("\tfor x := 0; x < 3; x++ {\n", "\tfor i := 0; i < 3; i++ {\n"),
            ("", "\t\tfour(x)\n"),
        ),
        case(
            "parameter",
            "package p\n\nfunc f({A}) {\n\tone()\n\ttwo()\n\tthree()\n{B}}\n",
            ("a, x int", "a int"),
            USE,
        ),
        case(
            "variadic parameter",
            "package p\n\nfunc f({A}) {\n\tone()\n\ttwo()\n\tthree()\n{B}}\n",
            ("x ...int", "y ...int"),
            USE,
        ),
        case(
            "named result",
            "package p\n\nfunc f() {A} {\n\tone()\n\ttwo()\n\tthree()\n{B}\treturn nil\n}\n",
            ("(x error)", "error"),
            USE,
        ),
        case(
            "receiver",
            "package p\n\ntype T int\n\nfunc ({A} *T) f() {\n\tone()\n\ttwo()\n\tthree()\n{B}}\n",
            ("x", "t"),
            ("", "\tx.four()\n"),
        ),
        case(
            "type parameter",
            "package p\n\nfunc f[{A} any]() {\n\tone()\n\ttwo()\n\tthree()\n{B}}\n",
            ("x", "y"),
            ("", "\tfour(x(1))\n"),
        ),
        case(
            "type switch symbol",
            "package p\n\nfunc f(v any) {\n{A}\tcase int:\n\t\tone()\n\t\ttwo()\n\t\tthree()\n{B}\t}\n}\n",
            ("\tswitch x := v.(type) {\n", "\tswitch v.(type) {\n"),
            ("", "\t\tfour(x)\n"),
        ),
        case(
            "if initializer, used in the else",
            "package p\n\nfunc f() {\n{A}\t\tone()\n\t\ttwo()\n\t} else {\n\t\tthree()\n{B}\t}\n}\n",
            ("\tif x := g(); x {\n", "\tif g() {\n"),
            ("", "\t\tfour(x)\n"),
        ),
        case(
            "select case",
            "package p\n\nfunc f() {\n\tselect {\n{A}\t\tone()\n\t\ttwo()\n\t\tthree()\n{B}\t}\n}\n",
            ("\tcase x := <-c:\n", "\tcase <-c:\n"),
            ("", "\t\tfour(x)\n"),
        ),
        case(
            "read in a function literal",
            F,
            SET,
            ("", "\tdefer func() { four(x) }()\n"),
        ),
        case(
            "bound in a function literal",
            "package p\n\nfunc f() {\n\tgo func() {\n{A}\t\tone()\n\t\ttwo()\n\t\tthree()\n{B}\t}()\n}\n",
            ("\t\tx := g()\n", ""),
            ("", "\t\tfour(x)\n"),
        ),
        case("assignment", F, SET, ("", "\tx = 1\n")),
        case("range with =", F, SET, ("", "\tfor x = range xs {\n\t}\n")),
        case("shadowed by itself", F, SET, ("", "\tx := x\n\tfour(x)\n")),
        case(
            "type switch on itself",
            F,
            SET,
            ("", "\tswitch x := x.(type) {\n\tcase int:\n\t\tfour(x)\n\t}\n"),
        ),
        case("field of it", F, SET, ("", "\tfour(x.y)\n")),
        case("literal value", F, SET, ("", "\tfour(T{x: x})\n")),
        case(
            "bound only in an inner block",
            F,
            SET,
            ("", "\t{\n\t\tx := 1\n\t\tfour(x)\n\t}\n\tfour(x)\n"),
        ),
        case(
            "bound only later",
            "package p\n\nfunc f() {\n{A}\tone()\n\ttwo()\n\tthree()\n{B}\tsix()\n\tx, b := h()\n\tfive(x, b)\n}\n",
            ("\tx, a := g()\n\tzero(x, a)\n", "\tzero(g())\n"),
            USE,
        ),
    ];
    for c in cases {
        c.assert_finds(&["x"]);
    }
}

#[test]
fn reports_a_lost_label() {
    const LOOP: &str =
        "package p\n\nfunc f() {\n{A}\tfor {\n\t\tone()\n\t\ttwo()\n\t\tthree()\n{B}\t}\n}\n";
    for new in ["\t\tcontinue L\n", "\t\tgoto L\n"] {
        case(new, LOOP, ("L:\n", ""), ("", new)).assert_finds(&["L"]);
        case(new, LOOP, ("L:\n", "M:\n"), ("", new)).assert_finds(&["L"]);
    }
    // A package-level name is no label.
    case(
        "variable of that name",
        "package p\n\nvar L int\n\nfunc f() {\n{A}\tfor {\n\t\tone()\n\t\ttwo()\n\t\tthree()\n{B}\t}\n}\n",
        ("L:\n", ""),
        ("", "\t\tbreak L\n"),
    )
    .assert_finds(&["L"]);
}

#[test]
fn reports_each_lost_local_once() {
    case(
        "two locals, one used twice",
        F,
        ("\tx, y := g()\n\tzero(x, y)\n", "\tzero(g())\n"),
        ("", "\tfour(x, x, y)\n"),
    )
    .assert_finds(&["x", "y"]);
}

#[test]
fn quiet_when_the_name_may_be_bound() {
    let cases = [
        case(
            "package-level var",
            "package p\n\nvar x = 1\n\nfunc f() {\n{A}\tone()\n\ttwo()\n\tthree()\n{B}}\n",
            SET,
            USE,
        ),
        case(
            "second name of a package-level var",
            "package p\n\nvar a, x = 1, 2\n\nfunc f() {\n{A}\tone()\n\ttwo()\n\tthree()\n{B}}\n",
            SET,
            USE,
        ),
        case(
            "package-level var group",
            "package p\n\nvar (\n\ta = 1\n\tx = 2\n)\n\nfunc f() {\n{A}\tone()\n\ttwo()\n\tthree()\n{B}}\n",
            SET,
            USE,
        ),
        case(
            "package-level func",
            "package p\n\nfunc x() {}\n\nfunc f() {\n{A}\tone()\n\ttwo()\n\tthree()\n{B}}\n",
            SET,
            USE,
        ),
        case(
            "import",
            "package p\n\nimport \"a/x\"\n\nfunc f() {\n{A}\tone()\n\ttwo()\n\tthree()\n{B}}\n",
            SET,
            ("", "\tfour(x.Y)\n"),
        ),
        case(
            "dot import",
            "package p\n\nimport . \"a/b\"\n\nfunc f() {\n{A}\tone()\n\ttwo()\n\tthree()\n{B}}\n",
            SET,
            USE,
        ),
        case(
            "predeclared",
            F,
            ("\tmax := g()\n\tzero(max)\n", "\tzero(g())\n"),
            ("", "\tfour(max(1, 2))\n"),
        ),
        case("field", F, SET, ("", "\tfour(t.x)\n")),
        case("literal key", F, SET, ("", "\tfour(T{x: 1})\n")),
        case(
            "outer block binds it",
            "package p\n\nfunc f() {\n\tx := 0\n\tzero(x)\n\t{\n{A}\t\tone()\n\t\ttwo()\n\t\tthree()\n{B}\t}\n}\n",
            ("\t\tx := g()\n\t\tzero(x)\n", "\t\tzero(g())\n"),
            ("", "\t\tfour(x)\n"),
        ),
        case(
            "the using side binds it",
            F,
            SET,
            ("", "\tx := 2\n\tfour(x)\n"),
        ),
        case(
            "function literal parameter",
            F,
            SET,
            ("", "\tfour(func(x int) int { return x })\n"),
        ),
        case(
            "function type parameter",
            F,
            SET,
            ("", "\tvar h func(x int)\n\tfour(h)\n"),
        ),
        case(
            "type parameter of a generic receiver",
            "package p\n\ntype L[x any] struct{}\n\nfunc (l L[x]) f() {\n{A}\tone()\n\ttwo()\n\tthree()\n{B}}\n",
            SET,
            ("", "\tfour(x(1))\n"),
        ),
        case(
            "already unbound in base",
            "package p\n\nfunc f() {\n\t{\n{A}\t\tone()\n\t}\n\ttwo()\n\tzero(x)\n\tthree()\n{B}}\n",
            ("\t\tx := g()\n\t\tzero(x)\n", "\t\tzero(g())\n"),
            USE,
        ),
        case(
            "unbound in another function",
            "package p\n\nfunc h() {\n\tzero(x)\n}\n\nfunc f() {\n{A}\tone()\n\ttwo()\n\tthree()\n{B}}\n",
            SET,
            USE,
        ),
        case(
            "unbound in a package-level value",
            "package p\n\nvar a = x\n\nfunc f() {\n{A}\tone()\n\ttwo()\n\tthree()\n{B}}\n",
            SET,
            USE,
        ),
        case(
            "used in another function",
            "package p\n\nfunc f() {\n{A}\tone()\n\ttwo()\n\tthree()\n}\n\nfunc h() {\n{B}}\n",
            SET,
            USE,
        ),
        case(
            "label of the using side",
            "package p\n\nfunc f() {\n{A}\tfor {\n\t\tone()\n\t}\n\ttwo()\n\tthree()\n{B}}\n",
            ("L:\n", ""),
            ("", "\tgo func() {\n\tL:\n\t\tfor {\n\t\t\tbreak L\n\t\t}\n\t}()\n"),
        ),
    ];
    for c in cases {
        c.assert_finds(&[]);
    }
}

/// A package-level name of another file of the merge, in any version, binds
/// the use; without that file the use is broken.
#[test]
fn quiet_when_another_file_of_the_merge_declares_it() {
    let [base, removed, used] = RENAMED.versions();
    let with = "package p\n\nvar a, x = 1, 2\n";
    let without = "package p\n\nvar a = 1\n";
    for (ours, theirs) in [(&removed, &used), (&used, &removed)] {
        let merged = git_merge("other file", &base, ours, theirs);
        let findings = |other: [&str; 4]| {
            let [b, o, t, m] = other;
            check_merge(&[
                FileVersions {
                    path: "p/x.go",
                    base: &base,
                    ours,
                    theirs,
                    merged: &merged,
                },
                FileVersions {
                    path: "p/y.go",
                    base: b,
                    ours: o,
                    theirs: t,
                    merged: m,
                },
            ])
            .into_iter()
            .filter(|f| f.kind == FindingKind::BrokenReference)
            .map(|f| (f.path, f.symbol))
            .collect::<Vec<_>>()
        };
        assert_eq!(findings([with; 4]), []);
        assert_eq!(findings([without, with, without, with]), []);
        assert_eq!(
            findings([without; 4]),
            [(Some("p/x.go".to_string()), "x".to_string())]
        );
    }
}

#[test]
fn quiet_when_the_merged_text_does_not_parse() {
    let [base, removed, used] = RENAMED.versions();
    let merged = "package p\n\nfunc f( {\n\ty := g()\n\tone(y)\n\ttwo()\n\tthree()\n\tfour(x)\n}\n";
    assert!(parse_entities(Language::Go, merged).is_err());
    assert_eq!(broken(&base, &removed, &used, merged), []);
    assert_eq!(broken(&base, &used, &removed, merged), []);
}

/// The finding makes no conflict git doesn't have: `yonk check` reports it.
#[test]
fn merge_stays_as_clean_as_git() {
    for c in [RENAMED, LABEL] {
        let [base, removed, used] = c.versions();
        for (ours, theirs) in [(&removed, &used), (&used, &removed)] {
            let git = git_merge(c.name, &base, ours, theirs);
            let path = Path::new("x.go");
            let merged = merge_files(path, &base, ours, theirs, &MergeOptions::default()).unwrap();
            assert_eq!(merged, MergeOutcome::Clean(git), "{}", c.name);
        }
    }
}
