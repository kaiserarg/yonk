//! Swapping ours and theirs must not turn a conflict into a clean merge
//! (bead yonk-y2rvp): a block replaced, renamed or extended beside a deleted
//! neighbour or added definitions has one status in both side orders.
use std::collections::BTreeMap;
use std::path::Path;
use yonk_core::{
    merge::MergeOptions, merge_files, parse::parse_entities, EntityKind, Language, MergeOutcome,
};

/// The merge in both side orders: the clean text, or `None` for a conflict.
fn merge(path: &str, [base, a, b]: [&str; 3]) -> [Option<String>; 2] {
    [[a, b], [b, a]].map(|[ours, theirs]| {
        let opts = MergeOptions::default();
        match merge_files(Path::new(path), base, ours, theirs, &opts).unwrap() {
            MergeOutcome::Clean(text) => Some(text),
            MergeOutcome::Conflict { .. } => None,
        }
    })
}

/// Every definition by its scoped name (`K0.m1`), with how often it occurs.
fn defs(path: &str, text: &str) -> BTreeMap<String, usize> {
    let lang = Language::from_path(Path::new(path)).unwrap();
    let mut out = BTreeMap::new();
    for e in parse_entities(lang, text).unwrap_or_else(|e| panic!("{e:?}\n{text}")) {
        if e.kind != EntityKind::Interstitial {
            let name = e.name.split('#').next().unwrap_or_default().to_owned();
            *out.entry(name).or_default() += 1;
        }
    }
    out
}

fn expected(names: &[&str]) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    for n in names {
        *out.entry((*n).to_owned()).or_default() += 1;
    }
    out
}

/// Both orders are clean and hold exactly the definitions `names`.
fn assert_defs(path: &str, v: [&str; 3], names: &[&str]) -> [String; 2] {
    let [base, a, b] = v;
    let mut order = 0;
    merge(path, v).map(|got| {
        order += 1;
        let got = got.unwrap_or_else(|| {
            panic!("{path}, order {order}: conflict\n--- base\n{base}--- a\n{a}--- b\n{b}")
        });
        assert_eq!(
            defs(path, &got),
            expected(names),
            "{path}, order {order}\n{got}"
        );
        got
    })
}

fn assert_conflict(path: &str, [base, a, b]: [&str; 3]) {
    assert_eq!(
        merge(path, [base, a, b]),
        [None, None],
        "{path}\n--- base\n{base}--- a\n{a}--- b\n{b}"
    );
}

fn ts_fn(n: &str) -> String {
    format!("function {n}() {{\n  run({n}_o);\n}}\n")
}

fn rust_fn(n: &str) -> String {
    format!("fn {n}() {{\n  run({n}_b);\n}}\n")
}

fn rust_impl(k: &str, members: &[&str]) -> String {
    let m: String = members
        .iter()
        .map(|n| format!("  fn {n}() {{\n    run({n}_b);\n  }}\n"))
        .collect();
    format!("impl {k} {{\n{m}}}\n")
}

fn java_class(k: &str, members: &[&str]) -> String {
    let m: String = members
        .iter()
        .map(|n| format!("  void {n}() {{\n    run({n}_b);\n  }}\n"))
        .collect();
    format!("class {k} {{\n{m}}}\n")
}

fn ts_class(k: &str, members: &[&str]) -> String {
    java_class(k, members).replace("  void ", "  ")
}

/// How a language writes a container, and the definitions `no` and `nq`
/// added around it.
struct Lang {
    path: &'static str,
    container: fn(&str, &[&str]) -> String,
    def: fn(&str) -> String,
    /// The names `no` and `nq` define.
    added: &'static [&'static str],
}

const LANGS: [Lang; 3] = [
    Lang {
        path: "x.ts",
        container: ts_class,
        def: ts_fn,
        added: &["no", "nq"],
    },
    Lang {
        path: "X.java",
        container: java_class,
        def: |n| java_class(n, &[&format!("f{n}")]),
        added: &["no", "no.fno", "nq", "nq.fnq"],
    },
    Lang {
        path: "x.rs",
        container: rust_impl,
        def: rust_fn,
        added: &["no", "nq"],
    },
];

const SEPS: [&str; 2] = ["", "\n"];

#[test]
fn ts_both_sides_extend_an_empty_class_beside_a_deleted_one() {
    for sep in SEPS {
        let k1 = ts_class("K1", &[]);
        let base = [ts_class("K0", &[]), k1.clone()].join(sep);
        let a = ts_class("K0", &["no"]);
        let b = [ts_class("K0", &["nt", "nu"]), k1].join(sep);
        let names = ["K0", "K0.no", "K0.nt", "K0.nu"];
        let [ab, ba] = assert_defs("x.ts", [&base, &a, &b], &names);
        // Ours' additions come first.
        let at = |text: &str, name: &str| text.find(&format!("  {name}()")).unwrap();
        assert!(at(&ab, "no") < at(&ab, "nt"), "{ab}");
        assert!(at(&ba, "nu") < at(&ba, "no"), "{ba}");
    }
}

#[test]
fn rust_member_replaced_beside_an_added_one() {
    for sep in SEPS {
        let base = rust_impl("K1", &["m1"]);
        let a = [rust_impl("K1", &["no", "m1"]), rust_fn("nq")].join(sep);
        let b = rust_impl("K1", &["nt"]);
        let names = ["K1", "K1.no", "K1.nt", "nq"];
        assert_defs("x.rs", [&base, &a, &b], &names);
    }
}

/// The same with the replaced member edited: the edit is not dropped.
#[test]
fn rust_edited_member_replaced_beside_an_added_one() {
    for sep in SEPS {
        let base = rust_impl("K1", &["m1"]);
        let a = [rust_impl("K1", &["no", "m1"]), rust_fn("nq")].join(sep);
        let a = a.replace("run(m1_b)", "run(m1_edited)");
        assert_conflict("x.rs", [&base, &a, &rust_impl("K1", &["nt"])]);
    }
}

/// One side adds a definition before and after a block with `kept` members;
/// the other renames the block and adds a member.
fn renamed_between_additions(kept: &[&str]) {
    for lang in &LANGS {
        for sep in SEPS {
            let (no, nq) = ((lang.def)("no"), (lang.def)("nq"));
            let base = (lang.container)("K0", kept);
            let a = [&*no, &base, &nq].join(sep);
            let members = [kept, &["fnu"]].concat();
            let b = (lang.container)("nu", &members);
            let want = [&*no, &b, &nq].join(sep);
            let scoped: Vec<String> = members.iter().map(|m| format!("nu.{m}")).collect();
            let mut names = lang.added.to_vec();
            names.push("nu");
            names.extend(scoped.iter().map(String::as_str));
            for got in assert_defs(lang.path, [&base, &a, &b], &names) {
                assert_eq!(got, want, "{}", lang.path);
            }
        }
    }
}

#[test]
fn empty_block_replaced_between_added_definitions() {
    renamed_between_additions(&[]);
}

#[test]
fn block_renamed_and_extended_between_added_definitions() {
    renamed_between_additions(&["m1"]);
}

/// The member added to the replaced block never lands in its replacement.
#[test]
fn a_member_added_to_a_replaced_block_conflicts() {
    for lang in &LANGS {
        for sep in SEPS {
            let (no, nq) = ((lang.def)("no"), (lang.def)("nq"));
            let base = (lang.container)("K0", &[]);
            let a = [&*no, &(lang.container)("K0", &["x"]), &nq].join(sep);
            let b = (lang.container)("nu", &["fnu"]);
            assert_conflict(lang.path, [&base, &a, &b]);
        }
    }
}
