//! An empty class or `impl` one side deletes, beside a definition the other
//! side adds (bead yonk-0qhx7): clean where git's line merge is clean and
//! right, and never clean with a definition lost, doubled or in the wrong
//! block.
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

/// Both orders are clean, with exactly `want`, which holds `names`.
fn assert_clean(path: &str, v: [&str; 3], want: &str, names: &[&str]) {
    assert_eq!(defs(path, want), expected(names), "{want}");
    for (i, got) in merge(path, v).into_iter().enumerate() {
        let got = got.unwrap_or_else(|| panic!("{path}, order {i}: conflict"));
        assert_eq!(got, want, "{path}, order {i}");
    }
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

#[test]
fn ts_empty_class_deleted_beside_a_replaced_one() {
    let base = "class K0 {\n}\nclass K1 {\n}\n";
    let no = ts_fn("no");
    let ours = format!("{no}class K1 {{\n}}\n");
    let theirs = "class K0 {\n}\n";
    assert_clean("x.ts", [base, &ours, theirs], &no, &["no"]);
}

#[test]
fn rust_empty_impl_deleted_beside_an_added_function() {
    let (first, last) = (
        rust_impl("K1", &["m1", "m2"]),
        rust_impl("K1", &["m3", "m4", "m5"]),
    );
    let (empty, no) = (rust_impl("K1", &[]), rust_fn("no"));
    let base = [&*first, &empty, &last].join("\n");
    let ours = [&*first, &no, &empty, &last].join("\n");
    let theirs = [&*first, &last].join("\n");
    let want = [&*first, &no, &last].join("\n");
    assert_clean(
        "x.rs",
        [&base, &ours, &theirs],
        &want,
        &[
            "K1", "K1", "K1.m1", "K1.m2", "K1.m3", "K1.m4", "K1.m5", "no",
        ],
    );
}

#[test]
fn java_empty_class_deleted_beside_an_added_class() {
    let base = java_class("K0", &["m1", "m2"]) + &java_class("K1", &[]);
    let no = java_class("no", &["fno"]);
    let ours = java_class("K0", &["m1", "m2", "nq"]) + &no + &java_class("K1", &[]);
    let nt = java_class("nt", &["fnt"]);
    let theirs = nt.clone() + &java_class("K0", &["m1", "m2"]);
    let want = nt + &java_class("K0", &["m1", "m2", "nq"]) + &no;
    assert_clean(
        "X.java",
        [&base, &ours, &theirs],
        &want,
        &[
            "K0", "K0.m1", "K0.m2", "K0.nq", "no", "no.fno", "nt", "nt.fnt",
        ],
    );
}

/// How a language writes the shapes below: its empty container `K1`, that
/// container with an edited header, a definition and a container.
struct Lang {
    path: &'static str,
    keyword: &'static str,
    edited_header: &'static str,
    def: fn(&str) -> String,
    container: fn(&str, &[&str]) -> String,
}

fn ts_class(k: &str, members: &[&str]) -> String {
    java_class(k, members).replace("  void ", "  ")
}

const LANGS: [Lang; 3] = [
    Lang {
        path: "x.ts",
        keyword: "class",
        edited_header: "class K1 extends X {",
        def: ts_fn,
        container: ts_class,
    },
    Lang {
        path: "X.java",
        keyword: "class",
        edited_header: "class K1 extends X {",
        def: |n| java_class(n, &[]).replace("{\n", "{\n  int x;\n"),
        container: java_class,
    },
    Lang {
        path: "x.rs",
        keyword: "impl",
        edited_header: "impl X for K1 {",
        def: rust_fn,
        container: rust_impl,
    },
];

/// Calls `f` with every language, separator and neighbours of `K1`: what
/// comes before it (nothing, an empty container, one with a member) and
/// after it (nothing, a definition, an empty container).
fn shapes(mut f: impl FnMut(&Lang, &str, Option<&[&str]>, &[String])) {
    for lang in &LANGS {
        for sep in ["", "\n"] {
            for before in [None, Some(&[][..]), Some(&["m0"][..])] {
                let (def, empty) = ((lang.def)("d2"), (lang.container)("K2", &[]));
                for after in [vec![], vec![def], vec![empty]] {
                    f(lang, sep, before, &after);
                }
            }
        }
    }
}

#[test]
fn a_change_to_the_deleted_container_stays_a_conflict() {
    shapes(|lang, sep, before, after| {
        let file = |k1: Option<String>| {
            let k0 = before.map(|m| (lang.container)("K0", m));
            let items: Vec<String> = k0.into_iter().chain(k1).chain(after.to_vec()).collect();
            items.join(sep)
        };
        let empty = (lang.container)("K1", &[]);
        let base = file(Some(empty.clone()));
        let deleted = file(None);
        let header = format!("{} K1 {{", lang.keyword);
        assert!(empty.contains(&header), "{empty}");
        for changed in [
            (lang.container)("K1", &["mx"]),
            empty.replace(&header, lang.edited_header),
        ] {
            let changed = file(Some(changed));
            assert_eq!(
                merge(lang.path, [&base, &changed, &deleted]),
                [None, None],
                "{}\n--- base\n{base}--- changed\n{changed}--- deleted\n{deleted}",
                lang.path
            );
        }
    });
}

/// One side deletes `K1`, the other adds a definition before it, after it, or
/// as a member of the container before it. Any clean result has each
/// definition once and in its own scope.
#[test]
fn a_clean_result_keeps_every_definition_in_its_scope() {
    let mut clean = 0;
    shapes(|lang, sep, before, after| {
        for place in ["before", "after", "member", "member and before"] {
            let member = place.starts_with("member");
            if member && before.is_none() {
                continue;
            }
            // The file with or without the addition and `K1`.
            let file = |add: bool, k1: bool| {
                let mut items = Vec::new();
                if let Some(m) = before {
                    let mut m = m.to_vec();
                    m.extend((add && member).then_some("nq"));
                    items.push((lang.container)("K0", &m));
                }
                items.extend((add && place.ends_with("before")).then(|| (lang.def)("no")));
                items.extend(k1.then(|| (lang.container)("K1", &[])));
                items.extend((add && place == "after").then(|| (lang.def)("no")));
                items.extend(after.to_vec());
                items.join(sep)
            };
            let v = [file(false, true), file(true, true), file(false, false)];
            let want = defs(lang.path, &file(true, false));
            let layouts: [fn(&str) -> String; 3] = [
                str::to_owned,
                |s| s.replace('\n', "\r\n"),
                |s| s.trim_end().to_owned(),
            ];
            for layout in layouts {
                let [b, x, y] = [&v[0], &v[1], &v[2]].map(|s| layout(s));
                for text in merge(lang.path, [&b, &x, &y]).into_iter().flatten() {
                    clean += 1;
                    assert_eq!(
                        defs(lang.path, &text),
                        want,
                        "{}, {place}\n--- base\n{b}\n--- adds\n{x}\n--- deletes\n{y}\n--- merged\n{text}",
                        lang.path
                    );
                }
            }
        }
    });
    assert!(clean > 0);
}

/// Git itself conflicts on some one-line `impl K1 {}` cases; a clean result
/// must still be right.
#[test]
fn one_line_empty_impl() {
    let (first, last, no) = (
        rust_impl("K1", &["m1", "m2"]),
        rust_impl("K1", &["m3", "m4", "m5"]),
        rust_fn("no"),
    );
    let empty = "impl K1 {}\n";
    let base = [&*first, empty, &last].join("\n");
    let ours = [&*first, &no, empty, &last].join("\n");
    let theirs = [&*first, &last].join("\n");
    let want = [&*first, &no, &last].join("\n");
    for text in merge("x.rs", [&base, &ours, &theirs]).into_iter().flatten() {
        assert_eq!(defs("x.rs", &text), defs("x.rs", &want), "{text}");
    }
}

/// Both orders conflict: the members one side added must not land in the
/// unrelated container the other side put in the place of theirs.
fn assert_conflict(path: &str, [base, a, b]: [&str; 3]) {
    assert_eq!(
        merge(path, [base, a, b]),
        [None, None],
        "{path}\n--- base\n{base}--- a\n{a}--- b\n{b}"
    );
}

/// `K1` and the empty `K2` deleted, with an unrelated `Nt` added, against a
/// member appended to `K1` and a container added after it.
#[test]
fn a_member_never_lands_in_a_new_container_beside_a_deleted_empty_one() {
    for lang in &LANGS {
        // `trait` is Rust's other container.
        for keyword in [lang.keyword, "trait"] {
            if keyword == "trait" && lang.keyword != "impl" {
                continue;
            }
            for sep in ["", "\n"] {
                let c =
                    |k: &str, m: &[&str]| (lang.container)(k, m).replacen(lang.keyword, keyword, 1);
                let k2 = c("K2", &[]);
                let base = [c("K1", &["a0", "a1"]), k2.clone()].join(sep);
                let ours = [c("K1", &["a0", "a1", "ao"]), c("Nz", &["z"]), k2].join(sep);
                assert_conflict(lang.path, [&base, &ours, &c("Nt", &["nt0"])]);
            }
        }
    }
}

/// The same with an empty `K0` before `K1` that both sides keep: one edits the
/// comment above it, the other gives it a member.
#[test]
fn a_member_never_lands_in_a_new_container_after_a_filled_empty_one() {
    for lang in &LANGS {
        for keyword in [lang.keyword, "trait"] {
            if keyword == "trait" && lang.keyword != "impl" {
                continue;
            }
            for sep in ["", "\n"] {
                let c =
                    |k: &str, m: &[&str]| (lang.container)(k, m).replacen(lang.keyword, keyword, 1);
                let file = |comment: &str, k0: &[&str], next: String| {
                    format!("// {comment}\n{}", [c("K0", k0), next].join(sep))
                };
                let base = file("c", &[], c("K1", &["a0", "a1"]));
                let ours = file("c, edited", &[], c("K1", &["a0", "a1", "ao"]));
                let theirs = file("c", &["k"], c("Nt", &["nt0"]));
                assert_conflict(lang.path, [&base, &ours, &theirs]);
            }
        }
    }
}
