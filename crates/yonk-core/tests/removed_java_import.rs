//! One side removes a Java import, the other adds a use of the name: git's
//! line merge is clean and doesn't compile (bead yonk-8cz3a).
use std::path::Path;
use yonk_core::checks::{check, FindingKind};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{merge_files, Language, MergeOptions, MergeOutcome};

fn java() -> Language {
    Language::from_name("java").expect("the java pack is registered")
}

struct Case {
    what: &'static str,
    /// The package and imports in base and on the removing side.
    imports: [&'static str; 2],
    /// Members before the filler, in base and on the removing side.
    head: [&'static str; 2],
    /// The members the other side adds at the end of the class.
    added: &'static str,
    /// The name the merge breaks, if any.
    broken: Option<&'static str>,
}

const CASE: Case = Case {
    what: "",
    imports: ["import a.Codec;\nimport b.Z;\n", "import b.Z;\n"],
    head: ["", ""],
    added: "    void h(Codec c) {}\n",
    broken: None,
};

const RUN: Case = Case {
    imports: ["import static a.B.run;\nimport b.Z;\n", "import b.Z;\n"],
    added: "    void h() { run(); }\n",
    ..CASE
};

const FILLER: &str =
    "    Z a() { return null; }\n\n    void m() {\n        one();\n        two();\n    }\n";

/// Merge in both side orders: git's result must be clean, and `check` and the
/// merge must both judge it as `broken` says.
fn judge(what: &str, base: &str, removed: &str, added: &str, broken: Option<&str>) {
    for (ours, theirs) in [(removed, added), (added, removed)] {
        let git = merge_lines(base, ours, theirs, &Labels::default());
        assert_eq!(git.conflicts, 0, "{what}: git conflicts");
        let found: Vec<String> = check(java(), base, ours, theirs, &git.text)
            .into_iter()
            .filter(|f| f.kind == FindingKind::BrokenReference)
            .map(|f| f.symbol)
            .collect();
        assert_eq!(found, Vec::from_iter(broken), "{what}: check");
        let options = MergeOptions::default();
        match merge_files(Path::new("x.java"), base, ours, theirs, &options).unwrap() {
            MergeOutcome::Clean(text) => {
                assert!(broken.is_none(), "{what}: merged clean:\n{text}");
                assert_eq!(text, git.text, "{what}");
            }
            MergeOutcome::Conflict { merged, .. } => {
                assert!(broken.is_some(), "{what}: conflicts:\n{merged}");
            }
        }
    }
}

fn run(case: &Case) {
    let file = |v: usize, added: &str| {
        let (imports, head) = (case.imports[v], case.head[v]);
        format!("{imports}\nclass K {{\n{head}{FILLER}{added}}}\n")
    };
    let added = format!("\n{}", case.added);
    judge(
        case.what,
        &file(0, ""),
        &file(1, ""),
        &file(0, &added),
        case.broken,
    );
}

#[test]
fn the_reported_case_conflicts() {
    let base = "import a.Codec;\nimport b.Z;\n\nclass K {\n    Z a() { return null; }\n}\n";
    let removed = base.replace("import a.Codec;\n", "");
    let added = base.replace("null; }\n", "null; }\n\n    void h(Codec c) {}\n");
    judge("reported", base, &removed, &added, Some("Codec"));
}

#[test]
fn a_lost_use_conflicts() {
    let codec = |what, added| Case {
        what,
        added,
        broken: Some("Codec"),
        ..CASE
    };
    for case in [
        codec("a parameter", CASE.added),
        codec("an annotation", "    @Codec\n    void h() {}\n"),
        codec(
            "an annotation with arguments",
            "    @Codec(x = 1)\n    void h() {}\n",
        ),
        codec("a generic argument", "    void h(List<Codec> c) {}\n"),
        codec("a static call", "    void h() { Codec.run(); }\n"),
        codec(
            "a constructor reference",
            "    void h() { g(Codec::new); }\n",
        ),
        Case {
            what: "a static import's method",
            broken: Some("run"),
            ..RUN
        },
        Case {
            what: "a static import's constant",
            imports: ["import static a.B.MAX;\nimport b.Z;\n", "import b.Z;\n"],
            added: "    int h() { return MAX; }\n",
            broken: Some("MAX"),
            ..CASE
        },
        Case {
            what: "the remover drops its own use too",
            head: ["    void old(Codec c) {}\n\n", ""],
            broken: Some("Codec"),
            ..CASE
        },
    ] {
        run(&case);
    }
}

/// The removing side still spells the name, but never as the import.
#[test]
fn an_unrelated_mention_on_the_removing_side_hides_nothing() {
    let codec = |what, head| Case {
        what,
        head,
        broken: Some("Codec"),
        ..CASE
    };
    for case in [
        codec(
            "a qualified type",
            ["    void o(Codec c) {}\n\n", "    void o(a.Codec c) {}\n\n"],
        ),
        codec(
            "a generic",
            [
                "    void o(Codec c) {}\n\n",
                "    <Codec> void o(Codec c) {}\n\n",
            ],
        ),
        Case {
            what: "a method of another object",
            head: ["    void o(X x) { x.run(); }\n\n"; 2],
            broken: Some("run"),
            ..RUN
        },
        Case {
            what: "a local",
            head: [
                "    void o() { run(); }\n\n",
                "    void o() { int run = 1; g(run); }\n\n",
            ],
            broken: Some("run"),
            ..RUN
        },
    ] {
        run(&case);
    }
}

#[test]
fn a_name_still_bound_stays_clean() {
    for case in [
        Case {
            what: "another import binds it",
            imports: [
                "import a.Codec;\nimport b.Z;\n",
                "import b.Codec;\nimport b.Z;\n",
            ],
            ..CASE
        },
        Case {
            what: "an import of the own package binds it",
            imports: [
                "package p;\n\nimport a.Codec;\nimport b.Z;\n",
                "package p;\n\nimport p.Codec;\nimport b.Z;\n",
            ],
            ..CASE
        },
        Case {
            what: "a kept wildcard",
            imports: [
                "import a.*;\nimport a.Codec;\nimport b.Z;\n",
                "import a.*;\nimport b.Z;\n",
            ],
            ..CASE
        },
        Case {
            what: "a kept static wildcard",
            imports: [
                "import static a.B.*;\nimport static a.B.run;\nimport b.Z;\n",
                "import static a.B.*;\nimport b.Z;\n",
            ],
            ..RUN
        },
        Case {
            what: "a nested class",
            head: ["    static class Codec {}\n\n"; 2],
            ..CASE
        },
        Case {
            what: "a method of that name",
            head: ["    void run() {}\n\n"; 2],
            ..RUN
        },
        Case {
            what: "an unused import",
            added: "    void h() {}\n",
            ..CASE
        },
        Case {
            what: "java.lang",
            imports: ["import java.lang.String;\nimport b.Z;\n", "import b.Z;\n"],
            added: "    void h(String s) {}\n",
            ..CASE
        },
        Case {
            what: "the own package",
            imports: [
                "package a;\n\nimport a.Codec;\nimport b.Z;\n",
                "package a;\n\nimport b.Z;\n",
            ],
            ..CASE
        },
        // The removing side uses it with no import: its package has one.
        Case {
            what: "a name the remover still uses",
            head: ["    void o(Codec c) {}\n\n"; 2],
            ..CASE
        },
        Case {
            what: "a generic",
            head: ["    void old(Codec c) {}\n\n", ""],
            added: "    <Codec> void h(Codec c) {}\n",
            ..CASE
        },
        Case {
            what: "a parameter",
            head: ["    void old() { run(); }\n\n", ""],
            added: "    void h(int run) { g(run); }\n",
            ..RUN
        },
        Case {
            what: "a comment, a string and a member",
            added: "    // Codec\n    void h(X x) { g(\"Codec\", x.Codec); }\n",
            ..CASE
        },
    ] {
        run(&case);
    }
}
