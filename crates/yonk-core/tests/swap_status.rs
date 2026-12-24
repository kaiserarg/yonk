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

/// A suite with a case `t` whose body is `body`.
fn suite(name: &str, body: &[&str]) -> String {
    let body: String = body.iter().map(|l| format!("    {l};\n")).collect();
    format!("describe('{name}', function(){{\n  it('t', function(){{\n{body}  }})\n}})\n")
}

/// A new suite shares a case's name with a deleted one, but none of its
/// code: it is no renamed copy, so git's clean merge stands (bead yonk-7k9ki).
#[test]
fn an_unrelated_suite_added_beside_a_deleted_one_stays_clean() {
    let u0 = suite("u0", &["v0x0", "v0x1", "v0x2"]);
    let u1 = suite("u1", &["v1x0", "v1x1", "v1x2"]);
    let u2 = suite("u2", &["v2x0", "v2x1", "v2x2"]);
    let u3 = suite("u3", &["v3x0", "v3x1", "v3x2"]);
    let new = suite("new_t0", &["n_t0", "m_t0"]);
    let renamed = u2.replace("'u2'", "'u2_t'");
    let base = [&*u0, &u1, &u2, &u3].join("\n");
    let a = [&*u0, &u1, &u2].join("\n");
    let b = [&*u0, &new, &u1, &renamed].join("\n");
    for got in merge("x.js", [&base, &a, &b]) {
        assert_eq!(got.as_deref(), Some(&*b));
    }
}

/// The edited copy of a deleted block's member still conflicts when the
/// block it moved to has a new name and shares no whole line with it.
#[test]
fn an_edited_copy_of_a_deleted_blocks_member_conflicts() {
    for lang in &LANGS {
        for sep in SEPS {
            let c = lang.container;
            let g1 = (lang.def)("g1");
            let base = [&*c("K1", &[]), &g1, &c("K2", &["m1"])].join(sep);
            let a = [&*c("K1", &[]), &g1].join(sep);
            let b = [&*edited(&c("b1", &["m1"]), "m1"), &g1].join(sep);
            assert_conflict(lang.path, [&base, &a, &b]);
        }
    }
}

/// The same when the edit leaves the bodies no word in common, right beside
/// an empty block: git conflicts, and the delete must not be dropped.
#[test]
fn a_rewritten_copy_of_a_deleted_blocks_member_conflicts() {
    for lang in &LANGS {
        for sep in SEPS {
            for new in ["newApi();", "newApi();\n    log(done);"] {
                let c = lang.container;
                let with = |k: &str, call: &str| {
                    let file = c(k, &["m1"]);
                    assert!(file.contains("run(m1_b);"), "{file}");
                    file.replace("run(m1_b);", call)
                };
                let empty = c("K1", &[]);
                let base = [&*empty, &with("K2", "oldApi();")].join(sep);
                assert_conflict(lang.path, [&base, &empty, &with("b1", new)]);
            }
        }
    }
}

/// The same with the shared code on the member's header line only.
#[test]
fn a_rewritten_copy_with_its_code_on_the_header_line_conflicts() {
    // A container's opener, and the member's header line and closer.
    for (path, open, header, close) in [
        ("x.ts", "class", "total = (rows) => sum(rows,", ");"),
        ("x.ts", "class", "flush(queue: Job[]): void { start(queue,", "); }"),
        ("X.java", "class", "int total(int rows) { return sum(rows,", "); }"),
        ("x.rs", "impl", "fn total(rows: u8) -> u8 { sum(rows,", ") }"),
    ] {
        for sep in SEPS {
            let with = |k: &str, arg: &str| {
                format!("{open} {k} {{\n  {header}\n    {arg}\n  {close}\n}}\n")
            };
            let empty = format!("{open} K1 {{\n}}\n");
            let base = [&*empty, &with("K2", "0")].join(sep);
            assert_conflict(path, [&base, &empty, &with("b1", "1")]);
        }
    }
}

/// Both sides replace one block, each with a new one: git conflicts, so the
/// members of neither are taken as unrelated additions.
#[test]
fn a_block_both_sides_replaced_conflicts() {
    for lang in &LANGS {
        for sep in SEPS {
            let c = lang.container;
            let empty = c("K1", &[]);
            for old in [&[][..], &["m1"]] {
                let base = [&*empty, &c("K2", old)].join(sep);
                let a = [&*empty, &c("a1", &["a2"])].join(sep);
                let b = [&*empty, &c("b1", &["b2"])].join(sep);
                assert_conflict(lang.path, [&base, &a, &b]);
            }
        }
    }
}
