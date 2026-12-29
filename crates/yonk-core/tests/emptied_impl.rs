//! A definition one side adds after a block, when the other side deletes the
//! definition that followed the block: never clean with the new definition
//! inside the block (bead yonk-tksjh).
//!
//! The block's closer goes forward into the unit after the block, so
//! deleting that unit moves the closer to another one on that side only.
use std::path::Path;
use yonk_core::{
    merge::MergeOptions, merge_files, parse::parse_entities, EntityKind, Language, MergeOutcome,
};

/// How a language writes the shapes below.
struct Lang {
    path: &'static str,
    /// Openers of the block `K0`.
    openers: &'static [&'static str],
    /// Another empty block.
    other: &'static str,
    /// A top-level definition.
    def: fn(&str) -> String,
    /// A member of the block opened by the opener.
    member: fn(&str, &str) -> String,
}

fn rust_def(n: &str) -> String {
    format!("fn {n}() {{\n  run({n}_b);\n}}\n")
}

fn rust_member(opener: &str, n: &str) -> String {
    if opener.starts_with("enum") {
        format!("  {n},\n")
    } else {
        format!("  fn {n}() {{\n    run({n}_b);\n  }}\n")
    }
}

const LANGS: [Lang; 3] = [
    Lang {
        path: "x.rs",
        openers: &["impl K0 {", "mod K0 {", "trait K0 {", "enum K0 {"],
        other: "impl K2 {\n}\n",
        def: rust_def,
        member: rust_member,
    },
    Lang {
        path: "x.ts",
        openers: &["class K0 {"],
        other: "class K2 {\n}\n",
        def: |n| format!("function {n}() {{\n  run({n}_b);\n}}\n"),
        member: |_, n| format!("  {n}() {{\n    run({n}_b);\n  }}\n"),
    },
    Lang {
        path: "X.java",
        openers: &["class K0 {"],
        other: "class K2 {\n}\n",
        def: |n| format!("class {n} {{\n  void f{n}() {{\n    run({n}_b);\n  }}\n}}\n"),
        member: |_, n| format!("  void {n}() {{\n    run({n}_b);\n  }}\n"),
    },
];

/// Merge in both side orders. A clean result holds each of `top` once at top
/// level, each of `inside` once in `K0`, and none of `gone`. Returns whether
/// each order was clean.
fn check(path: &str, v: [&str; 3], top: &[&str], inside: &[&str], gone: &[&str]) -> [bool; 2] {
    let lang = Language::from_path(Path::new(path)).unwrap();
    let [base, a, b] = v;
    [[a, b], [b, a]].map(|[ours, theirs]| {
        let out = merge_files(
            Path::new(path),
            base,
            ours,
            theirs,
            &MergeOptions::default(),
        )
        .unwrap();
        let MergeOutcome::Clean(text) = out else {
            return false;
        };
        let ctx = format!("--- ours\n{ours}\n--- theirs\n{theirs}\n--- merged\n{text}");
        let entities = parse_entities(lang, &text).unwrap_or_else(|e| panic!("{e:?}\n{ctx}"));
        let count = |f: &dyn Fn(&str) -> bool| {
            entities
                .iter()
                .filter(|e| e.kind != EntityKind::Interstitial && f(&e.name))
                .count()
        };
        for n in top {
            assert_eq!(count(&|e| e == *n), 1, "{n} at top level\n{ctx}");
            assert_eq!(count(&|e| e.ends_with(&format!(".{n}"))), 0, "{n}\n{ctx}");
        }
        for n in inside {
            assert_eq!(count(&|e| e == format!("K0.{n}")), 1, "{n} in K0\n{ctx}");
        }
        for n in gone {
            assert!(!text.contains(&format!("run({n}_b)")), "{n} is back\n{ctx}");
        }
        true
    })
}

/// Builds a version from the members added to `K0` and the definitions
/// after it.
type Build<'a> = &'a dyn Fn(&[&str], &[&str]) -> String;

/// Every language and opener, with and without blank lines between items,
/// with and without a member in `K0`, and each thing that may follow `m1`.
fn shapes(mut f: impl FnMut(&Lang, Build)) {
    for lang in &LANGS {
        let m2 = (lang.def)("m2");
        for opener in lang.openers {
            for (sep, first) in [
                ("", None),
                ("\n", None),
                ("", Some("m0")),
                ("\n", Some("m0")),
            ] {
                for next in ["", lang.other, &m2] {
                    f(lang, &|members, defs| {
                        let mut k0 = format!("{opener}\n");
                        for m in first.iter().chain(members) {
                            k0.push_str(&(lang.member)(opener, m));
                        }
                        k0.push_str("}\n");
                        let mut items = vec![k0];
                        items.extend(defs.iter().map(|d| (lang.def)(d)));
                        items.extend((!next.is_empty()).then(|| next.to_owned()));
                        items.join(sep)
                    });
                }
            }
        }
    }
}

/// Case 1: one side adds `no` after `m1`, the other deletes `m1`.
#[test]
fn added_after_a_deleted_follower() {
    shapes(|lang, build| {
        let base = build(&[], &["m1"]);
        let add = build(&[], &["m1", "no"]);
        let del = build(&[], &[]);
        check(lang.path, [&base, &add, &del], &["no"], &[], &["m1"]);
    });
}

/// Case 2: the adding side also adds a member to the block.
#[test]
fn added_with_a_member_after_a_deleted_follower() {
    shapes(|lang, build| {
        let base = build(&[], &["m1"]);
        let add = build(&["nt"], &["m1", "nu"]);
        let del = build(&[], &[]);
        check(lang.path, [&base, &add, &del], &["nu"], &["nt"], &["m1"]);
    });
}

/// Nothing deleted: one side adds an empty block where the other adds a
/// definition. The new block's closer is in the unit after it, on that side
/// only.
#[test]
fn added_next_to_an_added_empty_block() {
    shapes(|lang, build| {
        let base = build(&[], &["m1"]);
        let block = format!("{}{base}", lang.other.replace("K2", "K3"));
        let def = format!("{}{base}", (lang.def)("no"));
        check(lang.path, [&base, &block, &def], &["no", "m1"], &[], &[]);
    });
}

/// Line endings, a missing final newline, repeated blocks, and a block one
/// side deletes, renames or writes on one line.
#[test]
fn other_layouts() {
    let (m1, no) = (rust_def("m1"), rust_def("no"));
    let k = "impl K0 {\n}\n";
    let k2 = "impl K2 {\n}\n";
    let base = format!("{k}{m1}{k2}");
    let add = format!("{k}{m1}{no}{k2}");
    let del = format!("{k}{k2}");
    let crlf = |s: &str| s.replace('\n', "\r\n");
    let bare = |s: &str| s.trim_end().to_owned();
    let cases = [
        [crlf(&base), crlf(&add), crlf(&del)],
        [bare(&base), bare(&add), bare(&del)],
        [
            bare(&format!("{k}{m1}")),
            bare(&format!("{k}{m1}{no}")),
            bare(k),
        ],
        // Two `impl K0` blocks.
        [
            format!("{k}{k}{m1}"),
            format!("{k}{k}{m1}{no}"),
            format!("{k}{k}"),
        ],
        // The block is deleted, renamed or on one line on one side.
        [base.clone(), add.clone(), k2.to_owned()],
        [base.clone(), add.clone(), format!("impl K9 {{\n}}\n{k2}")],
        [base.clone(), add.clone(), format!("impl K0 {{}}\n{k2}")],
        [base.clone(), format!("impl K0 {{}}\n{m1}{no}{k2}"), del],
    ];
    for [b, x, y] in &cases {
        check("x.rs", [b, x, y], &["no"], &[], &["m1"]);
    }
}

/// The versions, then the names at top level, in `K0` and gone.
type Control<'a> = ([&'a str; 3], &'a [&'a str], &'a [&'a str], &'a [&'a str]);

/// Merges without the hazard stay clean.
#[test]
fn controls_stay_clean() {
    shapes(|lang, build| {
        let base = build(&[], &["m1"]);
        let add = build(&[], &["m1", "no"]);
        let del = build(&[], &[]);
        let member = build(&["nt"], &["m1"]);
        let cases: [Control; 4] = [
            ([&base, &add, &base], &["m1", "no"], &[], &[]),
            ([&base, &del, &base], &[], &[], &["m1"]),
            ([&base, &member, &add], &["m1", "no"], &["nt"], &[]),
            ([&base, &member, &del], &[], &["nt"], &["m1"]),
        ];
        for (v, top, inside, gone) in cases {
            let clean = check(lang.path, v, top, inside, gone);
            assert_eq!(clean, [true; 2], "{}\n{}\n{}", lang.path, v[1], v[2]);
        }
    });
}
