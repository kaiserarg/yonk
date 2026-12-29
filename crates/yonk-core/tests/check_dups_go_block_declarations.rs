//! A `var`, `const` or `type` both sides add to one block of a Go function:
//! git merges it clean and the result doesn't compile (bead yonk-1lp83.170).
//! Every case runs in both side orders.
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// A function whose body has the marks `{1}` and `{2}`.
const FLAT: &str = "package p\n\nfunc k() {\n\ta()\n{1}\n\tb()\n\tc()\n{2}\n\td()\n}\n";

/// `text` has `{1}` and `{2}`, each alone on a line. Ours puts `ours` in the
/// place of `{1}` and theirs puts `theirs` in the place of `{2}`; a mark not
/// replaced goes away with its line.
struct Case {
    name: &'static str,
    text: &'static str,
    ours: &'static str,
    theirs: &'static str,
}

/// A case in the function [`FLAT`].
const fn flat(name: &'static str, ours: &'static str, theirs: &'static str) -> Case {
    Case {
        name,
        text: FLAT,
        ours,
        theirs,
    }
}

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

fn assert_found(name: &str, orders: [[String; 4]; 2], want: &[&str]) {
    for [base, ours, theirs, merged] in orders {
        let found = duplicates(check(Language::Go, &base, &ours, &theirs, &merged));
        let got: Vec<&str> = found.iter().map(|f| f.symbol.as_str()).collect();
        assert_eq!(got, want, "{name}: {found:?}\n{merged}");
    }
}

#[test]
fn the_message_names_both_declarations() {
    let base = "package m\n\nfunc F() int {\n\ta := 1\n\tb := 2\n\tc := 3\n\td := 4\n\treturn a + b + c + d\n}\n";
    let cases = [
        (
            "var",
            "package m\n\nfunc F() int {\n\ta := 1\n\tvar h int\n\tb := 2 + h\n\tc := 3\n\td := 4\n\treturn a + b + c + d\n}\n",
            "package m\n\nfunc F() int {\n\ta := 1\n\tb := 2\n\tc := 3\n\tvar h int\n\td := 4 + h\n\treturn a + b + c + d\n}\n",
        ),
        (
            "const",
            "package m\n\nfunc F() int {\n\ta := 1\n\tconst h = 1\n\tb := 2 + h\n\tc := 3\n\td := 4\n\treturn a + b + c + d\n}\n",
            "package m\n\nfunc F() int {\n\ta := 1\n\tb := 2\n\tc := 3\n\tconst h = 2\n\td := 4 + h\n\treturn a + b + c + d\n}\n",
        ),
        (
            "type",
            "package m\n\nfunc F() int {\n\ta := 1\n\ttype h int\n\tb := int(h(2))\n\tc := 3\n\td := 4\n\treturn a + b + c + d\n}\n",
            "package m\n\nfunc F() int {\n\ta := 1\n\tb := 2\n\tc := 3\n\ttype h int64\n\td := int(h(4))\n\treturn a + b + c + d\n}\n",
        ),
    ];
    let module = "module m\n\ngo 1.21\n";
    for (word, ours, theirs) in cases {
        for [base, ours, theirs, merged] in merged_both_ways(word, base, ours, theirs) {
            let found: Vec<Finding> = check_merge(&[
                FileVersions {
                    path: "go.mod",
                    base: module,
                    ours: module,
                    theirs: module,
                    merged: module,
                },
                FileVersions {
                    path: "f.go",
                    base: &base,
                    ours: &ours,
                    theirs: &theirs,
                    merged: &merged,
                },
            ])
            .into_iter()
            .filter(|f| f.kind != FindingKind::BothEdited)
            .collect();
            assert_eq!(found.len(), 1, "{word}: {found:?}");
            assert_eq!(found[0].kind, FindingKind::DuplicateDefinition);
            assert_eq!(found[0].path.as_deref(), Some("f.go"));
            assert_eq!(found[0].symbol, "h");
            assert_eq!(found[0].side, None);
            assert_eq!(
                found[0].message,
                format!("line 8 of the merged file declares `h` with `{word}`, but line 5 already declares it in that scope, which doesn't compile")
            );
        }
    }
}

#[test]
fn a_name_both_sides_declare_in_one_block_is_reported_once() {
    let cases = [
        flat("var group", "\tvar (\n\t\tx int\n\t\th int\n\t)", "\tvar h int"),
        flat("one var group each", "\tvar (\n\t\th int\n\t)", "\tvar (\n\t\th = 1\n\t)"),
        flat("const group", "\tconst (\n\t\tx = iota\n\t\th\n\t)", "\tconst h = 1"),
        flat("type group", "\ttype (\n\t\tx int\n\t\th int\n\t)", "\ttype h int"),
        flat("type alias", "\ttype h = int", "\ttype h int"),
        flat("two names in one var", "\tvar a, h int", "\tvar h int"),
        flat("two names in one const", "\tconst a, h = 1, 2", "\tconst h = 1"),
        flat("var and const", "\tvar h int", "\tconst h = 1"),
        flat("const and var", "\tconst h = 1", "\tvar h int"),
        flat("var and type", "\tvar h int", "\ttype h int"),
        flat("type and var", "\ttype h int", "\tvar h int"),
        flat("const and type", "\tconst h = 1", "\ttype h int"),
        flat("type and const", "\ttype h int", "\tconst h = 1"),
        flat("short var, then var", "\th := f()", "\tvar h int"),
        flat("short var, then const", "\th := f()", "\tconst h = 1"),
        flat("short var, then type", "\th := f()", "\ttype h int"),
        flat("second name of a short var, then var", "\tx, h := f()", "\tvar h int"),
        flat("var, then short var", "\tvar h int", "\th := f()"),
        flat("const, then short var", "\tconst h = 1", "\th := f()"),
        flat("type, then short var", "\ttype h int", "\th := f()"),
        flat("under a label", "\tvar h int", "L:\n\tvar h int\n\tgoto L"),
        Case {
            text: "package p\n\nfunc k() {\n\trun(func() {\n\t\ta()\n{1}\n\t\tb()\n\t\tc()\n{2}\n\t\td()\n\t})\n}\n",
            ..flat("one closure", "\t\tvar h int", "\t\tvar h int")
        },
        Case {
            text: "package p\n\nfunc k() {\n\tswitch v {\n\tcase 1:\n\t\ta()\n{1}\n\t\tb()\n\t\tc()\n{2}\n\t\td()\n\t}\n}\n",
            ..flat("one case body", "\t\tconst h = 1", "\t\tconst h = 1")
        },
        Case {
            text: "package p\n\nfunc k(\n\ta int,\n{1}\n\tb int,\n) {\n\tc()\n{2}\n\td()\n}\n",
            ..flat("parameter and var", "\th int,", "\tvar h int")
        },
    ];
    for case in &cases {
        assert_found(case.name, versions(case), &["h"]);
    }
}

#[test]
fn correct_merges_are_not_reported() {
    let cases = [
        flat("blank var", "\tvar _ = f()", "\tvar _ = g()"),
        flat("blank const", "\tconst _ = 1", "\tconst _ = 2"),
        flat("blank type", "\ttype _ int", "\ttype _ string"),
        flat("different names", "\tvar h int", "\tvar i int"),
        flat("var, then a short var with a new name", "\tvar h int", "\tx, h := f()"),
        flat("inner block", "\tvar h int", "\t{\n\t\tvar h int\n\t\tz(h)\n\t}"),
        flat("if body", "\tconst h = 1", "\tif c {\n\t\tconst h = 1\n\t\tz(h)\n\t}"),
        flat("for body", "\ttype h int", "\tfor {\n\t\ttype h int\n\t\tz(h(1))\n\t}"),
        flat("closure", "\tvar h int", "\trun(func() {\n\t\tvar h int\n\t\tz(h)\n\t})"),
        flat("closure parameter", "\tvar h int", "\trun(func(h int) {\n\t\tz(h)\n\t})"),
        flat("if header", "\tvar h int", "\tif h := f(); h {\n\t\tz(h)\n\t}"),
        flat("for header", "\tvar h int", "\tfor h := 0; h < 3; h++ {\n\t\tz(h)\n\t}"),
        flat("range header", "\tvar h int", "\tfor h := range v {\n\t\tz(h)\n\t}"),
        flat("label", "\tvar h int", "h:\n\tz()\n\tgoto h"),
        flat("field of a local type", "\tvar h int", "\ttype i struct {\n\t\th int\n\t}"),
        Case {
            text: "package p\n\nfunc k() {\n\tswitch v {\n\tcase 1:\n\t\ta()\n{1}\n\t\tb()\n\tcase 2:\n\t\tc()\n{2}\n\t\td()\n\t}\n}\n",
            ..flat("two case bodies", "\t\tvar h int", "\t\tvar h int")
        },
        Case {
            text: "package p\n\nfunc k() {\n\ta()\n{1}\n\tb()\n}\n\nfunc l() {\n\tc()\n{2}\n\td()\n}\n",
            ..flat("two functions", "\tvar h int", "\tvar h int")
        },
    ];
    for case in &cases {
        assert_found(case.name, versions(case), &[]);
    }
}

#[test]
fn a_duplicate_the_merge_did_not_cause_is_not_reported() {
    let cases = [
        Case {
            text: "package p\n\nfunc k() {\n\tvar h int\n{1}\n\tb()\n\tvar h int\n{2}\n\td()\n}\n",
            ..flat("repeated in base", "\tx()", "\ty()")
        },
        flat("repeated by one side", "\tvar h int\n\tconst h = 1", "\ty()"),
        Case {
            text: "package p\n\nfunc j() {\n\th := f()\n\th := g()\n}\n\nfunc k() {\n\ta()\n{1}\n\tb()\n\tc()\n{2}\n\td()\n}\n",
            ..flat("repeated in base in another form", "\tvar h int", "\tvar h int")
        },
        flat("declared by one side, unrelated edit", "\tvar h int", "\ty()"),
        flat("declared by one side only", "\tvar h int", ""),
        flat("repeated by one side only", "\tvar h int\n\tvar h int", ""),
    ];
    for case in &cases {
        assert_found(case.name, versions(case), &[]);
    }
}

#[test]
fn a_version_that_does_not_parse_is_not_reported() {
    let case = flat("var", "\tvar h int", "\tvar h int");
    for texts in versions(&case) {
        for broken in 0..4 {
            let mut texts = texts.clone();
            texts[broken].push_str("\nfunc (((\n");
            assert!(parse_entities(Language::Go, &texts[broken]).is_err());
            let [base, ours, theirs, merged] = &texts;
            let found = duplicates(check(Language::Go, base, ours, theirs, merged));
            assert!(found.is_empty(), "version {broken}: {found:?}");
        }
    }
}
