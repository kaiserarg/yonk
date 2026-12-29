//! A Python keyword argument or parameter both sides add on different lines:
//! git merges it clean and the result is a `SyntaxError` (bead yonk-ip35c).
//! Every case runs in both side orders.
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

const CALL: Case = Case {
    name: "keyword argument",
    text: "f(\n    a=1,\n{1}\n    b=2,\n    c=3,\n{2}\n    d=4,\n)\n",
    ours: "    z=8,",
    theirs: "    z=9,",
};

const DEF: Case = Case {
    name: "parameter",
    text: "def f(\n    a,\n{1}\n    b,\n    c,\n{2}\n    d,\n):\n    pass\n",
    ours: "    z,",
    theirs: "    z,",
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
    [(&ours, &theirs), (&theirs, &ours)].map(|(o, t)| {
        let merged = merge_lines(&base, o, t, &Labels::default());
        assert!(merged.is_clean(), "{}: {}", case.name, merged.text);
        let all = [base.clone(), o.clone(), t.clone(), merged.text];
        for text in &all {
            let parsed = parse_entities(Language::Python, text);
            assert!(parsed.is_ok(), "{}: {parsed:?}\n{text}", case.name);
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
    for [base, ours, theirs, merged] in versions(case) {
        let found = duplicates(check(Language::Python, &base, &ours, &theirs, &merged));
        let got: Vec<&str> = found.iter().map(|f| f.symbol.as_str()).collect();
        assert_eq!(got, want, "{}: {found:?}\n{merged}", case.name);
    }
}

#[test]
fn a_name_both_sides_add_is_reported_once() {
    let cases = [
        CALL,
        DEF,
        Case {
            name: "same value",
            theirs: "    z=8,",
            ..CALL
        },
        Case {
            name: "method call",
            text: "x = o.m(\n    a=1,\n{1}\n    b=2,\n    c=3,\n{2}\n    d=4,\n)\n",
            ..CALL
        },
        Case {
            name: "decorator call",
            text: "@d(\n    a=1,\n{1}\n    b=2,\n    c=3,\n{2}\n    d=4,\n)\ndef f():\n    pass\n",
            ..CALL
        },
        Case {
            name: "class header",
            text: "class A(\n    B,\n{1}\n    m=1,\n    n=2,\n{2}\n    o=3,\n):\n    pass\n",
            ..CALL
        },
        Case {
            name: "method",
            text: "class A:\n    def f(\n        self,\n{1}\n        b,\n        c,\n{2}\n        d,\n    ):\n        pass\n",
            ours: "        z,",
            theirs: "        z,",
        },
        Case {
            name: "async def",
            text: "async def f(\n    a,\n{1}\n    b,\n    c,\n{2}\n    d,\n):\n    pass\n",
            ..DEF
        },
        Case {
            name: "lambda",
            text: "g = (\n    lambda a,\n{1}\n    b,\n    c,\n{2}\n    d: 0\n)\n",
            ..DEF
        },
        Case {
            name: "typed and plain",
            ours: "    z: int,",
            ..DEF
        },
        Case {
            name: "default after a bare star",
            text: "def f(\n    a,\n{1}\n    b,\n    *,\n    c,\n{2}\n    d,\n):\n    pass\n",
            theirs: "    z=1,",
            ..DEF
        },
        Case {
            name: "typed default after a bare star",
            text: "def f(\n    a,\n{1}\n    b,\n    *,\n    c,\n{2}\n    d,\n):\n    pass\n",
            theirs: "    z: int = 1,",
            ..DEF
        },
        Case {
            name: "star parameter",
            theirs: "    *z,",
            ..DEF
        },
        Case {
            name: "typed star parameter",
            theirs: "    *z: int,",
            ..DEF
        },
        Case {
            name: "double star parameter",
            text: "def f(\n    a,\n{1}\n    b,\n    c,\n{2}\n):\n    pass\n",
            theirs: "    **z,",
            ..DEF
        },
    ];
    for case in &cases {
        assert_symbols(case, &["z"]);
    }
}

#[test]
fn check_merge_names_the_file() {
    let cases = [
        (CALL, "the merged file has the keyword argument `z` 2 times in one call or class header, which is a SyntaxError"),
        (DEF, "the merged file has the parameter `z` 2 times in one function, which is a SyntaxError"),
    ];
    for (case, message) in &cases {
        for [base, ours, theirs, merged] in versions(case) {
            let found = duplicates(check_merge(&[FileVersions {
                path: "x.py",
                base: &base,
                ours: &ours,
                theirs: &theirs,
                merged: &merged,
            }]));
            assert_eq!(found.len(), 1, "{}: {found:?}", case.name);
            assert_eq!(found[0].path.as_deref(), Some("x.py"));
            assert_eq!(&found[0].message, message);
        }
    }
}

#[test]
fn correct_merges_are_not_reported() {
    let cases = [
        Case {
            name: "two calls",
            text: "f(\n    a=1,\n{1}\n    b=2,\n)\ng(\n    c=3,\n{2}\n    d=4,\n)\n",
            ..CALL
        },
        Case {
            name: "outer and nested call",
            text: "f(\n    a=1,\n{1}\n    b=2,\n    c=g(\n        m=3,\n{2}\n        n=4,\n    ),\n)\n",
            ..CALL
        },
        Case {
            name: "unpacked z beside the keyword",
            ours: "    **z,",
            ..CALL
        },
        Case {
            name: "unpacked kwargs beside the keyword",
            ours: "    **kwargs,",
            ..CALL
        },
        Case {
            name: "positional z beside the keyword",
            text: "f(\n    a,\n{1}\n    b,\n    c=3,\n{2}\n    d=4,\n)\n",
            ours: "    z,",
            ..CALL
        },
        Case {
            name: "different keywords",
            theirs: "    y=9,",
            ..CALL
        },
        Case {
            name: "two functions",
            text: "def f(\n    a,\n{1}\n    b,\n):\n    pass\n\n\ndef g(\n    c,\n{2}\n    d,\n):\n    pass\n",
            ..DEF
        },
        Case {
            name: "outer and nested def",
            text: "def f(\n    a,\n{1}\n    b,\n):\n    def g(\n        c,\n{2}\n        d,\n    ):\n        pass\n",
            ..DEF
        },
        Case {
            name: "def and a lambda in a default value",
            text: "def f(\n    a,\n{1}\n    b,\n    c=lambda m,\n{2}\n    n: 0,\n):\n    pass\n",
            ..DEF
        },
        Case {
            name: "parameter and a default value of that name",
            text: "def f(\n    a,\n{1}\n    b,\n    *,\n    c,\n{2}\n    d,\n):\n    pass\n",
            theirs: "    y=z,",
            ..DEF
        },
        Case {
            name: "different parameters",
            theirs: "    y,",
            ..DEF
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
            name: "keyword repeated in base",
            text: "f(\n    z=1,\n{1}\n    b=2,\n    z=3,\n{2}\n    d=4,\n)\n",
            ours: "    x=8,",
            theirs: "    y=9,",
        },
        Case {
            name: "parameter repeated in base",
            text: "def f(\n    z,\n{1}\n    b,\n    z,\n{2}\n    d,\n):\n    pass\n",
            ours: "    x,",
            theirs: "    y,",
        },
        Case {
            name: "keyword repeated by one side",
            ours: "    z=8,\n    z=9,",
            theirs: "    y=9,",
            ..CALL
        },
        Case {
            name: "parameter repeated by one side",
            ours: "    z,\n    z,",
            theirs: "    y,",
            ..DEF
        },
    ];
    for case in &cases {
        assert_symbols(case, &[]);
    }
}

#[test]
fn a_merged_text_that_does_not_parse_is_not_reported() {
    for case in [CALL, DEF] {
        for [base, ours, theirs, merged] in versions(&case) {
            let broken = format!("{merged}\ndef (((\n");
            assert!(parse_entities(Language::Python, &broken).is_err());
            let found = duplicates(check(Language::Python, &base, &ours, &theirs, &broken));
            assert!(found.is_empty(), "{}: {found:?}", case.name);
        }
    }
}
