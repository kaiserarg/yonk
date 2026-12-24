//! A Python class emptied or filled beside a neighbour the other side
//! deletes (bead yonk-nxpz3): swapping ours and theirs never turns a clean
//! merge into a conflict.
use proptest::{
    prelude::*,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use std::collections::{BTreeMap, BTreeSet};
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
    names.iter().map(|n| ((*n).to_owned(), 1)).collect()
}

/// A class with one method per name, or an empty one.
fn class(k: &str, members: &[&str]) -> String {
    let mut out = format!("class {k}:\n");
    for m in members {
        out += &format!("  def {m}():\n    run({m}_b)\n");
    }
    if members.is_empty() {
        out += "  pass\n";
    }
    out
}

const GAPS: [&str; 2] = ["", "\n"];

/// What follows `K0`: the neighbour one side deletes, whether a kept `K2`
/// comes after it.
fn neighbours() -> Vec<(String, bool)> {
    let f = "def f():\n  run(f_b)\n".to_owned();
    [class("K1", &[]), class("K1", &["m2"]), f]
        .into_iter()
        .flat_map(|n| [(n.clone(), false), (n, true)])
        .collect()
}

/// `K0`, then the neighbour (if any) and `K2` (if any), joined by `gap`.
fn file(k0: &[&str], neighbour: Option<&str>, last: bool, gap: &str) -> String {
    let mut items = vec![class("K0", k0)];
    items.extend(neighbour.map(str::to_owned));
    items.extend(last.then(|| class("K2", &[])));
    items.join(gap)
}

#[test]
fn emptied_class_beside_a_deleted_neighbour() {
    for gap in GAPS {
        for (n, last) in neighbours() {
            let base = file(&["m1"], Some(&n), last, gap);
            let deleted = file(&["m1"], None, last, gap);
            let emptied = file(&[], Some(&n), last, gap);
            let want = file(&[], None, last, gap);
            for (i, got) in merge("x.py", [&base, &deleted, &emptied])
                .into_iter()
                .enumerate()
            {
                assert_eq!(got.as_ref(), Some(&want), "order {i}, base\n{base}");
            }
        }
    }
}

#[test]
fn methods_added_to_an_empty_class_beside_a_deleted_neighbour() {
    for gap in GAPS {
        for (n, last) in neighbours() {
            let base = file(&[], Some(&n), last, gap);
            let a = file(&["no"], Some(&n), last, gap);
            let b = file(&["nu"], None, last, gap);
            let got = merge("x.py", [&base, &a, &b]);
            // Ours' method first, as at every shared anchor.
            for (i, (got, order)) in got.iter().zip([["no", "nu"], ["nu", "no"]]).enumerate() {
                let ctx = format!("order {i}, base\n{base}");
                let text = got.as_ref().unwrap_or_else(|| panic!("conflict, {ctx}"));
                let mut names = vec!["K0", "K0.no", "K0.nu"];
                names.extend(last.then_some("K2"));
                assert_eq!(defs("x.py", text), expected(&names), "{ctx}\n{text}");
                let at = order.map(|m| text.find(&format!("def {m}()")));
                assert!(at[0] < at[1], "{ctx}\n{text}");
            }
        }
    }
}

#[test]
fn real_disagreements_conflict_in_both_orders() {
    for gap in GAPS {
        let join = |items: [String; 2]| items.join(gap);
        // B deletes `K1`, A adds a method to it.
        let base = join([class("K0", &[]), class("K1", &[])]);
        let a = join([class("K0", &["no"]), class("K1", &["na"])]);
        let b = class("K0", &["nu"]);
        assert_eq!(merge("x.py", [&base, &a, &b]), [None, None], "{base}");
        // B empties `K0`, A edits its method.
        let base = join([class("K0", &["m1"]), class("K1", &[])]);
        let a = base.replace("m1_b", "m1_e");
        let b = join([class("K0", &[]), class("K1", &[])]);
        assert_eq!(merge("x.py", [&base, &a, &b]), [None, None], "{base}");
        // The same, and A deletes `K1`.
        let a = class("K0", &["m1"]).replace("m1_b", "m1_e");
        assert_eq!(merge("x.py", [&base, &a, &b]), [None, None], "{base}");
    }
}

/// The rule the deleted-neighbour case follows: ours' addition first.
#[test]
fn methods_added_to_an_empty_class_go_ours_first() {
    let braces = |ret: &str, m: &str| match m {
        "" => "class K0 {\n}\n\nclass K1 {\n}\n".to_owned(),
        m => {
            format!("class K0 {{\n  {ret}{m}() {{\n    run({m}_b);\n  }}\n}}\n\nclass K1 {{\n}}\n")
        }
    };
    let py = |m: &str| {
        let members: &[&str] = if m.is_empty() { &[] } else { &[m] };
        format!("{}\n{}", class("K0", members), class("K1", &[]))
    };
    let cases = [
        ("x.py", ["", "no", "nu"].map(py)),
        ("x.ts", ["", "no", "nu"].map(|m| braces("", m))),
        ("X.java", ["", "no", "nu"].map(|m| braces("void ", m))),
    ];
    for (path, v) in &cases {
        let got = merge(path, v.each_ref().map(String::as_str));
        for (got, order) in got.iter().zip([["no", "nu"], ["nu", "no"]]) {
            let text = got.as_ref().unwrap_or_else(|| panic!("{path}: conflict"));
            let names = ["K0", "K0.no", "K0.nu", "K1"];
            assert_eq!(defs(path, text), expected(&names), "{path}\n{text}");
            let at = order.map(|m| text.find(&format!("{m}()")));
            assert!(at[0] < at[1], "{path}\n{text}");
        }
    }
}

fn config() -> Config {
    let env = Config::default();
    Config {
        cases: env.cases.max(256),
        rng_seed: match env.rng_seed {
            RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
            fixed => fixed,
        },
        failure_persistence: None,
        ..env
    }
}

#[derive(Clone, Copy, Debug)]
enum Edit {
    Delete,
    Empty,
    Add,
    Body,
}

#[derive(Debug)]
struct Case {
    /// Whether each class has a method.
    base: Vec<bool>,
    gap: &'static str,
    /// The class each side edits, and how.
    edits: [(usize, Edit); 2],
}

/// The method each side adds.
const ADDED: [&str; 2] = ["no", "nt"];

impl Case {
    /// The version with `side`'s edit, or base.
    fn render(&self, side: Option<usize>) -> String {
        let edit = side.map(|s| (self.edits[s], ADDED[s], format!("e{s}")));
        let mut items = Vec::new();
        for (i, &full) in self.base.iter().enumerate() {
            let own = format!("m{i}");
            let mut members: Vec<&str> = if full { vec![&own] } else { vec![] };
            let mut body = None;
            if let Some(((at, edit), added, edited)) = &edit {
                if *at == i {
                    match edit {
                        Edit::Delete => continue,
                        Edit::Empty => members.clear(),
                        Edit::Add => members.push(added),
                        Edit::Body => body = Some(edited),
                    }
                }
            }
            let text = class(&format!("K{i}"), &members);
            items.push(match body {
                Some(e) => text.replace(&format!("{own}_b"), e),
                None => text,
            });
        }
        items.join(self.gap)
    }

    /// One side removes code the other side changed.
    fn must_conflict(&self) -> bool {
        let [(i, a), (j, b)] = self.edits;
        let clash = |a, b| {
            matches!(
                (a, b),
                (Edit::Delete, Edit::Add | Edit::Body) | (Edit::Empty, Edit::Body)
            )
        };
        i == j && (clash(a, b) || clash(b, a))
    }
}

fn cases() -> impl Strategy<Value = Case> {
    let edit = || (0usize..4, 0usize..4);
    (
        prop::collection::vec(any::<bool>(), 1..5),
        prop::sample::select(&GAPS[..]),
        [edit(), edit()],
    )
        .prop_map(|(base, gap, picks)| {
            let edits = picks.map(|(at, kind)| {
                let at = at % base.len();
                // An empty class has no method to drop or edit.
                let edit = match (kind, base[at]) {
                    (0, _) => Edit::Delete,
                    (1, true) => Edit::Empty,
                    (2, true) => Edit::Body,
                    _ => Edit::Add,
                };
                (at, edit)
            });
            Case { base, gap, edits }
        })
}

/// Checks a case; whether it merged clean.
fn check(c: &Case) -> Result<bool, TestCaseError> {
    let [base, a, b] = [None, Some(0), Some(1)].map(|s| c.render(s));
    let got = merge("x.py", [&base, &a, &b]);
    let ctx = format!("base\n{base}\nA\n{a}\nB\n{b}\n{got:#?}");
    prop_assert_eq!(got[0].is_some(), got[1].is_some(), "{}", ctx);
    let [Some(x), Some(y)] = &got else {
        return Ok(false);
    };
    prop_assert!(!c.must_conflict(), "{ctx}");
    let names = |s: &str| -> BTreeSet<String> { defs("x.py", s).into_keys().collect() };
    let [was, da, db] = [&base, &a, &b].map(|s| names(s));
    let want: BTreeMap<String, usize> = da
        .union(&db)
        .filter(|n| !was.contains(*n) || (da.contains(*n) && db.contains(*n)))
        .map(|n| (n.clone(), 1))
        .collect();
    for text in [x, y] {
        prop_assert_eq!(&defs("x.py", text), &want, "{}", ctx);
        for (s, (_, edit)) in c.edits.iter().enumerate() {
            if matches!(edit, Edit::Body) {
                prop_assert!(text.contains(&format!("run(e{s})")), "{ctx}");
            }
        }
    }
    Ok(true)
}

proptest! {
    #![proptest_config(config())]
    #[test]
    fn side_order_never_changes_the_status(c in cases()) {
        check(&c)?;
    }
}

/// The property holds on clean merges too, not on conflicts alone.
#[test]
fn generator_reaches_clean_merges() {
    let mut runner = TestRunner::new(Config {
        rng_seed: RngSeed::Fixed(0x594f_4e4b),
        ..config()
    });
    let strategy = cases();
    let clean = (0..256)
        .filter(|_| {
            let c = strategy.new_tree(&mut runner).unwrap().current();
            check(&c).unwrap()
        })
        .count();
    eprintln!("{clean} of 256 clean");
    assert!(clean > 64, "{clean} of 256 clean");
}
