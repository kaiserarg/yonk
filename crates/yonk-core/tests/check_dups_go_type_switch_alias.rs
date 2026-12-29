//! The alias of a Go type switch one side names, `switch h := v.(type)`, and an
//! `h` the other side declares in a case: git merges it clean and the result
//! doesn't compile (bead yonk-1lp83.287). Every case runs in both side orders.
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One side changes `before`, a line of its own in `text`, to `after`; the
/// other puts `add` in the place of the line `{}`.
struct Case {
    name: &'static str,
    text: &'static str,
    before: &'static str,
    after: &'static str,
    add: &'static str,
}

/// A function with one type switch, whose first case has the mark.
const SWITCH: &str = "package p\n\nfunc k() {\n\tswitch v.(type) {\n\tcase int:\n\t\ta()\n\t\tb()\n{}\n\t\tc()\n\t}\n}\n";

/// `add` in a case of [`SWITCH`], whose other side names the alias `h`.
const fn body(name: &'static str, add: &'static str) -> Case {
    Case {
        name,
        text: SWITCH,
        before: "\tswitch v.(type) {",
        after: "\tswitch h := v.(type) {",
        add,
    }
}

/// `text` with the line `{}` replaced by `add`, or gone.
fn fill(text: &str, add: &str) -> String {
    match add {
        "" => text.replace("{}\n", ""),
        add => text.replace("{}", add),
    }
}

/// `[base, ours, theirs, merged]`, merged as git does it, in both side orders.
fn versions(case: &Case) -> [[String; 4]; 2] {
    assert_eq!(case.text.matches(case.before).count(), 1, "{}", case.name);
    let base = fill(case.text, "");
    let ours = base.replace(case.before, case.after);
    let theirs = fill(case.text, case.add);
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

const MODULE: &str = "module m\n\ngo 1.22\n";
const MAIN: &str = "package main\n\nimport \"m/b\"\n\nfunc main() { b.Z() }\n";

#[test]
fn the_message_names_both_changes() {
    let base = "package b\n\nfunc Z() int {\n\tvar v any = 1\n\tswitch v.(type) {\n\tcase int:\n\t\tprintln(\"a\")\n\t\tprintln(\"b\")\n\t\tprintln(\"c\")\n\t\tprintln(\"d\")\n\t}\n\treturn 0\n}\n";
    let alias = base
        .replace("switch v", "switch h := v")
        .replace("\"a\"", "\"a\", h");
    for (word, declaration) in [
        (":=", "h := 2"),
        ("var", "var h = 2"),
        ("const", "const h = 2"),
    ] {
        let other = base.replace(
            "\t\tprintln(\"d\")",
            &format!("\t\t{declaration}\n\t\tprintln(\"d\", h)"),
        );
        for [base, ours, theirs, merged] in merged_both_ways(word, base, &alias, &other) {
            let same = |path, text| FileVersions {
                path,
                base: text,
                ours: text,
                theirs: text,
                merged: text,
            };
            let found: Vec<Finding> = check_merge(&[
                same("go.mod", MODULE),
                FileVersions {
                    path: "b/b.go",
                    base: &base,
                    ours: &ours,
                    theirs: &theirs,
                    merged: &merged,
                },
                same("main.go", MAIN),
            ])
            .into_iter()
            .filter(|f| f.kind != FindingKind::BothEdited)
            .collect();
            assert_eq!(found.len(), 1, "{word}: {found:?}");
            assert_eq!(found[0].kind, FindingKind::DuplicateDefinition);
            assert_eq!(found[0].path.as_deref(), Some("b/b.go"));
            assert_eq!(found[0].symbol, "h");
            assert_eq!(found[0].side, None);
            assert_eq!(
                found[0].message,
                format!("line 10 of the merged file declares `h` with `{word}`, but the type switch on line 5 already declares `h` in each of its cases, which doesn't compile")
            );
        }
    }
}

#[test]
fn an_alias_declared_again_directly_in_a_case_is_reported_once() {
    let cases = [
        body("short var", "\t\th := 2"),
        body("var", "\t\tvar h int"),
        body("var group", "\t\tvar (\n\t\t\tx int\n\t\t\th int\n\t\t)"),
        body("const", "\t\tconst h = 1"),
        body("type", "\t\ttype h int"),
        body("twice", "\t\th := 2\n\t\tz(h)\n\t\th = 3"),
        body("under a label", "\tL:\n\t\th := 2\n\t\tgoto L"),
        body("next to a blank", "\t\t_, h := f()"),
        Case {
            after: "\tswitch h /* c */ := v.(type) {",
            ..body("comment after the alias", "\t\th := 2")
        },
        Case {
            text: "package p\n\nfunc k() {\n\tswitch v.(type) {\n\tdefault:\n\t\ta()\n\t\tb()\n{}\n\t\tc()\n\t}\n}\n",
            ..body("default", "\t\th := 2")
        },
        Case {
            text: "package p\n\nfunc k() {\n\tswitch v.(type) {\n\tcase int, string:\n\t\ta()\n\t\tb()\n{}\n\t\tc()\n\t}\n}\n",
            ..body("two types", "\t\th := 2")
        },
        Case {
            text: "package p\n\nfunc k() {\n\tswitch v.(type) {\n\tcase int:\n\t\ta()\n\tcase string:\n\t\tb()\n{}\n\t\tc()\n\t}\n}\n",
            ..body("second case", "\t\th := 2")
        },
        Case {
            text: "package p\n\nfunc k() {\n\tswitch v.(type) {\n\tcase int:\n\t\tvar x int\n\t\tb()\n{}\n\t\tc(x)\n\t}\n}\n",
            ..body("second name, the first one known", "\t\tx, h := f()")
        },
        Case {
            text: "package p\n\nfunc k() {\n\tswitch y := f(); y.(type) {\n\tcase int:\n\t\ta()\n\t\tb()\n{}\n\t\tc()\n\t}\n}\n",
            before: "\tswitch y := f(); y.(type) {",
            after: "\tswitch y := f(); h := y.(type) {",
            ..body("with an initializer", "\t\th := 2")
        },
        Case {
            text: "package p\n\nfunc k() {\n\trun(func() {\n\t\tswitch v.(type) {\n\t\tcase int:\n\t\t\ta()\n\t\t\tb()\n{}\n\t\t\tc()\n\t\t}\n\t})\n}\n",
            ..body("in a closure", "\t\t\th := 2")
        },
    ];
    for case in &cases {
        assert_found(case.name, versions(case), &["h"]);
    }
}

#[test]
fn correct_merges_are_not_reported() {
    let cases = [
        body("block", "\t\t{\n\t\t\th := 2\n\t\t\tz(h)\n\t\t}"),
        body("if body", "\t\tif c {\n\t\t\tvar h int\n\t\t\tz(h)\n\t\t}"),
        body("if header", "\t\tif h := f(); h {\n\t\t\tz(h)\n\t\t}"),
        body("for body", "\t\tfor {\n\t\t\th := 2\n\t\t\tz(h)\n\t\t}"),
        body("range header", "\t\tfor h := range w {\n\t\t\tz(h)\n\t\t}"),
        body("case of an inner switch", "\t\tswitch w {\n\t\tcase 1:\n\t\t\th := 2\n\t\t\tz(h)\n\t\t}"),
        body("case of an inner type switch", "\t\tswitch w.(type) {\n\t\tcase int:\n\t\t\th := 2\n\t\t\tz(h)\n\t\t}"),
        body("alias of an inner type switch", "\t\tswitch h := w.(type) {\n\t\tcase int:\n\t\t\tz(h)\n\t\t}"),
        body("new name second", "\t\th, x := f()"),
        body("new name first", "\t\tx, h := f()"),
        body("function literal, called", "\t\tfunc() {\n\t\t\th := 2\n\t\t\tz(h)\n\t\t}()"),
        body("function literal, passed on", "\t\trun(func(h int) {\n\t\t\tz(h)\n\t\t})"),
        body("assignment", "\t\th = 2"),
        body("another name", "\t\ti := 2"),
        Case {
            text: "package p\n\nfunc k() {\n\tswitch v.(type) {\n\tcase int:\n{}\n\t}\n}\n",
            ..body("case body that is a function literal", "\t\tfunc() {\n\t\t\th := 2\n\t\t\tz(h)\n\t\t}()")
        },
        Case {
            after: "\tswitch _ := v.(type) {",
            ..body("blank alias", "\t\th := 2")
        },
        Case {
            after: "\tswitch i := v.(type) {",
            ..body("alias of another name", "\t\th := 2")
        },
        Case {
            text: "package p\n\nfunc k() {\n\tswitch v.(type) {\n\tcase int:\n\t\ta()\n\t}\n\tb()\n{}\n\tc()\n}\n",
            ..body("after the switch", "\th := 2")
        },
        Case {
            text: "package p\n\nfunc k() {\n\tswitch v.(type) {\n\tcase int:\n\t\ta()\n\t}\n\tswitch w.(type) {\n\tcase int:\n\t\tb()\n{}\n\t\tc()\n\t}\n}\n",
            ..body("in another switch", "\t\th := 2")
        },
        Case {
            after: "\tswitch h := f(); h.(type) {",
            ..body("initializer of a type switch", "\t\th := 2")
        },
        Case {
            text: "package p\n\nfunc k() {\n\tswitch v {\n\tcase 1:\n\t\ta()\n\t\tb()\n{}\n\t\tc()\n\t}\n}\n",
            before: "\tswitch v {",
            after: "\tswitch h := f(); h {",
            ..body("initializer of an expression switch", "\t\th := 2")
        },
    ];
    for case in &cases {
        assert_found(case.name, versions(case), &[]);
    }
}

#[test]
fn a_repeat_the_merge_did_not_cause_is_not_reported() {
    let text = |switch: &str, list: &str, tail: &str| {
        format!("package p\n\nfunc k() {{\n\tswitch {switch} {{\n\tcase int:\n{list}\t}}\n\ta()\n\tb()\n\t{tail}()\n}}\n")
    };
    let base = text("v.(type)", "\t\tz()\n", "c");
    let broken = text("h := v.(type)", "\t\th := 2\n\t\tz()\n", "c");
    let both_edited = text("h := v.(type)", "\t\th := 2\n\t\ty()\n", "c");
    let edited = text("v.(type)", "\t\tz()\n", "d");
    let broken_edited = text("h := v.(type)", "\t\th := 2\n\t\tz()\n", "d");
    let cases = [
        ("one side only", &base, &broken, &base),
        ("one side, unrelated edit", &base, &broken, &edited),
        ("in base, unrelated edits", &broken, &both_edited, &broken_edited),
    ];
    for (name, base, one, other) in cases {
        assert_found(name, merged_both_ways(name, base, one, other), &[]);
    }
}

/// The other side already declares `x` and `h` twice in the case, so naming
/// the alias `h` too adds nothing new.
#[test]
fn a_short_var_already_repeated_before_the_merge_is_not_reported_by_the_alias() {
    let case = body("two short vars", "\t\tx, h := f()\n\t\tx, h := g()");
    assert_found(case.name, versions(&case), &[]);
}

#[test]
fn a_version_that_does_not_parse_is_not_reported() {
    for texts in versions(&body("short var", "\t\th := 2")) {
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
