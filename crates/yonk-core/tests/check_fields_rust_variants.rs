//! A Rust enum variant one side gives a new field, and a literal of it the
//! other side writes for the old ones (bead yonk-z9wn5.18).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that changes the
/// variant and on the side that adds the literal.
struct File {
    path: &'static str,
    base: String,
    shape: String,
    literal: String,
}

const BASE: &str = "pub enum E {
    /// First.
    V { a: u8 },
    W { a: u8 },
    T(u8),
    U,
}

fn pad1() {
    one();
    two();
}
";
const OLD: &str = "    V { a: u8 },\n";
const NEW: &str = "    V { a: u8, b: u8 },\n";

/// `x.rs`: `base` with `old` replaced by `new`, and with `added` at the end.
fn grown(base: &str, old: &str, new: &str, added: &str) -> File {
    assert!(base.contains(old), "{old:?} is not in\n{base}");
    File {
        path: "x.rs",
        base: base.to_string(),
        shape: base.replacen(old, new, 1),
        literal: format!("{base}{added}"),
    }
}

/// [`BASE`], where `V` gains the field `b`, and `added`.
fn file(added: &str) -> File {
    grown(BASE, OLD, NEW, added)
}

/// A function with this body.
fn func(body: &str) -> String {
    format!("\nfn h(e: E) {{\n    {body}\n}}\n")
}

fn body(text: &str) -> Vec<File> {
    vec![file(&func(text))]
}

/// A file both sides leave alone.
fn same(path: &'static str, text: &str) -> File {
    File {
        path,
        base: text.into(),
        shape: text.into(),
        literal: text.into(),
    }
}

/// A file with `head`, to which one side adds `added`.
fn adds(path: &'static str, head: &str, added: &str) -> File {
    let base = format!("{head}\nfn pad2() {{\n    one();\n}}\n");
    File {
        path,
        shape: base.clone(),
        literal: format!("{base}{added}"),
        base,
    }
}

/// The enum in `src/m.rs`, and the literal in `src/n.rs`, after `head`.
fn two_files(head: &str, text: &str) -> Vec<File> {
    let mut m = file("");
    m.path = "src/m.rs";
    vec![m, adds("src/n.rs", head, &func(text))]
}

/// (path, symbol, side, message)
type Found = (String, String, MergeSide, String);

/// The findings on git's merged text when `side` changes the variant.
fn findings(name: &str, files: &[File], side: MergeSide) -> Vec<Found> {
    let sides: Vec<(&str, &str, String)> = files
        .iter()
        .map(|f| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.shape, &f.literal),
                MergeSide::Theirs => (&f.literal, &f.shape),
            };
            let m = merge_lines(&f.base, ours, theirs, &Labels::default());
            assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
            let lang = Language::from_path(Path::new(f.path)).unwrap();
            for src in [&f.base, ours, theirs, &m.text] {
                let parsed = parse_entities(lang, src);
                assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
            }
            (ours.as_str(), theirs.as_str(), m.text)
        })
        .collect();
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(&sides)
        .map(|(f, (ours, theirs, merged))| FileVersions {
            path: f.path,
            base: &f.base,
            ours,
            theirs,
            merged,
        })
        .collect();
    check_merge(&versions)
        .into_iter()
        .filter(|f| f.kind == FindingKind::MissingField)
        .map(|f| {
            let side = f.side.expect("a side");
            (f.path.expect("a path"), f.symbol, side, f.message)
        })
        .collect()
}

/// Exactly the findings `want`, as (path, symbol), in both side orders.
fn assert_found(name: &str, files: &[File], want: &[(&str, &str)]) {
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let got = findings(name, files, side);
        let got: Vec<_> = got
            .iter()
            .map(|(path, symbol, side, _)| (path.as_str(), symbol.as_str(), *side))
            .collect();
        let want: Vec<_> = want.iter().map(|(p, s)| (*p, *s, side)).collect();
        assert_eq!(got, want, "{name} ({side:?} changed the variant)");
    }
}

fn flagged(path: &str, cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_found(name, &files, &[(path, "E::V")]);
    }
}

fn silent(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_found(name, &files, &[]);
    }
}

/// next.js, repaired by 6ebc729c8012.
#[test]
fn the_real_case_is_reported_in_the_new_file() {
    let base = "use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize)]
pub enum TraceRow<'a> {
    /// A thread allocated memory.
    AllocationCounters {
        ts: u64,
        thread_id: u64,
    },
    /// A periodic memory sample.
    MemorySample {
        /// Timestamp
        ts: u64,
        /// Memory usage in bytes
        memory: u64,
    },
    #[serde(borrow)]
    Record { values: Vec<&'a str> },
}
";
    let old = "        memory: u64,\n";
    let new = "        memory: u64,\n        /// Active worker threads\n        active_worker_threads: u64,\n";
    let tracing = File {
        path: "turbopack/crates/turbopack-trace-utils/src/tracing.rs",
        literal: base.into(),
        ..grown(base, old, new, "")
    };
    let size = "turbopack/crates/turbopack-trace-size/src/lib.rs";
    let literal = "pub fn size() {}

#[cfg(test)]
mod tests {
    use turbopack_trace_utils::tracing::{TraceRow, TraceValue};

    use super::*;

    #[test]
    fn sizes() {
        let rows = vec![
            TraceRow::AllocationCounters { ts: 1, thread_id: 2 },
            // A sample.
            TraceRow::MemorySample {
                ts: 3, // when
                memory: 1 << 30,
            },
        ];
        check(rows);
    }
}
";
    let added = File {
        path: size,
        base: String::new(),
        shape: String::new(),
        literal: literal.into(),
    };
    let files = [tracing, added];
    assert_found("next.js", &files, &[(size, "TraceRow::MemorySample")]);
    let [(.., message)] = &findings("next.js", &files, MergeSide::Ours)[..] else {
        panic!("one finding");
    };
    assert_eq!(
        message,
        "ours added field `active_worker_threads` to `TraceRow::MemorySample`, but theirs added \
         1 `TraceRow::MemorySample` literal written for the old fields that the merge kept"
    );
}

#[test]
fn a_literal_for_the_old_fields_is_reported() {
    let test_mod = |inner: &str| {
        vec![file(&format!(
            "\nmod t {{\n    {inner}\n    fn t() {{\n        f(E::V {{ a: 1 }});\n    }}\n}}\n"
        ))]
    };
    let generic = |added: &str| {
        let base = BASE.replace("enum E {", "enum E<'a> {\n    X(&'a u8),");
        vec![grown(&base, OLD, NEW, added)]
    };
    flagged(
        "x.rs",
        vec![
            ("plain", body("f(E::V { a: 1 });")),
            ("shorthand", body("f(E::V { a });")),
            ("vec!", body("f(vec![E::V { a: 1 }]);")),
            ("vec! shorthand", body("f(vec![E::V { a, }, E::U]);")),
            ("vec! repeated", body("f(vec![E::V { a: g(1, 2) }; 3]);")),
            ("vec! in parentheses", body("f(vec!(E::W { a: 1 }, E::V { a: 1 }));")),
            (
                "Self",
                vec![file("\nimpl E {\n    fn n() -> Self {\n        Self::V { a: 1 }\n    }\n}\n")],
            ),
            (
                "Self in vec!",
                vec![file("\nimpl E {\n    fn n() -> Vec<Self> {\n        vec![Self::V { a: 1 }]\n    }\n}\n")],
            ),
            (
                "Self in a generic enum's trait impl",
                generic("\nimpl<'a> T for E<'a> {\n    type Error = u8;\n    fn n() -> Self {\n        Self::V { a: 1 }\n    }\n}\n"),
            ),
            ("use super::*", test_mod("use super::*;")),
            ("use super::E", test_mod("use super::E;")),
            ("use E::V", body("use E::V;\n    f(V { a: 1 });")),
            (
                "removed field",
                vec![grown(
                    &BASE.replace(OLD, NEW),
                    NEW,
                    OLD,
                    &func("f(E::V { a: 1, b: 2 });"),
                )],
            ),
            (
                "a field named like a keyword token",
                vec![grown(
                    &BASE.replace(OLD, "    V { default: u8, str: u8 },\n"),
                    "str: u8 }",
                    "str: u8, b: u8 }",
                    &func("f(vec![E::V { default: 1, str }]);"),
                )],
            ),
            (
                "empty braces",
                vec![grown(
                    &BASE.replace(OLD, "    V {},\n"),
                    "    V {},\n",
                    OLD,
                    &func("f(E::V {});"),
                )],
            ),
        ],
    );
}

#[test]
fn a_literal_in_another_file_is_reported_there() {
    flagged(
        "src/n.rs",
        vec![
            ("written path", two_files("", "f(crate::m::E::V { a: 1 });")),
            ("vec! path", two_files("", "f(vec![crate::m::E::V { a: 1 }]);")),
            ("use E", two_files("use crate::m::E;\n", "f(E::V { a: 1 });")),
            ("use as", two_files("use crate::m::E as F;\n", "f(F::V { a: 1 });")),
            ("use module", two_files("use crate::m;\n", "f(m::E::V { a: 1 });")),
            ("use variant", two_files("use crate::m::E::V;\n", "f(V { a: 1 });")),
            (
                "use variant as",
                two_files("use crate::m::E::V as X;\n", "f(X { a: 1 });"),
            ),
            ("glob", two_files("use crate::m::*;\n", "f(E::V { a: 1 });")),
            ("use in the function", two_files("", "use crate::m::E;\n    f(E::V { a: 1 });")),
        ],
    );
    let mut files = two_files("use crate::E;\n", "f(E::V { a: 1 });");
    files.push(same("src/lib.rs", "mod m;\nmod n;\npub use m::E;\n"));
    assert_found("re-export", &files, &[("src/n.rs", "E::V")]);
}

#[test]
fn a_literal_that_compiles_or_is_unclear_is_not_reported() {
    silent(vec![
        ("..base", body("f(E::V { a: 1, ..g() });")),
        ("..base in vec!", body("f(vec![E::V { a: 1, ..g() }]);")),
        ("has the field", body("f(vec![E::V { a: 1, b: 2 }]);")),
        // Without the `..` it is `check_pattern_rust.rs` that has them.
        ("match", body("match e {\n        E::V { a, .. } => f(a),\n        _ => {}\n    }")),
        ("if let", body("if let E::V { a, .. } = e {\n        f(a);\n    }")),
        ("let else", body("let E::V { a, .. } = e else { return };\n    f(a);")),
        ("matches!", body("f(matches!(e, E::V { a, .. }));")),
        ("another macro", body("f(smallvec![E::V { a: 1 }]);")),
        ("closure parameters", body("f(vec![|x, E::V { a }, y| a]);")),
        ("deeper in vec!", body("f(vec![g(E::V { a: 1 })]);")),
        ("type arguments in vec!", body("f(vec![E::V { a: g::<A, B>() }]);")),
        ("#[cfg] initializer", body("f(E::V { a: 1, #[cfg(unix)] b: 2 });")),
        (
            "#[cfg] initializer in vec!",
            body("f(vec![E::V { a: 1, #[cfg(unix)] b: 2 }]);"),
        ),
        ("empty vec!", body("f(vec![]);")),
        ("other variant", body("f(vec![E::W { a: 1 }, E::T(1), E::U]);")),
    ]);
}

#[test]
fn an_unclear_or_unkept_shape_is_not_reported() {
    let lit = func("f(E::V { a: 1 });");
    let grow = |old: &str, new: &str, added: &str| vec![grown(&BASE.replace(OLD, old), old, new, added)];
    let mut both = file(&lit);
    both.literal = both.literal.replace("    U,\n", "    U,\n    Y,\n");
    let mut same_variant = file(&lit);
    same_variant.literal = same_variant.literal.replace(OLD, NEW);
    let mut undone = file(&lit);
    undone.shape = undone.base.clone();
    silent(vec![
        ("tuple", grow("    V(u8),\n", "    V(u8, u8),\n", &func("f(E::V { 0: 1 });"))),
        ("unit", grow("    V,\n", OLD, &func("f(E::V {});"))),
        (
            "#[cfg] field",
            grow(OLD, "    V { a: u8, #[cfg(unix)] b: u8 },\n", &lit),
        ),
        (
            "#[cfg] variant",
            grow(
                "    #[cfg(unix)]\n    V { a: u8 },\n",
                "    #[cfg(unix)]\n    V { a: u8, b: u8 },\n",
                &lit,
            ),
        ),
        (
            "#[cfg] enum",
            vec![grown(&format!("#[cfg(unix)]\n// Unix.\n{BASE}"), OLD, NEW, &lit)],
        ),
        ("both sides changed it", vec![same_variant]),
        ("no side changed it", vec![undone]),
        (
            "another variant changed",
            vec![grown(BASE, "W { a: u8 }", "W { a: u8, b: u8 }", &lit)],
        ),
    ]);
    // The other side changed another variant.
    flagged("x.rs", vec![("both sides changed the enum", vec![both])]);
}

/// The merge was resolved to the old variant, or the literal corrected.
#[test]
fn a_resolved_merge_is_not_reported() {
    let f = file(&func("f(E::V { a: 1 });"));
    let fixed = f.shape.clone() + &func("f(E::V { a: 1, b: 2 });");
    let broken = f.shape.clone() + &func("f(E::V { a: 1 });");
    for (merged, count) in [(&f.literal, 0), (&fixed, 0), (&broken, 1)] {
        for (ours, theirs) in [(&f.shape, &f.literal), (&f.literal, &f.shape)] {
            let found = check_merge(&[FileVersions {
                path: f.path,
                base: &f.base,
                ours,
                theirs,
                merged,
            }]);
            assert_eq!(found.len(), count, "{found:?}\n{merged}");
        }
    }
}

#[test]
fn an_enum_or_struct_of_another_path_is_not_reported() {
    let lit = "f(E::V { a: 1 });";
    let with = |path, text: &str| {
        let mut files = two_files("use crate::k::E;\n", lit);
        files.push(same(path, text));
        files
    };
    // `mod tracing` of the crate's root, and the external crate's enum.
    let mut external = file("");
    external.path = "src/tracing.rs";
    let external = |head: &str, text: &str| {
        vec![
            File { base: external.base.clone(), shape: external.shape.clone(), literal: external.literal.clone(), ..external },
            adds("src/a/n.rs", head, &func(text)),
        ]
    };
    let strukt = "struct V {\n    a: u8,\n}\n\nfn pad() {\n    one();\n}\n";
    let grow_struct = |added: &str| {
        grown(strukt, "    a: u8,\n", "    a: u8,\n    b: u8,\n", added)
    };
    silent(vec![
        ("same name in another module", with("src/k.rs", BASE)),
        ("module outside the merge", two_files("use crate::k::E;\n", lit)),
        ("other crate", two_files("use other::E;\n", lit)),
        ("no import", two_files("", lit)),
        ("no import in vec!", two_files("", "f(vec![E::V { a: 1 }]);")),
        ("external crate", external("use tracing::E;\n", lit)),
        ("external crate's path", external("", "f(tracing::E::V { a: 1 });")),
        (
            "a type alias over a glob",
            two_files("use crate::m::*;\ntype E = other::E;\n", lit),
        ),
        (
            "a type alias in the function",
            body("type E = other::E;\n    f(E::V { a: 1 });"),
        ),
        ("a glob in the function", body("use other::*;\n    f(E::V { a: 1 });")),
        ("variants by glob", body("use E::*;\n    f(V { a: 1 });")),
        ("bare name", body("f(V { a: 1 });")),
        (
            "a use in the function over the module's",
            two_files("use crate::m::E;\n", "use other::E;\n    f(E::V { a: 1 });"),
        ),
        (
            "two uses under #[cfg]",
            two_files(
                "#[cfg(unix)]\nuse crate::m::E;\n#[cfg(windows)]\nuse other::E;\n",
                lit,
            ),
        ),
        (
            "a re-export under #[cfg]",
            {
                let mut files = two_files("use crate::E;\n", lit);
                files.push(same(
                    "src/lib.rs",
                    "#[cfg(unix)]\npub use m::E;\n#[cfg(windows)]\npub use other::E;\n",
                ));
                files
            },
        ),
        (
            "another function's use",
            two_files("fn g() {\n    use crate::m::E;\n}\n", lit),
        ),
        (
            "Self of another type",
            vec![file("\nimpl T for F {\n    fn n() {\n        f(Self::V { a: 1 });\n    }\n}\n")],
        ),
        (
            "Self in a trait",
            vec![file("\ntrait T {\n    fn n() {\n        f(Self::V { a: 1 });\n    }\n}\n")],
        ),
        (
            "an enum in a function",
            vec![grown(
                &format!("fn g() {{\n{BASE}}}\n"),
                OLD,
                NEW,
                &func(lit),
            )],
        ),
        ("a struct V, an enum of the merge", {
            vec![grow_struct(&func(lit)), same("y.rs", BASE)]
        }),
        ("a struct V, an enum outside the merge", vec![grow_struct(&func(lit))]),
        ("a struct V in vec!", vec![grow_struct(&func("f(vec![m::V { a: 1 }]);"))]),
        ("an enum's V, a struct literal", {
            let mut files = body("f(V { a: 1 });");
            files.push(same("y.rs", strukt));
            files
        }),
    ]);
}
