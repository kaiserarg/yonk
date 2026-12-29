//! Check Markdown merges against independent decisions per heading, body and item.
use proptest::{
    prelude::*,
    test_runner::{Config, RngSeed},
};
use std::collections::BTreeMap;
use yonk_core::{
    line::{merge_lines_with_options, DiffAlgorithm, Labels, MergeOptions},
    structured::{markdown::merge_with, Structured},
};

const ALGS: [DiffAlgorithm; 2] = [DiffAlgorithm::Myers, DiffAlgorithm::Histogram];

fn effective(b: &str, o: &str, t: &str, alg: DiffAlgorithm) -> Option<String> {
    match merge_with(b, o, t, alg) {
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

#[derive(Clone, Debug)]
enum Body {
    Para(u8),
    Code(u8),
    List(Vec<(usize, u8)>),
}

#[derive(Clone, Debug)]
struct Sec {
    id: usize,
    level: usize,
    rename: Option<u8>,
    body: Body,
}

fn section(id: usize, seed: usize) -> Sec {
    Sec {
        id,
        level: 1 + seed % 2,
        rename: None,
        body: match seed / 2 % 3 {
            0 => Body::Para(0),
            1 => Body::Code(0),
            _ => Body::List(vec![(0, 0), (1, 0), (2, 0)]),
        },
    }
}

// Keep document order for rendering, but key entries independently of position.
fn entries(doc: &[Sec]) -> Vec<(String, String)> {
    let mut lines = vec![("intro".into(), "Intro.\n\n".into())];
    for s in doc {
        let id = s.id;
        let suffix = s.rename.map_or_else(String::new, |r| format!(" r{r}"));
        lines.push((
            format!("h{id}"),
            format!("{} Sec s{id}{suffix}\n\n", "#".repeat(s.level)),
        ));
        let body = format!("b{id}");
        match &s.body {
            Body::Para(v) => lines.push((body, format!("Para p{id}v{v}.\n"))),
            Body::Code(v) => {
                let fence = if id % 2 == 0 { "```" } else { "~~~" };
                lines.push((
                    body,
                    format!("{fence}\n# fake s{id}v{v}\ncode c{id}v{v}\n{fence}\n"),
                ));
            }
            Body::List(items) => {
                for (k, v) in items {
                    lines.push((format!("i{id}.{k}"), format!("- item s{id}i{k}v{v}\n")));
                }
            }
        }
        lines.last_mut().unwrap().1.push('\n');
    }
    lines
}

fn render(doc: &[Sec]) -> String {
    entries(doc).into_iter().map(|(_, v)| v).collect()
}

fn tokens(text: &str) -> Vec<&str> {
    let mut lines: Vec<_> = text
        .lines()
        .filter(|l| !matches!(*l, "" | "```" | "~~~"))
        .collect();
    lines.sort_unstable();
    lines
}

fn expected(base: &[Sec], ours: &[Sec], theirs: &[Sec]) -> Option<String> {
    let [b, o, t] = [base, ours, theirs].map(|d| {
        entries(d)
            .into_iter()
            .map(|(k, v)| (k, v.trim_end().to_owned()))
            .collect::<BTreeMap<_, _>>()
    });
    let mut out = String::new();
    for key in b
        .keys()
        .chain(o.keys())
        .chain(t.keys())
        .collect::<std::collections::BTreeSet<_>>()
    {
        let (bv, ov, tv) = (b.get(key), o.get(key), t.get(key));
        let value = if ov == bv {
            tv
        } else if tv == bv || ov == tv {
            ov
        } else {
            return None;
        };
        if let Some(line) = value {
            if let Some((id, _)) = key.strip_prefix('i').and_then(|k| k.split_once('.')) {
                let h = format!("h{id}");
                if b.contains_key(&h) && (!o.contains_key(&h) || !t.contains_key(&h)) {
                    return None;
                }
            }
            out += line;
            out.push('\n');
        }
    }
    Some(out)
}

type Op = (u8, usize, usize, u8);
fn ops() -> impl Strategy<Value = Vec<Op>> {
    prop::collection::vec((0..9u8, 0..12usize, 0..12usize, 1..5u8), 1..9)
}

fn swap_next<T>(values: &mut [T], n: usize) {
    if values.len() > 1 {
        let i = n % (values.len() - 1);
        values.swap(i, i + 1);
    }
}

fn apply(mut doc: Vec<Sec>, ops: Vec<Op>, start: usize) -> Vec<Sec> {
    for (offset, (op, n, m, v)) in ops.into_iter().enumerate() {
        let id = start + offset;
        let i = n % doc.len().max(1);
        match op {
            0 => doc.insert(n % (doc.len() + 1), section(id, m)),
            _ if doc.is_empty() => (),
            1 => {
                doc.remove(i);
            }
            2 => match &mut doc[i].body {
                Body::Para(r) | Body::Code(r) => *r = v,
                _ => (),
            },
            3 => doc[i].rename = Some(v),
            4 => swap_next(&mut doc, n),
            _ => {
                if let Body::List(items) = &mut doc[i].body {
                    let j = m % items.len();
                    match op {
                        5 => items.insert(m % (items.len() + 1), (id, v)),
                        6 if items.len() > 1 => {
                            items.remove(j);
                        }
                        7 => items[j].1 = v,
                        8 => swap_next(items, m),
                        _ => (),
                    }
                }
            }
        }
    }
    doc
}

type Docs = (Vec<Sec>, Vec<Sec>, Vec<Sec>);
fn docs() -> impl Strategy<Value = Docs> {
    (
        prop::collection::vec(0..6usize, 1..7),
        ops(),
        ops(),
        prop::option::of(0..12usize),
    )
        .prop_map(|(seeds, a, b, shared)| {
            let mut base: Vec<_> = seeds
                .into_iter()
                .enumerate()
                .map(|(i, s)| section(i, s))
                .collect();
            base[0].level = 1;
            let mut o = apply(base.clone(), a, 100);
            let mut t = apply(base.clone(), b, 200);
            if let Some(n) = shared {
                let i = n % (o.len().min(t.len()) + 1);
                for d in [&mut o, &mut t] {
                    d.insert(i, section(300, n / 2 * 2));
                }
            }
            (base, o, t)
        })
}

proptest! {
    #![proptest_config(config())]
    #[test]
    fn malformed((base, ours, _) in docs(), n in any::<usize>(),junk in prop::sample::select(vec!["```","~~~~","---\n","<!--","# ","\r\n","é",""])) {
        let b = render(&base);
        let x = render(&ours);
        // Rendered documents are ASCII.
        let cut = n % b.len();
        for bad in [
            b[..cut].to_owned(),
            format!("{}{junk}{}", &b[..cut], &b[cut..]),
        ] {
            for alg in ALGS {
                for (a, o, t) in [(&bad, &b, &x), (&b, &bad, &x), (&b, &x, &bad)] {
                    merge_with(a, o, t, alg);
                    merge_with(a, t, o, alg);
                }
            }
        }
    }

    #[test]
    fn trivial_merges((base, ours, theirs) in docs()) {
        let b = render(&base);
        for x in [render(&ours), render(&theirs)] {
            for alg in ALGS {
                for (o, t) in [(&x, &b), (&b, &x), (&x, &x)] {
                    prop_assert_eq!(effective(&b, o, t, alg), Some(x.clone()));
                }
            }
        }
    }

    #[test]
    fn clean_preserves_edits((base, ours, theirs) in docs()) {
        let want = expected(&base, &ours, &theirs);
        let [b, o, t] = [base, ours, theirs].map(|d| render(&d));
        for alg in ALGS {
            let forward = merge_with(&b, &o, &t, alg);
            let reverse = merge_with(&b, &t, &o, alg);
            for (result, other) in [(&forward, &reverse), (&reverse, &forward)] {
                if let Structured::Clean(text) = result {
                    prop_assert!(!matches!(other, Structured::Conflict(_)));
                    prop_assert!(!text.contains("<<<<<<<"));
                    prop_assert_eq!(
                        Some(tokens(text)),
                        want.as_deref().map(tokens),
                        "base {:?} ours {:?} theirs {:?}",
                        b,
                        o,
                        t
                    );
                }
            }
        }
    }

    #[test]
    fn divergent_changes(id in 0..6usize, v in 1..100u8, k in 0..3usize) {
        for seed in [0, 2, 4] {
            let s = section(id, seed);
            let b = render(std::slice::from_ref(&s));
            for rename in [false, true] {
                let [o, t] = [v, v + 1].map(|r| {
                    let mut x = s.clone();
                    if rename {
                        x.rename = Some(r)
                    } else {
                        match &mut x.body {
                            Body::Para(a) | Body::Code(a) => *a = r,
                            Body::List(items) => items[k].1 = r,
                        }
                    }
                    render(&[x])
                });
                for alg in ALGS {
                    for x in [&o, &render(&[])] {
                        prop_assert!(effective(&b, x, &t, alg).is_none());
                        prop_assert!(effective(&b, &t, x, alg).is_none());
                    }
                }
            }
        }
    }
}

#[test]
fn fenced_heading_stays_in_its_section() {
    for id in [0, 1] {
        let b = render(&[section(id, 2), section(2, 0)]);
        let o = b.replace("# fake", "# fake2") + "# Ours\n";
        let t = b.replace("p2v0", "p2v1") + "# Theirs\n";
        for alg in ALGS {
            let Structured::Clean(text) = merge_with(&b, &o, &t, alg) else {
                panic!("expected structured merge")
            };
            assert_eq!(
                text,
                b.replace("# fake", "# fake2").replace("p2v0", "p2v1") + "# Ours\n\n# Theirs\n"
            );
            assert_eq!(text.matches("\n# fake").count(), 1);
        }
    }
}
