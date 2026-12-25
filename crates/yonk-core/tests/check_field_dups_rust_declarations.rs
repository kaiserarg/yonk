//! A field or variant both sides add to one Rust declaration on different
//! lines: git merges it clean and Rust rejects it, E0124 for a field and E0428
//! for a variant (bead yonk-1lp83.168). Every case runs in both side orders.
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

const FIELD: Case = Case {
    name: "the bead's struct",
    text: "pub struct P {
    pub a: i32,
{1}
    pub b: i32,
{2}
    pub c: i32,
}
",
    ours: "    pub n: i32,",
    theirs: "    pub n: i32,",
};

const VARIANT: Case = Case {
    name: "the bead's enum",
    text: "pub enum P {
    A,
{1}
    B,
{2}
    C,
}
",
    ours: "    N,",
    theirs: "    N,",
};

/// A field in the struct variant `E::V`.
const IN_VARIANT: Case = Case {
    name: "struct variant",
    text: "enum E {
    V {
{1}
        b: i32,
{2}
    },
    W,
}
",
    ours: "        n: i32,",
    theirs: "        n: i32,",
};

fn rust() -> Language {
    Language::from_name("rust").expect("Rust is supported")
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
    [(&ours, &theirs), (&theirs, &ours)].map(|(o, t)| {
        let merged = merge_lines(&base, o, t, &Labels::default());
        assert!(merged.is_clean(), "{}: {}", case.name, merged.text);
        let both = fill(case.text, case.ours, case.theirs);
        assert_eq!(merged.text, both, "{}", case.name);
        let all = [base.clone(), o.clone(), t.clone(), merged.text];
        for text in &all {
            let parsed = parse_entities(rust(), text);
            assert!(parsed.is_ok(), "{}: {parsed:?}\n{text}", case.name);
        }
        all
    })
}

/// The findings of a name defined twice. The general check for a definition the
/// merge lost also reports these names, whatever this one says: the parser does
/// not split a declaration that repeats a name, so the name looks undefined.
fn breaks(found: Vec<Finding>) -> Vec<Finding> {
    found
        .into_iter()
        .filter(|f| f.kind == FindingKind::DuplicateDefinition)
        .collect()
}

fn assert_symbols(case: &Case, want: &[&str]) {
    for [base, ours, theirs, merged] in versions(case) {
        let found = breaks(check(rust(), &base, &ours, &theirs, &merged));
        let got: Vec<&str> = found.iter().map(|f| f.symbol.as_str()).collect();
        assert_eq!(got, want, "{}: {found:?}\n{merged}", case.name);
    }
}


/// `case` gives one finding with this symbol and message in each side order.
fn assert_message(case: &Case, symbol: &str, want: &str) {
    for [base, ours, theirs, merged] in versions(case) {
        let found = breaks(check_merge(&[FileVersions {
            path: "lib.rs",
            base: &base,
            ours: &ours,
            theirs: &theirs,
            merged: &merged,
        }]));
        assert_eq!(found.len(), 1, "{}: {found:?}", case.name);
        assert_eq!(found[0].path.as_deref(), Some("lib.rs"));
        assert_eq!(found[0].symbol, symbol);
        assert_eq!(found[0].side, None);
        assert_eq!(found[0].message, want, "{}", case.name);
    }
}

#[test]
fn the_name_the_declaration_and_both_lines_are_named() {
    assert_message(
        &FIELD,
        "n",
        "the merged file has the field `n` twice in the struct `P`, once from each side, on lines 3 and 5, which does not compile (E0124)",
    );
    assert_message(
        &VARIANT,
        "N",
        "the merged file has the variant `N` twice in the enum `P`, once from each side, on lines 3 and 5, which does not compile (E0428)",
    );
    assert_message(
        &IN_VARIANT,
        "n",
        "the merged file has the field `n` twice in the variant `E::V`, once from each side, on lines 3 and 5, which does not compile (E0124)",
    );
}

#[test]
fn a_field_both_sides_declare_is_reported_once() {
    let cases = [
        Case { name: "two types", theirs: "    n: String,", ..FIELD },
        Case { name: "raw identifier", ours: "    r#n: i32,", ..FIELD },
        Case { name: "doc comment", ours: "    /// The n.\n    pub n: i32,", ..FIELD },
        Case { name: "serde attribute", ours: "    #[serde(default)]\n    pub n: i32,", ..FIELD },
        Case {
            name: "cfg on the field before",
            ours: "    #[cfg(unix)]\n    x: i32,\n    pub n: i32,",
            ..FIELD
        },
        Case {
            name: "generic struct",
            text: "struct P<T: Copy> where T: Send {\n{1}\n    b: T,\n{2}\n}\n",
            ..FIELD
        },
        Case {
            name: "struct in a function",
            text: "fn f() {\n    struct P {\n{1}\n        b: i32,\n{2}\n    }\n}\n",
            ..FIELD
        },
        Case {
            name: "harmless attributes",
            text: "#![allow(dead_code)]\n#[allow(unused)]\nmod m {\n    /// P.\n    #[derive(Debug)]\n    // Why.\n    #[repr(C)]\n    struct P {\n{1}\n        b: i32,\n{2}\n    }\n}\n",
            ..FIELD
        },
        Case {
            name: "attribute of a derive on the variant",
            text: "#[derive(Error)]\nenum E {\n    #[error(\"x\")]\n    V {\n{1}\n        b: i32,\n{2}\n    },\n}\n",
            ..IN_VARIANT
        },
    ];
    for case in &cases {
        assert_symbols(case, &["n"]);
    }
}

#[test]
fn a_variant_both_sides_declare_is_reported_once() {
    let cases = [
        Case { name: "tuple variant", theirs: "    N(i32),", ..VARIANT },
        Case { name: "struct variant", theirs: "    N { x: i32 },", ..VARIANT },
        Case { name: "number", theirs: "    N = 7,", ..VARIANT },
        Case { name: "raw identifier", theirs: "    r#N,", ..VARIANT },
        Case { name: "serde attribute", theirs: "    #[serde(other)]\n    N,", ..VARIANT },
    ];
    for case in &cases {
        assert_symbols(case, &["N"]);
    }
}

#[test]
fn a_struct_and_its_literal_are_two_findings() {
    let base = "struct P {\n    a: i32,\n    b: i32,\n}\nfn f() -> P {\n    P {\n        a: 1,\n        b: 2,\n    }\n}\n";
    let ours = base
        .replace("    a: i32,\n", "    n: i32,\n    a: i32,\n")
        .replace("        a: 1,\n", "        n: 0,\n        a: 1,\n");
    let theirs = base
        .replace("    b: i32,\n", "    b: i32,\n    n: i32,\n")
        .replace("        b: 2,\n", "        b: 2,\n        n: 0,\n");
    for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
        let merged = merge_lines(base, o, t, &Labels::default());
        assert!(merged.is_clean(), "{}", merged.text);
        let found = breaks(check(rust(), base, o, t, &merged.text));
        let codes = found.iter().map(|f| {
            assert_eq!(f.symbol, "n");
            f.message.contains("E0124")
        });
        assert_eq!(codes.collect::<Vec<_>>(), [true, false], "{found:?}");
    }
}

#[test]
fn a_name_that_may_be_compiled_out_is_not_reported() {
    let cases = [
        Case {
            name: "cfg on fields",
            ours: "    #[cfg(unix)]\n    pub n: i32,",
            theirs: "    #[cfg(not(unix))]\n    pub n: i32,",
            ..FIELD
        },
        Case { name: "cfg on one field", ours: "    #[cfg(unix)]\n    pub n: i32,", ..FIELD },
        Case {
            name: "cfg_attr",
            ours: "    #[cfg_attr(unix, cfg(any()))]\n    pub n: i32,",
            ..FIELD
        },
        Case {
            name: "cfg, then a comment and another attribute",
            ours: "    #[cfg(unix)]\n    // Why.\n    /// The n.\n    #[serde(default)]\n    pub n: i32,",
            ..FIELD
        },
        Case {
            name: "cfg on variants",
            ours: "    #[cfg(unix)]\n    N,",
            theirs: "    #[cfg(not(unix))]\n    N,",
            ..VARIANT
        },
        Case {
            name: "cfg on a field of a struct variant",
            ours: "        #[cfg(unix)]\n        n: i32,",
            ..IN_VARIANT
        },
        Case {
            name: "cfg on a struct variant",
            text: "enum E {\n    #[cfg(unix)]\n    // Why.\n    V {\n{1}\n        b: i32,\n{2}\n    },\n}\n",
            ..IN_VARIANT
        },
        Case {
            name: "cfg on the enum of a struct variant",
            text: "#[cfg(unix)]\nenum E {\n    V {\n{1}\n        b: i32,\n{2}\n    },\n}\n",
            ..IN_VARIANT
        },
        Case {
            name: "cfg on the struct",
            text: "#[cfg(unix)]\nstruct P {\n{1}\n    b: i32,\n{2}\n}\n",
            ..FIELD
        },
        Case {
            name: "cfg on the module",
            text: "#[cfg(unix)]\nmod m {\n    struct P {\n{1}\n        b: i32,\n{2}\n    }\n}\n",
            ..FIELD
        },
        Case {
            name: "cfg inside the module",
            text: "mod m {\n    #![cfg(unix)]\n    struct P {\n{1}\n        b: i32,\n{2}\n    }\n}\n",
            ..FIELD
        },
        Case {
            name: "cfg of the file",
            text: "#![cfg(unix)]\nstruct P {\n{1}\n    b: i32,\n{2}\n}\n",
            ..FIELD
        },
        Case {
            name: "macro that may rewrite the struct",
            text: "#[bitfield(u32)]\nstruct P {\n{1}\n    b: u8,\n{2}\n}\n",
            ours: "    __: u8,",
            theirs: "    __: u8,",
        },
    ];
    for case in &cases {
        assert_symbols(case, &[]);
    }
}

#[test]
fn correct_merges_are_not_reported() {
    let cases = [
        Case {
            name: "macro call",
            text: "m! {\n    struct P {\n{1}\n        b: i32,\n{2}\n    }\n}\n",
            ..FIELD
        },
        Case {
            name: "enum in a macro call",
            text: "m! {\n    enum P {\n{1}\n        B,\n{2}\n    }\n}\n",
            ..VARIANT
        },
        Case {
            name: "macro_rules body",
            text: "macro_rules! m {\n    () => {\n        struct P {\n{1}\n            b: i32,\n{2}\n        }\n    };\n}\n",
            ..FIELD
        },
        Case {
            name: "two structs",
            text: "struct P {\n    a: i32,\n{1}\n}\nstruct Q {\n{2}\n    b: i32,\n}\n",
            ..FIELD
        },
        Case {
            name: "two enums",
            text: "enum P {\n    A,\n{1}\n}\nenum Q {\n{2}\n    B,\n}\n",
            ..VARIANT
        },
        Case {
            name: "two variants of one enum",
            text: "enum E {\n    V {\n        a: i32,\n{1}\n    },\n    W {\n{2}\n        b: i32,\n    },\n}\n",
            ..IN_VARIANT
        },
        Case {
            name: "a struct and a literal",
            text: "struct P {\n    a: i32,\n{1}\n}\nfn f() -> Q {\n    Q {\n{2}\n        b: 1,\n    }\n}\n",
            theirs: "        n: 1,",
            ..FIELD
        },
        Case { name: "different fields", theirs: "    pub m: i32,", ..FIELD },
        Case { name: "different variants", theirs: "    M,", ..VARIANT },
        Case {
            name: "union, still missed",
            text: "union P {\n{1}\n    b: i32,\n{2}\n}\n",
            ..FIELD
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
            name: "field repeated in base",
            text: "struct P {\n    n: i32,\n{1}\n    b: i32,\n    n: i32,\n{2}\n    c: i32,\n}\n",
            ours: "    x: i32,",
            theirs: "    y: i32,",
        },
        Case {
            name: "variant repeated in base",
            text: "enum P {\n    N,\n{1}\n    B,\n    N,\n{2}\n    C,\n}\n",
            ours: "    X,",
            theirs: "    Y,",
        },
        Case {
            name: "field repeated by one side",
            ours: "    n: i32,\n    n: i32,",
            theirs: "    y: i32,",
            ..FIELD
        },
        Case {
            name: "field repeated by one side, added by the other",
            ours: "    n: i32,\n    n: i32,",
            ..FIELD
        },
        Case { name: "variant repeated by one side", ours: "    N,\n    N,", ..VARIANT },
        Case { name: "field added by one side", theirs: "", ..FIELD },
        Case { name: "variant added by one side", theirs: "", ..VARIANT },
        Case {
            name: "field repeated by one side alone",
            ours: "    n: i32,\n    n: i32,",
            theirs: "",
            ..FIELD
        },
    ];
    for case in &cases {
        assert_symbols(case, &[]);
    }
}

#[test]
fn a_merged_text_that_does_not_parse_is_not_reported() {
    for case in [FIELD, VARIANT, IN_VARIANT] {
        for [base, ours, theirs, merged] in versions(&case) {
            for broken in [format!("{merged}\nfn (((\n"), merged.replace('}', "")] {
                assert!(parse_entities(rust(), &broken).is_err());
                let found = check(rust(), &base, &ours, &theirs, &broken);
                assert!(found.is_empty(), "{found:?}");
            }
        }
    }
}
