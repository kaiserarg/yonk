//! Check changelog merges against independent three-way decisions per entry.
use proptest::{
    prelude::*,
    test_runner::{Config, RngSeed},
};
use std::collections::BTreeMap;
use yonk_core::{
    line::{merge_lines_with_options, DiffAlgorithm, Labels, MergeOptions},
    structured::{
        changelog::{with_side_order, SideOrder},
        merge_with, Format, Structured,
    },
};

const ALGS: [DiffAlgorithm; 2] = [DiffAlgorithm::Myers, DiffAlgorithm::Histogram];
const ORDERS: [SideOrder; 2] = [SideOrder::OursFirst, SideOrder::TheirsFirst];

fn effective(b: &str, o: &str, t: &str, alg: DiffAlgorithm) -> Option<String> {
    match merge_with(Format::Changelog, b, o, t, alg) {
        Structured::Clean(s) => Some(s),
        Structured::Conflict(_) => None,
        Structured::Unsupported => {
            let opts = MergeOptions {
                diff_algorithm: alg,
                ..Default::default()
            };

            let m = merge_lines_with_options(b, o, t, &Labels::default(), &opts);
            m.is_clean().then_some(m.text)
        }
    }
}

#[derive(Clone, Debug)]
struct Release {
    name: String,
    lists: [Vec<(usize, usize)>; 2],
    link: Option<usize>,
}

fn render(doc: &[Release]) -> String {
    let mut s = String::from("# Changelog\n\nAll notable changes.\n\n");
    for r in doc {
        s += &format!("## [{}]", r.name);
        if r.name != "Unreleased" {
            s += " - 2026-01-02";
        }
        s += "\n\n";
        for (kind, list) in ["Added", "Fixed"].into_iter().zip(&r.lists) {
            s += &format!("### {kind}\n\n");
            for (id, rev) in list {
                s += &format!("- Entry e{id}r{rev}\n");
            }
            if !list.is_empty() {
                s += "\n";
            }
        }
        // Anchor the release boundary so a line diff cannot match the last
        // empty Fixed list to the one in a newly inserted release.
        if r.name == "Unreleased" {
            s += "<!-- end Unreleased -->\n\n";
        }
    }
    for r in doc {
        if let Some(url) = r.link {
            s += &format!("[{}]: https://x.test/{url}\n", r.name);
        }
    }
    s
}

#[derive(Debug, Clone)]
enum Op {
    Top,
    Edit,
    Delete,
    Release,
    Link,
    DropLinks,
}
fn ops() -> impl Strategy<Value = Vec<(Op, usize)>> {
    prop::collection::vec(
        (
            prop_oneof![
                4 => Just(Op::Top),
                4 => Just(Op::Edit),
                3 => Just(Op::Delete),
                2 => Just(Op::Release),
                2 => Just(Op::Link),
                1 => Just(Op::DropLinks),
            ],
            0usize..24,
        ),
        0..=5,
    )
}

fn apply(doc: &mut Vec<Release>, ops: &[(Op, usize)], start: usize) {
    for (id, (op, i)) in (start..).zip(ops) {
        let n = i / 2 % doc.len();
        match op {
            Op::Top => doc[n].lists[i % 2].insert(0, (id, 0)),
            Op::Edit | Op::Delete => {
                // Only base entries have an identity shared across revisions.
                // New bullets are free text with no key in the changelog format.
                let existing = |entry: &&(usize, usize)| entry.0 < 100;
                let count = doc
                    .iter()
                    .flat_map(|r| &r.lists)
                    .flatten()
                    .filter(existing)
                    .count();
                let mut idx = i % count.max(1);
                for list in doc.iter_mut().flat_map(|r| &mut r.lists) {
                    let added = list.iter().take_while(|entry| !existing(entry)).count();
                    if idx < list.len() - added {
                        if matches!(op, Op::Delete) {
                            list.remove(added + idx);
                        } else {
                            list[added + idx].1 = id;
                        }
                        break;
                    }
                    idx -= list.len() - added;
                }
            }
            Op::Release => {
                let name = format!("9.{}.0", i % 2);
                if !doc.iter().any(|r| r.name == name) {
                    doc.insert(
                        1,
                        Release {
                            name,
                            lists: [vec![(id, 0)], vec![]],
                            link: doc[0].link.map(|_| id),
                        },
                    );
                }
            }
            Op::Link => doc[n].link = doc[n].link.map(|_| id),
            Op::DropLinks => {
                for r in &mut *doc {
                    r.link = None;
                }
            }
        }
    }
}

fn files() -> impl Strategy<Value = (String, String, String)> {
    (
        prop::collection::vec([0usize..=4, 0..=4], 1..=3),
        any::<bool>(),
        ops(),
        ops(),
        ops(),
    )
        .prop_map(|(sizes, links, shared, ours, theirs)| {
            let mut ids = 0..;
            let base: Vec<_> = sizes
                .into_iter()
                .enumerate()
                .map(|(i, sizes)| Release {
                    name: if i == 0 {
                        "Unreleased".into()
                    } else {
                        format!("1.{}.0", 3 - i)
                    },
                    lists: sizes.map(|size| ids.by_ref().take(size).map(|id| (id, 0)).collect()),
                    link: links.then_some(i),
                })
                .collect();
            let mut o = base.clone();
            // Generate competing release cuts independently so their fresh
            // entries always differ when the versions coincide.
            let shared: Vec<_> = shared
                .into_iter()
                .filter(|(op, _)| !matches!(op, Op::Release))
                .collect();
            apply(&mut o, &shared, 100);
            let mut t = o.clone();
            apply(&mut o, &ours, 1000);
            apply(&mut t, &theirs, 2000);
            (render(&base), render(&o), render(&t))
        })
}

// Retain heading paths, but allow either order of independent insertions.
type Items = BTreeMap<String, String>;
fn parse(s: &str) -> Items {
    let mut items = Items::new();
    let mut release = "";
    let mut kind = "";
    for line in s.lines().filter(|l| !l.is_empty()) {
        let (key, value) = if let Some(name) = line.strip_prefix("## ") {
            release = name;
            kind = "";
            (name.to_lowercase(), String::new())
        } else if let Some(title) = line.strip_prefix("### ") {
            kind = title;
            (format!("{release}/{kind}"), String::new())
        } else if let Some(entry) = line.strip_prefix("- Entry ") {
            let (id, rev) = entry.split_once('r').unwrap();
            (id.to_owned(), format!("{release}/{kind}/{rev}"))
        } else if let Some((label, url)) = line.split_once(": ") {
            (format!("link {}", label.to_lowercase()), url.into())
        } else {
            assert!(
                matches!(
                    line,
                    "# Changelog" | "All notable changes." | "<!-- end Unreleased -->"
                ),
                "unexpected {line}"
            );
            (line.into(), String::new())
        };
        assert!(
            items.insert(key, value).is_none(),
            "duplicate {line} in {s}"
        );
    }
    items
}

fn expected(b: &str, o: &str, t: &str) -> Option<Items> {
    let (b, o, t) = (parse(b), parse(o), parse(t));
    let mut result = Items::new();
    for k in b.keys().chain(o.keys()).chain(t.keys()) {
        let (base, left, right) = (b.get(k), o.get(k), t.get(k));
        if base.is_none()
            && k.starts_with("[9.")
            && k.contains(" - ")
            && left.is_some()
            && right.is_some()
        {
            // Independent releases have distinct entry ids, even with identical headings.
            return None;
        }
        let value = if left == base {
            right
        } else if right == base || left == right {
            left
        } else {
            return None;
        };
        if let Some(v) = value {
            result.insert(k.clone(), v.clone());
        }
    }
    Some(result)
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

proptest! {
    #![proptest_config(config())]
    #[test]
    fn malformed((b, o, t) in files(), pos in any::<prop::sample::Index>(), junk in ".{0,60}") {
        let at = pos.index(b.len()); // rendered inputs are ASCII
        let marker = "<".repeat(41);
        let separator = "=".repeat(41);
        for bad in [
            &b[..at],
            &format!("{}{junk}{}", &b[..at], &b[at..]),
            b.strip_suffix('\n').unwrap(),
            &format!("{marker}\n{b}"),
        ] {
            for (a, x, y) in [(bad, o.as_str(), t.as_str()), (&b, bad, &t), (&b, &o, bad)] {
                for alg in ALGS {
                    for order in ORDERS {
                        if let Structured::Clean(s) =
                            with_side_order(order, || merge_with(Format::Changelog, a, x, y, alg))
                        {
                            prop_assert!(!s.lines().any(|l| l == marker || l == separator));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn unchanged((b, x, _) in files()) {
        for alg in ALGS {
            prop_assert_eq!(effective(&b, &x, &b, alg), Some(x.clone()));
            prop_assert_eq!(effective(&b, &b, &x, alg), Some(x.clone()));
        }
    }

    #[test]
    fn identical((b, x, _) in files()) {
        for alg in ALGS {
            prop_assert_eq!(effective(&b, &x, &x, alg), Some(x.clone()));
        }
    }

    #[test]
    fn clean_preserves_entries_and_swap((b, o, t) in files()) {
        let want = expected(&b, &o, &t);
        for alg in ALGS {
            for order in ORDERS {
                let (left, right) = with_side_order(order, || {
                    (effective(&b, &o, &t, alg), effective(&b, &t, &o, alg))
                });
                prop_assert_eq!(left.is_some(), right.is_some());
                for s in [left, right].into_iter().flatten() {
                    prop_assert_eq!(Some(parse(&s)), want.clone(), "merged: {}", s);
                }
            }
        }
    }
}

#[test]
fn divergent_entry_link_or_release_conflicts() {
    let b = "## [Unreleased]\n\n### Added\n\n- Entry e0r0\n\n[Unreleased]: https://x.test/0\n";
    for (from, to) in [
        ("e0r0", "e0rSIDE"),
        ("test/0", "test/SIDE"),
        (
            "[Unreleased]:",
            "## [9.0.0]\n\n### Added\n\n- Entry eSIDEr0\n\n[Unreleased]:",
        ),
    ] {
        let o = b.replace(from, &to.replace("SIDE", "1"));
        let t = b.replace(from, &to.replace("SIDE", "2"));
        for alg in ALGS {
            for order in ORDERS {
                assert_eq!(with_side_order(order, || effective(b, &o, &t, alg)), None);
            }
        }
    }
}
