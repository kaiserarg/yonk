//! One side removes a Rust `use`, the other adds a use of the name: git's
//! line merge is clean and doesn't compile (bead yonk-j03on).
use std::path::Path;
use yonk_core::checks::{check, FindingKind};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{merge_files, Language, MergeOptions, MergeOutcome};

fn rust() -> Language {
    Language::from_name("rust").expect("the rust pack is registered")
}

struct Case {
    what: &'static str,
    /// The imports in base and on the removing side.
    uses: [&'static str; 2],
    /// Code before the filler, in base and on the removing side.
    head: [&'static str; 2],
    /// The code the other side adds at the end.
    added: &'static str,
    /// The name the merge breaks, if any.
    broken: Option<&'static str>,
}

const CASE: Case = Case {
    what: "",
    uses: ["use a::Codec;\nuse b::Z;\n", "use b::Z;\n"],
    head: ["", ""],
    added: "fn h(c: &Codec) {}\n",
    broken: None,
};

const FILLER: &str = "fn a() -> Z { Z }\n\nfn m() {\n    one();\n    two();\n}\n\n";

/// Merge `case` in both side orders: git's result must be clean, and `check`
/// and the merge must both judge it as `case.broken` says.
fn run(case: &Case) {
    let [base, removed] = [0, 1].map(|v| format!("{}\n{}{FILLER}", case.uses[v], case.head[v]));
    let added = format!("{base}{}", case.added);
    for (ours, theirs) in [(&removed, &added), (&added, &removed)] {
        let what = case.what;
        let git = merge_lines(&base, ours, theirs, &Labels::default());
        assert_eq!(git.conflicts, 0, "{what}: git conflicts");
        let broken: Vec<String> = check(rust(), &base, ours, theirs, &git.text)
            .into_iter()
            .filter(|f| f.kind == FindingKind::BrokenReference)
            .map(|f| f.symbol)
            .collect();
        assert_eq!(broken, Vec::from_iter(case.broken), "{what}: check");
        let options = MergeOptions::default();
        match merge_files(Path::new("x.rs"), &base, ours, theirs, &options).unwrap() {
            MergeOutcome::Clean(text) => {
                assert!(case.broken.is_none(), "{what}: merged clean:\n{text}");
                assert_eq!(text, git.text, "{what}");
            }
            MergeOutcome::Conflict { merged, .. } => {
                assert!(case.broken.is_some(), "{what}: conflicts:\n{merged}");
            }
        }
    }
}

#[test]
fn the_reported_case_conflicts() {
    let base = "use a::Codec;\nuse b::Z;\n\nfn a() -> Z { Z }\n";
    let removed = "use b::Z;\n\nfn a() -> Z { Z }\n";
    let added = format!("{base}\nfn h(c: &Codec) {{}}\n");
    for (ours, theirs) in [(removed, added.as_str()), (added.as_str(), removed)] {
        let git = merge_lines(base, ours, theirs, &Labels::default());
        assert_eq!(git.conflicts, 0);
        assert!(check(rust(), base, ours, theirs, &git.text)
            .iter()
            .any(|f| f.kind == FindingKind::BrokenReference && f.symbol == "Codec"));
        let merged = merge_files(
            Path::new("x.rs"),
            base,
            ours,
            theirs,
            &MergeOptions::default(),
        );
        assert!(matches!(merged, Ok(MergeOutcome::Conflict { .. })));
    }
}

#[test]
fn a_lost_use_conflicts() {
    let broken = Some("Codec");
    for case in [
        Case {
            what: "a type",
            broken,
            ..CASE
        },
        Case {
            what: "an alias",
            uses: ["use a::Codec as C;\nuse b::Z;\n", "use b::Z;\n"],
            added: "fn h(c: &C) {}\n",
            broken: Some("C"),
            ..CASE
        },
        Case {
            what: "a nested list",
            uses: ["use a::{x::{Codec, Y}, W};\n", "use a::{x::{Y}, W};\n"],
            broken,
            ..CASE
        },
        Case {
            what: "a nested list over several lines",
            uses: [
                "use a::{\n    x::{\n        Codec,\n        Y,\n    },\n    W,\n};\n",
                "use a::{\n    x::{\n        Y,\n    },\n    W,\n};\n",
            ],
            broken,
            ..CASE
        },
        Case {
            what: "a pub use",
            uses: ["pub use a::Codec;\nuse b::Z;\n", "use b::Z;\n"],
            broken,
            ..CASE
        },
        Case {
            what: "an expression",
            added: "fn h() { Codec::new(); }\n",
            broken,
            ..CASE
        },
        Case {
            what: "a macro argument",
            added: "fn h() { g(vec![Codec::new()]); }\n",
            broken,
            ..CASE
        },
        Case {
            what: "an inline test module",
            added: "mod tests {\n    use super::*;\n    fn h(c: &Codec) {}\n}\n",
            broken,
            ..CASE
        },
        Case {
            what: "beside a generic of that name",
            added: "fn g<Codec>(c: Codec) {}\n\nfn h(c: &Codec) {}\n",
            broken,
            ..CASE
        },
        Case {
            what: "the remover drops its own use too",
            head: ["fn old(c: &Codec) {}\n\n", ""],
            broken,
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
    let now = |what, head| Case {
        what,
        uses: ["use a::now;\nuse b::Z;\n", "use b::Z;\n"],
        head,
        added: "fn h() { now(); }\n",
        broken: Some("now"),
    };
    for case in [
        codec(
            "a qualified path",
            ["fn o(c: &Codec) {}\n\n", "fn o(c: &a::Codec) {}\n\n"],
        ),
        codec(
            "a generic",
            ["fn o(c: Codec) {}\n\n", "fn o<Codec>(c: Codec) {}\n\n"],
        ),
        codec(
            "an enum variant",
            ["fn o(c: &Codec) {}\n\n", "fn o() { g(E::Codec); }\n\n"],
        ),
        codec(
            "an enum with that variant",
            ["", "enum E {\n    Codec,\n}\n\n"],
        ),
        now(
            "a local",
            [
                "fn o() { now(); }\n\n",
                "fn o() { let now = 1; g(now); }\n\n",
            ],
        ),
        now(
            "an associated function",
            ["", "impl S {\n    fn now() {}\n}\n\n"],
        ),
        Case {
            what: "a standard derive",
            uses: ["use std::fmt::Debug;\nuse b::Z;\n", "use b::Z;\n"],
            head: ["#[derive(Debug)]\nstruct S;\n\n"; 2],
            added: "fn h(c: &dyn Debug) {}\n",
            broken: Some("Debug"),
        },
    ] {
        run(&case);
    }
}

#[test]
fn a_name_still_bound_stays_clean() {
    let head = ["fn old(c: &Codec) {}\n\n", ""];
    for case in [
        Case {
            what: "another use binds it",
            uses: ["use a::Codec;\nuse b::Z;\n", "use b::Codec;\nuse b::Z;\n"],
            ..CASE
        },
        Case {
            what: "a kept glob",
            uses: [
                "use a::*;\nuse a::Codec;\nuse b::Z;\n",
                "use a::*;\nuse b::Z;\n",
            ],
            ..CASE
        },
        Case {
            what: "a generic",
            head,
            added: "fn h<Codec>(c: Codec) {}\n",
            ..CASE
        },
        Case {
            what: "a local",
            uses: ["use a::now;\nuse b::Z;\n", "use b::Z;\n"],
            head: ["fn old() { now(); }\n\n", ""],
            added: "fn h() { let now = 1; g(now); }\n",
            ..CASE
        },
        Case {
            what: "a parameter",
            uses: ["use a::now;\nuse b::Z;\n", "use b::Z;\n"],
            head: ["fn old() { now(); }\n\n", ""],
            added: "fn h(now: u8) { g(now); }\n",
            ..CASE
        },
        // The prelude binds it: the removing side uses it with no import.
        Case {
            what: "a prelude name",
            uses: ["use a::Result;\nuse b::Z;\n", "use b::Z;\n"],
            head: ["fn o() -> Result<A, B> { x() }\n\n"; 2],
            added: "fn h() -> Result<A, B> { x() }\n",
            ..CASE
        },
        Case {
            what: "a standard derive",
            uses: ["use std::fmt::Debug;\nuse b::Z;\n", "use b::Z;\n"],
            added: "#[derive(Debug)]\nstruct S;\n",
            ..CASE
        },
        Case {
            what: "an integer type",
            uses: ["use std::u32;\nuse b::Z;\n", "use b::Z;\n"],
            added: "fn h() -> u32 { u32::MAX }\n",
            ..CASE
        },
        Case {
            what: "an unused use",
            added: "fn h() {}\n",
            ..CASE
        },
        // A trait can be needed with no name in the code: can't be seen.
        Case {
            what: "a trait's method",
            uses: ["use std::io::Read;\nuse b::Z;\n", "use b::Z;\n"],
            added: "fn h(x: &mut X) { x.read(); }\n",
            ..CASE
        },
        // A local isn't an import: its name as a new field is no break.
        Case {
            what: "a field named like a local that went",
            head: ["fn old() { let config = 1; g(config); }\n\n", ""],
            added: "fn h(x: &X) { g(x.config); }\n",
            ..CASE
        },
        Case {
            what: "a field named like the import",
            uses: ["use a::config;\nuse b::Z;\n", "use b::Z;\n"],
            added: "fn h(x: &X) { g(x.config); }\n",
            ..CASE
        },
    ] {
        run(&case);
    }
}
