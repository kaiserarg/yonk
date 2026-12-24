//! A Go map key, struct field or import name both sides add on different
//! lines: git merges it clean and the result doesn't compile (bead
//! yonk-1wc7u). The same for a `:=` that declares nothing new after the merge
//! (bead yonk-z9wn5.14). Every case runs in both side orders.
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// `text` has `{1}` and `{2}`, each alone on a line. Ours puts `ours` in the
/// place of `{1}` and theirs puts `theirs` in the place of `{2}`; a mark not
/// replaced goes away with its line.
struct Case {
    name: &'static str,
    text: &'static str,
    ours: &'static str,
    theirs: &'static str,
}

const MAP: Case = Case {
    name: "map key",
    text: "package p\n\nvar K = map[string]int{\n\t\"a\": 1,\n{1}\n\t\"b\": 2,\n\t\"c\": 3,\n{2}\n\t\"d\": 4,\n}\n",
    ours: "\t\"z\": 8,",
    theirs: "\t\"z\": 9,",
};

const STRUCT: Case = Case {
    name: "struct field",
    text: "package p\n\ntype K struct {\n\tA int\n{1}\n\tB int\n\tC int\n{2}\n\tD int\n}\n",
    ours: "\tZ int",
    theirs: "\tZ string",
};

const IMPORT: Case = Case {
    name: "import",
    text: "package p\n\nimport (\n\t\"a\"\n{1}\n\t\"b\"\n\t\"c\"\n{2}\n\t\"d\"\n)\n",
    ours: "\tz \"y1\"",
    theirs: "\tz \"y2\"",
};

/// The shape of temporal's break: each change added its own `err :=` to one
/// test function.
const SHORT: Case = Case {
    name: "short var",
    text: "package p\n\nfunc TestK(t *testing.T) {\n\ta()\n{1}\n\tb()\n\tc()\n{2}\n\td()\n}\n",
    ours: "\terr := f()\n\tcheck(err)",
    theirs: "\terr := g()\n\tcheck(err)",
};

fn fill(text: &str, one: &str, two: &str) -> String {
    let line = |s: &str| match s {
        "" => String::new(),
        s => format!("{s}\n"),
    };
    text.replace("{1}\n", &line(one))
        .replace("{2}\n", &line(two))
}

/// `[base, ours, theirs, merged]`, merged as git does it, in both side orders.
fn versions(case: &Case) -> [[String; 4]; 2] {
    let base = fill(case.text, "", "");
    let ours = fill(case.text, case.ours, "");
    let theirs = fill(case.text, "", case.theirs);
    merged_both_ways(case.name, &base, &ours, &theirs)
}

fn merged_both_ways(name: &str, base: &str, ours: &str, theirs: &str) -> [[String; 4]; 2] {
    [(ours, theirs), (theirs, ours)].map(|(o, t)| {
        let merged = merge_lines(base, o, t, &Labels::default());
        assert!(merged.is_clean(), "{name}: {}", merged.text);
        let all = [base.into(), o.into(), t.into(), merged.text];
        for text in &all {
            let parsed = parse_entities(Language::Go, text);
            assert!(parsed.is_ok(), "{name}: {parsed:?}\n{text}");
        }
        all
    })
}

fn duplicates(found: Vec<Finding>) -> Vec<Finding> {
    found
        .into_iter()
        .filter(|f| f.kind == FindingKind::DuplicateDefinition)
        .collect()
}

fn assert_symbols(case: &Case, want: &[&str]) {
    assert_found(case.name, versions(case), want);
}

fn assert_found(name: &str, orders: [[String; 4]; 2], want: &[&str]) {
    for [base, ours, theirs, merged] in orders {
        let found = duplicates(check(Language::Go, &base, &ours, &theirs, &merged));
        let got: Vec<&str> = found.iter().map(|f| f.symbol.as_str()).collect();
        assert_eq!(got, want, "{name}: {found:?}\n{merged}");
    }
}

#[test]
fn a_name_both_sides_add_is_reported_once() {
    let cases = [
        (MAP, "\"z\""),
        (STRUCT, "Z"),
        (IMPORT, "z"),
        (
            Case {
                name: "named map type, rune keys",
                text: "package p\n\ntype M map[rune]int\n\nvar K = M{\n\t'a': 1,\n{1}\n\t'b': 2,\n\t'c': 3,\n{2}\n\t'd': 4,\n}\n",
                ours: "\t'z': 8,",
                theirs: "\t'z': 9,",
            },
            "'z'",
        ),
        (
            Case {
                name: "inner map without a type",
                text: "package p\n\nvar K = map[string]map[int]int{\n\t\"m\": {\n\t\t1: 1,\n{1}\n\t\t2: 2,\n\t\t3: 3,\n{2}\n\t\t4: 4,\n\t},\n}\n",
                ours: "\t\t7: 8,",
                theirs: "\t\t7: 9,",
            },
            "7",
        ),
        (
            Case {
                name: "map in a slice",
                text: "package p\n\nvar K = []map[string]int{{\n\t\"a\": 1,\n{1}\n\t\"b\": 2,\n\t\"c\": 3,\n{2}\n\t\"d\": 4,\n}}\n",
                ..MAP
            },
            "\"z\"",
        ),
        (
            Case {
                name: "embedded field and named field",
                ours: "\t*pkg.Z",
                ..STRUCT
            },
            "Z",
        ),
        (
            Case {
                name: "two names in one field declaration",
                ours: "\tY, Z int",
                ..STRUCT
            },
            "Z",
        ),
        (
            Case {
                name: "two import blocks",
                text: "package p\n\nimport (\n\t\"a\"\n{1}\n\t\"b\"\n)\n\nimport (\n\t\"c\"\n{2}\n\t\"d\"\n)\n",
                ..IMPORT
            },
            "z",
        ),
        (SHORT, "err"),
        (
            Case {
                name: "blank and err",
                ours: "\t_, err := f()",
                theirs: "\t_, err := g()",
                ..SHORT
            },
            "err",
        ),
        (
            Case {
                name: "two names, then one of them",
                ours: "\tx, err := f()",
                ..SHORT
            },
            "err",
        ),
        (
            Case {
                name: "var, then short var",
                ours: "\tvar err error",
                ..SHORT
            },
            "err",
        ),
        (
            Case {
                name: "var group, then short var",
                ours: "\tvar (\n\t\tx   int\n\t\ty, err = f()\n\t)",
                ..SHORT
            },
            "err",
        ),
        (
            Case {
                name: "const, then short var",
                ours: "\tconst err = 1",
                ..SHORT
            },
            "err",
        ),
        (
            Case {
                name: "under a label",
                theirs: "L:\n\terr := g()\n\tgoto L",
                ..SHORT
            },
            "err",
        ),
        (
            Case {
                name: "under two labels and a comment",
                theirs: "L:\nM: // why\n\terr := g()\n\tgoto L",
                ..SHORT
            },
            "err",
        ),
        (
            Case {
                name: "one closure",
                text: "package p\n\nfunc k() {\n\tt.Run(\"x\", func(t *testing.T) {\n\t\ta()\n{1}\n\t\tb()\n\t\tc()\n{2}\n\t\td()\n\t})\n}\n",
                ..SHORT
            },
            "err",
        ),
        (
            Case {
                name: "one case body",
                text: "package p\n\nfunc k() {\n\tswitch v {\n\tcase 1:\n\t\ta()\n{1}\n\t\tb()\n\t\tc()\n{2}\n\t\td()\n\t}\n}\n",
                ..SHORT
            },
            "err",
        ),
    ];
    for (case, symbol) in &cases {
        assert_symbols(case, &[symbol]);
    }
}

#[test]
fn check_merge_names_the_file() {
    for [base, ours, theirs, merged] in versions(&MAP) {
        let found = duplicates(check_merge(&[FileVersions {
            path: "x.go",
            base: &base,
            ours: &ours,
            theirs: &theirs,
            merged: &merged,
        }]));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].path.as_deref(), Some("x.go"));
        assert_eq!(
            found[0].message,
            "the merged file has the map key `\"z\"` 2 times in one literal, which doesn't compile"
        );
    }
}

#[test]
fn check_merge_names_the_line_of_the_second_short_var() {
    for [base, ours, theirs, merged] in versions(&SHORT) {
        let found = duplicates(check_merge(&[FileVersions {
            path: "x_test.go",
            base: &base,
            ours: &ours,
            theirs: &theirs,
            merged: &merged,
        }]));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].path.as_deref(), Some("x_test.go"));
        assert_eq!(found[0].side, None);
        assert_eq!(
            found[0].message,
            "line 9 of the merged file declares `err` with `:=`, but nothing on its left is new in that scope, which doesn't compile"
        );
    }
}

/// One side changes the line `before` to `after`; the other adds
/// `err := g()` to the body, further down.
#[test]
fn a_short_var_can_repeat_a_parameter_of_its_own_function_only() {
    let cases: &[(&str, &str, &str, &[&str])] = &[
        ("parameter", "func k() {", "func k(err error) {", &["err"]),
        (
            "second name",
            "func k() {",
            "func k(x, err error) {",
            &["err"],
        ),
        ("variadic", "func k() {", "func k(err ...error) {", &["err"]),
        (
            "named result",
            "func k() {",
            "func k() (err error) {",
            &["err"],
        ),
        (
            "receiver",
            "func (t T) k() {",
            "func (err T) k() {",
            &["err"],
        ),
        (
            "closure",
            "var k = func() {",
            "var k = func(err error) {",
            &["err"],
        ),
        ("blank parameter", "func k() {", "func k(_ error) {", &[]),
        ("unnamed result", "func k() {", "func k() err {", &[]),
        ("parameter type", "func k() {", "func k(x err) {", &[]),
        (
            "function type",
            "func k() {",
            "func k(x func(err error)) {",
            &[],
        ),
        // Go rejects this one too; the check leaves type parameters out.
        ("type parameter", "func k() {", "func k[err any]() {", &[]),
    ];
    for &(name, before, after, want) in cases {
        let text =
            |head: &str, add: &str| format!("package p\n\n{head}\n\ta()\n\tb()\n{add}\tc()\n}}\n");
        let base = text(before, "");
        let ours = text(after, "");
        let theirs = text(before, "\terr := g()\n\tcheck(err)\n");
        assert_found(name, merged_both_ways(name, &base, &ours, &theirs), want);
    }
}

/// These names are declared outside the block that has the `:=`. Go does reject
/// the type switch alias, but the check only looks at the block itself.
#[test]
fn a_name_from_outside_the_block_is_not_reported() {
    let cases = [
        (
            "outer parameter, closure",
            ["func k() {", "\trun(func() {", "\t})"],
            "func k(err error) {",
        ),
        (
            "outer parameter, if",
            ["func k() {", "\tif c {", "\t}"],
            "func k(err error) {",
        ),
        (
            "type switch alias",
            ["func k() {\n\tswitch v.(type) {", "\tcase int:", "\t}"],
            "func k() {\n\tswitch err := v.(type) {",
        ),
        (
            "for header",
            ["func k() {\n\tfor range v {", "\t\tz()", "\t}"],
            "func k() {\n\tfor err := range v {",
        ),
    ];
    for (name, [before, open, close], after) in cases {
        let text = |head: &str, add: &str| {
            format!("package p\n\n{head}\n{open}\n\t\ta()\n\t\tb()\n{add}\t\tc()\n{close}\n}}\n")
        };
        let base = text(before, "");
        let ours = text(after, "");
        let theirs = text(before, "\t\terr := g()\n\t\tcheck(err)\n");
        assert_found(name, merged_both_ways(name, &base, &ours, &theirs), &[]);
    }
}

#[test]
fn correct_merges_are_not_reported() {
    let cases = [
        Case {
            name: "two literals",
            text: "package p\n\nvar K = map[string]int{\n\t\"a\": 1,\n{1}\n\t\"b\": 2,\n}\n\nvar L = map[string]int{\n\t\"c\": 3,\n{2}\n\t\"d\": 4,\n}\n",
            ..MAP
        },
        Case {
            name: "outer and inner map",
            text: "package p\n\nvar K = map[string]any{\n\t\"a\": 1,\n{1}\n\t\"b\": 2,\n\t\"m\": map[string]int{\n\t\t\"c\": 3,\n{2}\n\t\t\"d\": 4,\n\t},\n}\n",
            ..MAP
        },
        Case {
            name: "two inner maps without a type",
            text: "package p\n\nvar K = map[string]map[string]int{\n\t\"m\": {\n\t\t\"a\": 1,\n{1}\n\t\t\"b\": 2,\n\t},\n\t\"n\": {\n\t\t\"c\": 3,\n{2}\n\t\t\"d\": 4,\n\t},\n}\n",
            ..MAP
        },
        Case {
            name: "slice with equal values",
            text: "package p\n\nvar K = []string{\n\t\"a\",\n{1}\n\t\"b\",\n\t\"c\",\n{2}\n\t\"d\",\n}\n",
            ours: "\t\"z\",",
            theirs: "\t\"z\",",
        },
        Case {
            name: "equal values under different keys",
            theirs: "\t\"y\": 8,",
            ..MAP
        },
        Case {
            name: "keys that are names",
            ours: "\tz: 8,",
            theirs: "\tz: 9,",
            ..MAP
        },
        Case {
            name: "two structs",
            text: "package p\n\ntype K struct {\n\tA int\n{1}\n\tB int\n}\n\ntype L struct {\n\tC int\n{2}\n\tD int\n}\n",
            ..STRUCT
        },
        Case {
            name: "blank fields",
            ours: "\t_ int",
            theirs: "\t_ string",
            ..STRUCT
        },
        Case {
            name: "blank imports",
            ours: "\t_ \"y1\"",
            theirs: "\t_ \"y2\"",
            ..IMPORT
        },
        Case {
            name: "dot imports",
            ours: "\t. \"y1\"",
            theirs: "\t. \"y2\"",
            ..IMPORT
        },
        Case {
            name: "different aliases",
            theirs: "\ty \"y2\"",
            ..IMPORT
        },
        Case {
            name: "a new name in the second",
            theirs: "\tx, err := g()",
            ..SHORT
        },
        Case {
            name: "a new name in each",
            ours: "\tx, err := f()",
            theirs: "\ty, err := g()",
            ..SHORT
        },
        Case {
            name: "inside an if",
            text: "package p\n\nfunc k() {\n\ta()\n{1}\n\tb()\n\tif c {\n\t\tc()\n{2}\n\t\td()\n\t}\n}\n",
            ..SHORT
        },
        Case {
            name: "inside an else",
            text: "package p\n\nfunc k() {\n\tif c {\n\t\ta()\n{1}\n\t\tb()\n\t} else {\n\t\tc()\n{2}\n\t\td()\n\t}\n}\n",
            ..SHORT
        },
        Case {
            name: "inside a bare block",
            text: "package p\n\nfunc k() {\n\ta()\n{1}\n\tb()\n\t{\n\t\tc()\n{2}\n\t\td()\n\t}\n}\n",
            ..SHORT
        },
        Case {
            name: "inside a for",
            text: "package p\n\nfunc k() {\n\ta()\n{1}\n\tb()\n\tfor {\n\t\tc()\n{2}\n\t\td()\n\t}\n}\n",
            ..SHORT
        },
        Case {
            name: "inside a closure",
            text: "package p\n\nfunc k() {\n\ta()\n{1}\n\tb()\n\trun(func() {\n\t\tc()\n{2}\n\t\td()\n\t})\n}\n",
            ..SHORT
        },
        Case {
            name: "if header",
            theirs: "\tif err := g(); err != nil {\n\t\tcheck(err)\n\t}",
            ..SHORT
        },
        Case {
            name: "two if headers",
            ours: "\tif err := f(); err != nil {\n\t\tcheck(err)\n\t}",
            theirs: "\tif err := g(); err != nil {\n\t\tcheck(err)\n\t}",
            ..SHORT
        },
        Case {
            name: "two case bodies",
            text: "package p\n\nfunc k() {\n\tswitch v {\n\tcase 1:\n\t\ta()\n{1}\n\t\tb()\n\tcase 2:\n\t\tc()\n{2}\n\t\td()\n\t}\n}\n",
            ..SHORT
        },
        Case {
            name: "two select cases",
            text: "package p\n\nfunc k() {\n\tselect {\n\tcase <-p:\n\t\ta()\n{1}\n\t\tb()\n\tcase <-q:\n\t\tc()\n{2}\n\t\td()\n\t}\n}\n",
            ..SHORT
        },
        Case {
            name: "two functions",
            text: "package p\n\nfunc k() {\n\ta()\n{1}\n\tb()\n}\n\nfunc l() {\n\tc()\n{2}\n\td()\n}\n",
            ..SHORT
        },
        Case {
            name: "plain assignment",
            theirs: "\terr = g()",
            ..SHORT
        },
        Case {
            name: "blank and different names",
            ours: "\t_, a := f()",
            theirs: "\t_, b := g()",
            ..SHORT
        },
        Case {
            name: "only blanks",
            ours: "\t_ := f()",
            theirs: "\t_ := g()",
            ..SHORT
        },
    ];
    for case in &cases {
        assert_symbols(case, &[]);
    }
}

#[test]
fn a_duplicate_the_merge_did_not_cause_is_not_reported() {
    let cases = [
        Case {
            name: "key repeated in base",
            text: "package p\n\nvar K = map[string]int{\n\t\"z\": 1,\n{1}\n\t\"b\": 2,\n\t\"z\": 3,\n{2}\n\t\"d\": 4,\n}\n",
            ours: "\t\"x\": 8,",
            theirs: "\t\"y\": 9,",
        },
        Case {
            name: "field repeated in base",
            text: "package p\n\ntype K struct {\n\tZ int\n{1}\n\tB int\n\tZ int\n{2}\n\tD int\n}\n",
            ours: "\tX int",
            theirs: "\tY int",
        },
        Case {
            name: "import repeated in base",
            text: "package p\n\nimport (\n\tz \"a\"\n{1}\n\t\"b\"\n\tz \"c\"\n{2}\n\t\"d\"\n)\n",
            ours: "\tx \"y1\"",
            theirs: "\ty \"y2\"",
        },
        Case {
            name: "key repeated by one side",
            ours: "\t\"z\": 8,\n\t\"z\": 9,",
            theirs: "\t\"y\": 9,",
            ..MAP
        },
        Case {
            name: "short var repeated in base",
            text: "package p\n\nfunc k() {\n\terr := f()\n{1}\n\tb()\n\terr := g()\n{2}\n\td()\n}\n",
            ours: "\tx()",
            theirs: "\ty()",
        },
        Case {
            name: "short var repeated by one side",
            ours: "\terr := f()\n\terr := g()",
            theirs: "\ty()",
            ..SHORT
        },
    ];
    for case in &cases {
        assert_symbols(case, &[]);
    }
}

#[test]
fn a_merged_text_that_does_not_parse_is_not_reported() {
    for case in [MAP, STRUCT, IMPORT, SHORT] {
        for [base, ours, theirs, merged] in versions(&case) {
            let broken = format!("{merged}\nfunc (((\n");
            assert!(parse_entities(Language::Go, &broken).is_err());
            let found = duplicates(check(Language::Go, &base, &ours, &theirs, &broken));
            assert!(found.is_empty(), "{}: {found:?}", case.name);
        }
    }
}
