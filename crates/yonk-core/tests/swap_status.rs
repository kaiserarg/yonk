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

/// `file` with every edited member's call changed.
fn edited(file: &str, member: &str) -> String {
    let call = format!("run({member}_b)");
    assert!(file.contains(&call), "{file}");
    file.replace(&call, &format!("run({member}_edited)"))
}

/// One side deletes a member, the other edits it and renames its container:
/// the edited copy is no new member, so the delete is not dropped.
#[test]
fn a_deleted_member_edited_in_a_renamed_block_conflicts() {
    for lang in &LANGS {
        for sep in SEPS {
            let c = lang.container;
            let base = c("K0", &["m1"]);
            let b = edited(&c("b1", &["m1"]), "m1");
            assert_conflict(lang.path, [&base, &c("K0", &[]), &b]);

            // With a member both keep, and changes after the block.
            let base = [c("K0", &["m1", "m2"]), (lang.def)("g1")].join(sep);
            let a = [c("K0", &["m1"]), (lang.def)("g1"), (lang.def)("a1")].join(sep);
            let b = edited(&c("b1", &["m1", "m2"]), "m2");
            assert_conflict(lang.path, [&base, &a, &b]);
        }
    }
}

/// The same when the matcher can pair the renamed block with an emptier one:
/// the other side deleted the block it was renamed from.
#[test]
fn a_deleted_block_renamed_and_extended_conflicts() {
    for lang in &LANGS {
        for sep in SEPS {
            let c = lang.container;
            let base = [c("K1", &[]), c("K2", &["m1", "m2"])].join(sep);
            let b = c("b1", &["new", "m1", "m2"]);
            assert_conflict(lang.path, [&base, &c("K1", &[]), &b]);
            let b = edited(&c("b1", &["m1", "m2"]), "m1");
            assert_conflict(lang.path, [&base, &c("K1", &[]), &b]);
        }
    }
}

/// A member added to one of two adjacent blocks the other side replaced
/// belongs in neither replacement.
#[test]
fn a_member_added_to_one_of_two_replaced_blocks_conflicts() {
    for lang in &LANGS {
        for sep in SEPS {
            let c = lang.container;
            let base = [c("K1", &[]), c("K2", &["m3"])].join(sep);
            for (k1, k2) in [(&[][..], &["m3", "a2"][..]), (&["a2"], &["m3"])] {
                let a = [c("K1", k1), c("K2", k2)].join(sep);
                for b in [
                    [c("b2", &["b3"]), c("b1", &[])],
                    [c("b1", &[]), c("b2", &["b3"])],
                ] {
                    assert_conflict(lang.path, [&base, &a, &b.join(sep)]);
                }
            }
        }
    }
}

/// An empty block has nothing but its name, so renaming it replaces it.
#[test]
fn a_member_added_to_a_renamed_empty_block_conflicts() {
    for lang in &LANGS {
        let c = lang.container;
        assert_conflict(
            lang.path,
            [&c("K0", &[]), &c("K0", &["x"]), &c("nu", &[])],
        );
    }
}

/// A block that keeps a member is renamed, not replaced: a member the other
/// side added away from the header follows it.
#[test]
fn a_member_added_to_a_renamed_block_follows_it() {
    for lang in &LANGS {
        let c = lang.container;
        let v = [
            c("K0", &["m1", "m2"]),
            c("K0", &["m1", "m2", "x"]),
            c("nu", &["m1", "m2"]),
        ];
        let mut names = vec!["nu", "nu.m1", "nu.m2", "nu.x"];
        names.sort_unstable();
        assert_defs(lang.path, [&v[0], &v[1], &v[2]], &names);
    }
}

/// Git's line merge was already right here: both orders keep it.
#[test]
fn java_classes_appended_beside_a_deleted_one_stay_clean() {
    let c = java_class;
    let sep = "\n";
    let base = [c("K0", &[]), c("K1", &["m1", "m2"]), c("K2", &[])].join(sep);
    let a = [
        c("K0", &[]),
        c("K2", &[]),
        c("a3", &["fa3"]),
        c("a1", &["a2"]),
    ]
    .join(sep);
    let b = [
        c("K0", &["b1"]),
        c("K1", &["m1", "m2"]),
        c("K2", &["b3"]),
        c("b2", &["fb2"]),
    ]
    .join(sep);
    let names = [
        "K0", "K0.b1", "K2", "K2.b3", "a1", "a1.a2", "a3", "a3.fa3", "b2", "b2.fb2",
    ];
    assert_defs("X.java", [&base, &a, &b], &names);
}

/// The same with an unrelated empty block added before the renamed one.
#[test]
fn a_member_follows_a_block_renamed_beside_a_new_one() {
    let base = ts_class("K4", &["m2", "m3"]);
    let a = edited(&ts_class("K4", &["m2", "a22", "m3", "a23"]), "m2");
    let b = [ts_class("b25", &[]), ts_class("b24", &["m2", "m3"])].join("\n");
    let names = ["b24", "b24.a22", "b24.a23", "b24.m2", "b24.m3", "b25"];
    assert_defs("x.ts", [&base, &a, &b], &names);
}

/// The edited copy of a deleted member can sit in a second new block.
#[test]
fn a_deleted_member_edited_in_a_second_new_block_conflicts() {
    for sep in SEPS {
        let base = rust_impl("K3", &["m2"]);
        let a21 = edited(&rust_impl("a21", &["m2"]), "m2");
        let a = [rust_impl("a23", &["fa230"]), a21].join(sep);
        let b = [
            rust_impl("K3", &[]),
            rust_impl("b25", &[]),
            rust_fn("b26"),
        ]
        .join(sep);
        assert_conflict("x.rs", [&base, &a, &b]);
    }
}

/// A mocha suite `describe(name)` with one case `it('t')`.
fn suite(name: &str, body: &[&str]) -> String {
    let body: String = body.iter().map(|l| format!("    {l};\n")).collect();
    format!("describe('{name}', function(){{\n  it('t', function(){{\n{body}  }})\n}})\n")
}

/// Both sides delete suite `u3`; one also adds a suite with the body `added`
/// after `u0` and renames `u2`.
fn suites_beside_a_deleted_one(added: &[&str]) -> [String; 3] {
    let u = |i: usize, name: &str| {
        let body = [0, 1, 2].map(|j| format!("v{i}x{j}"));
        suite(name, &body.each_ref().map(|l| &**l))
    };
    let base = [u(0, "u0"), u(1, "u1"), u(2, "u2"), u(3, "u3")].join("\n");
    let a = [u(0, "u0"), u(1, "u1"), u(2, "u2")].join("\n");
    let b = [u(0, "u0"), suite("new", added), u(1, "u1"), u(2, "u2_b")].join("\n");
    [base, a, b]
}

/// A new suite whose `it('t')` only shares its title with the deleted
/// suite's is no copy of it (bead yonk-kmqh6).
#[test]
fn a_new_suite_beside_one_both_sides_deleted_stays_clean() {
    let [base, a, b] = suites_beside_a_deleted_one(&["n0", "n1"]);
    let want = defs("x.js", &b);
    assert_eq!(want.values().sum::<usize>(), 8, "{want:?}");
    let names: Vec<&str> = want.keys().map(|n| &**n).collect();
    for got in assert_defs("x.js", [&base, &a, &b], &names) {
        for (text, n) in [("'new'", 1), ("'u2_b'", 1), ("'u2'", 0), ("'u3'", 0)] {
            assert_eq!(got.matches(text).count(), n, "{text}\n{got}");
        }
    }
}

/// An edited copy of the deleted suite's case is the deleted code coming
/// back: one line kept is enough to tell, and so is a body of one line,
/// where an edit leaves nothing to compare.
#[test]
fn a_new_suite_holding_a_deleted_case_edited_conflicts() {
    for added in [
        &["v3x0", "e1", "e2"][..],
        &["e0", "e1", "e2", "v3x2"],
        &["v3x0_edited"],
        &[],
    ] {
        let [base, a, b] = suites_beside_a_deleted_one(added);
        assert_conflict("x.js", [&base, &a, &b]);
    }
}

/// The same for a renamed block whose only member was edited, when the
/// matcher pairs the new block with an empty one.
#[test]
fn a_deleted_block_renamed_with_its_one_line_member_edited_conflicts() {
    for lang in &LANGS {
        for sep in SEPS {
            let c = lang.container;
            let base = [c("K1", &[]), c("K2", &["m1"])].join(sep);
            let b = edited(&c("b1", &["m1"]), "m1");
            assert_conflict(lang.path, [&base, &c("K1", &[]), &b]);
        }
    }
}

/// The same with every line of a longer member edited: no line shows the copy,
/// but git conflicts, so the deletion must not be dropped (bead yonk-kmqh6).
#[test]
fn a_deleted_block_renamed_with_every_line_of_a_member_edited_conflicts() {
    // `n` lines, none of them the same for another `tag`.
    let body = |tag: &str, n: usize| -> String {
        (0..n).map(|i| format!("    run({tag}{i});\n")).collect()
    };
    for lang in &LANGS {
        for sep in SEPS {
            for n in [2, 3, 5] {
                for members in [&["m1"][..], &["m1", "m2"]] {
                    let block = |name: &str, tag: &str| {
                        members
                            .iter()
                            .fold((lang.container)(name, members), |text, m| {
                                let line = format!("    run({m}_b);\n");
                                assert!(text.contains(&line), "{text}");
                                text.replace(&line, &body(&format!("{m}_{tag}"), n))
                            })
                    };
                    let empty = (lang.container)("K1", &[]);
                    let old = block("K2", "old");
                    let new = block("b1", "new");
                    for base in [[&*empty, &*old], [&*old, &*empty]] {
                        assert_conflict(lang.path, [&base.join(sep), &empty, &new]);
                    }
                }
            }
        }
    }
}

/// The same as real code: a local renamed and an `await` added.
#[test]
fn a_deleted_class_renamed_with_its_local_renamed_conflicts() {
    let empty = "class Empty {\n}\n";
    let class = |name: &str, var: &str, call: &str| {
        format!(
            "class {name} {{\n  load(req) {{\n    const {var} = {call}db.get(req.id);\n    \
             return {var}.value;\n  }}\n}}\n"
        )
    };
    let base = format!("{empty}\n{}", class("Cache", "row", ""));
    assert_conflict("x.ts", [&base, empty, &class("Store", "item", "await ")]);
}
