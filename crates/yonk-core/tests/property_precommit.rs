//! Check pre-commit merges against independent three-way decisions per entry.
use proptest::{
    prelude::*,
    test_runner::{Config, RngSeed},
};
use yonk_core::structured::{bump::BumpPolicy, precommit::merge, with_bump_policy, Structured};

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

type Versions = [Option<u8>; 3];

fn edits() -> impl Strategy<Value = Versions> {
    (0u8..6)
        .prop_flat_map(|base| {
            let side =
                prop_oneof![5 => Just(Some(base)), 1 => Just(None), 2 => (0u8..6).prop_map(Some)];
            (Just(Some(base)), side.clone(), side)
        })
        .prop_map(|(b, o, t)| [b, o, t])
}

// Only the first four revisions are comparable to one another, in index order.
// The unprefixed tag can still serve as a numeric base.
const REVS: [&str; 6] = ["v1.0.0", "v1.1.0", "v1.2.0", "v2.0.0", "1.3.0", "abcdef1"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Repo {
    rev: u8,
    hooks: [Option<u8>; 3],
}

#[derive(Debug)]
struct File {
    head: Option<u8>,
    repos: Vec<Option<Repo>>,
    tail: Option<u8>,
}

fn files() -> impl Strategy<Value = [File; 3]> {
    let add = prop::option::of(0u8..6);
    let row = prop_oneof![
        edits(),
        (add.clone(), add.clone()).prop_map(|(o, t)| [None, o, t])
    ];
    // Hook rows are mostly untouched so that many merges stay clean and reach
    // the rev-only and rev-plus-hooks paths.
    let hook_row = prop_oneof![
        10 => (0u8..6).prop_map(|v| [Some(v); 3]),
        3 => edits(),
        1 => (add.clone(), add.clone()).prop_map(|(o, t)| [None, o, t]),
    ];
    (
        row.clone(),
        prop::collection::vec(
            prop_oneof![
                3 => edits(),
                2 => (0u8..4, 0u8..6, 0u8..6).prop_map(|(b, o, t)| [Some(b), Some(o), Some(t)]),
            ],
            1..4,
        ),
        add.clone(),
        add.clone(),
        add.clone(),
        add,
        row.clone(),
    )
        .prop_flat_map(move |(head, mut revs, o, t, a, b, tail)| {
            revs.extend([[None, o, None], [None, None, t], [None, a, b]]);
            prop::collection::vec(prop::array::uniform3(hook_row.clone()), revs.len()).prop_map(
                move |hooks| {
                    std::array::from_fn(|i| File {
                        head: head[i],
                        tail: tail[i],
                        repos: revs
                            .iter()
                            .zip(&hooks)
                            .map(|(rev, h)| {
                                rev[i].map(|rev| Repo {
                                    rev,
                                    hooks: h.map(|v| v[i]),
                                })
                            })
                            .collect(),
                    })
                },
            )
        })
}

impl File {
    fn render(&self, [indent, crlf]: [bool; 2]) -> String {
        let mut s = String::new();
        if let Some(v) = self.head {
            s.push_str(&format!(
                "default_language_version:\n  python: python3.{v}\n"
            ));
        }
        s.push_str("repos:\n");
        let p = if indent { "  " } else { "" };
        let mut block = |name: &str, repo: Repo| {
            s.push_str(&format!(
                "{p}- repo: https://example.com/{name}\n{p}  rev: {}\n{p}  hooks:\n",
                REVS[repo.rev as usize]
            ));
            let mut hook = |id: String, v: u8| {
                s.push_str(&format!("{p}    - id: {id}\n{p}      args: [--{id}={v}]\n"))
            };
            hook(format!("{name}-fixed"), 0);
            for (h, v) in repo.hooks.iter().enumerate() {
                if let Some(v) = v {
                    hook(format!("{name}h{h}"), *v);
                }
            }
        };
        block(
            "pinned",
            Repo {
                rev: 0,
                hooks: [None; 3],
            },
        );
        for (r, repo) in self.repos.iter().enumerate() {
            if let Some(repo) = repo {
                block(&format!("r{r}"), *repo);
            }
        }
        if let Some(v) = self.tail {
            s.push_str(&format!("exclude: '^t{v}/'\n"));
        }
        if crlf {
            s.replace('\n', "\r\n")
        } else {
            s
        }
    }
}

// Ignore repo order only. Keep each hook and its args together.
fn entries(text: &str) -> Vec<String> {
    let mut blocks: Vec<String> = vec![String::new()];
    for line in text.lines() {
        if line.trim_start().starts_with("- repo:") || line.starts_with("exclude:") {
            blocks.push(String::new());
        }
        let block = blocks.last_mut().unwrap();
        block.push_str(line);
        block.push('\n');
    }
    blocks.sort();
    blocks
}

// Outer None means conflict. Inner None (for optional values) means deletion.
fn choose<T: Eq>([b, o, t]: [T; 3]) -> Option<T> {
    if o == t || b == t {
        Some(o)
    } else if b == o {
        Some(t)
    } else {
        None
    }
}

fn expected(files: [&File; 3], policy: BumpPolicy) -> Option<File> {
    let mut repos = Vec::new();
    for i in 0..files[0].repos.len() {
        let row = files.map(|f| f.repos[i]);
        if let Some(repo) = choose(row) {
            repos.push(repo);
            continue;
        }
        let [Some(b), Some(o), Some(t)] = row else {
            return None;
        };
        let rev = choose([b.rev, o.rev, t.rev]).or_else(|| {
            (policy == BumpPolicy::Higher && o.rev < 4 && t.rev < 4 && b.rev < o.rev.min(t.rev))
                .then_some(o.rev.max(t.rev))
        })?;
        let mut hooks = [None; 3];
        for (j, h) in hooks.iter_mut().enumerate() {
            *h = choose([b.hooks[j], o.hooks[j], t.hooks[j]])?;
        }
        repos.push(Some(Repo { rev, hooks }));
    }
    Some(File {
        repos,
        head: choose(files.map(|f| f.head))?,
        tail: choose(files.map(|f| f.tail))?,
    })
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn never_loses_edits(mut input in files(), layout in any::<[bool; 2]>(), higher in any::<bool>(),
                         focus in prop::option::weighted(0.7, 0usize..8),
                         bump in prop::option::of((0u8..2, 0u8..2, [0u8..3, 0u8..3]))) {
        // Focused cases keep one repo busy and everything else as in the base,
        // so the per-repo paths (rev bumps plus hook edits) end up clean often.
        if let Some(k) = focus {
            let [b, o, t] = &mut input;
            let k = k % b.repos.len();
            for (i, repo) in b.repos.iter().enumerate() {
                if i != k {
                    o.repos[i] = *repo;
                    t.repos[i] = *repo;
                }
            }
            (o.head, o.tail, t.head, t.tail) = (b.head, b.tail, b.head, b.tail);
            // Both sides bump the busy repo's rev above its base, and the
            // first hook's args may be edited to different values on each.
            if let Some((base, step, hook)) = bump {
                let [x, y] = hook;
                let rev = [base, base + 1 + step, base + 2];
                for (f, (r, h)) in input.iter_mut().zip(rev.into_iter().zip([0, x, y])) {
                    f.repos[k] = Some(Repo { rev: r, hooks: [Some(h), None, None] });
                }
            }
        }
        let policy = if higher {
            BumpPolicy::Higher
        } else {
            BumpPolicy::Conflict
        };
        let want = expected(input.each_ref(), policy);
        let [b, o, t] = input.map(|f| f.render(layout));
        with_bump_policy(policy, || {
            for (x, y) in [(&o, &t), (&t, &o)] {
                for got in [merge(&b, x, &b), merge(&b, &b, x), merge(&b, x, x)] {
                    assert_eq!(got, Structured::Clean(x.clone()));
                }
                if let Structured::Clean(text) = merge(&b, x, y) {
                    assert!(!merge(&b, y, x).is_conflict());
                    assert_eq!(
                        entries(&text),
                        entries(&want.as_ref().expect("false clean").render(layout))
                    );
                }
            }
        });
    }

    #[test]
    fn divergent_changes(layout in any::<[bool; 2]>(), arg in 0u8..100) {
        let file = |rev: Option<u8>, head, v| {
            File {
                head: Some(head),
                tail: None,
                repos: vec![rev.map(|rev| Repo {
                    rev,
                    hooks: [Some(v), None, None],
                })],
            }
            .render(layout)
        };
        let pin = |rev| file(Some(rev), 1, arg);
        let base = pin(1);
        let removed = file(None, 1, arg);
        for policy in [BumpPolicy::Higher, BumpPolicy::Conflict] {
            with_bump_policy(policy, || {
                for (b, o, t) in [
                    (&base, pin(0), pin(2)),
                    (&base, pin(5), pin(2)),
                    (&base, pin(4), pin(2)),
                    (&base, file(Some(1), 1, arg + 1), file(Some(1), 1, arg + 2)),
                    (&base, file(Some(1), 2, arg), file(Some(1), 3, arg)),
                    (&removed, pin(2), pin(3)),
                    // Both sides bump rev and edit the same hook's args differently.
                    (&base, file(Some(2), 1, arg + 1), file(Some(3), 1, arg + 2)),
                    (&base, file(Some(2), 1, arg + 1), file(Some(2), 1, arg + 2)),
                    (&base, file(Some(5), 1, arg + 1), file(Some(2), 1, arg + 2)),
                ] {
                    for got in [merge(b, &o, &t), merge(b, &t, &o)] {
                        assert!(!matches!(got, Structured::Clean(_)));
                    }
                }
                for (o, t) in [(removed.clone(), pin(2)), (pin(2), removed.clone())] {
                    assert!(merge(&base, &o, &t).is_conflict());
                }
                for (o, t) in [(2, 3), (3, 2)] {
                    let got = merge(&base, &pin(o), &pin(t));
                    if policy == BumpPolicy::Higher {
                        assert_eq!(got, Structured::Clean(pin(3)));
                    } else {
                        assert!(got.is_conflict());
                    }
                }
            });
        }
    }

    #[test]
    fn damaged_inputs(input in files(), layout in any::<[bool; 2]>(), index in any::<usize>(),
                          garbage in r#"[-:#&*!\t\r"'\[\]{}?é✓ ]{1,40}"#) {
        let [b, x, _] = input.map(|f| f.render(layout));
        let at = b.char_indices().nth(index % b.chars().count()).unwrap().0;
        let mut inserted = b.clone();
        inserted.insert_str(at, &garbage);
        let line = b
            .split_inclusive('\n')
            .find(|l| l.contains("- repo:"))
            .unwrap();
        let duplicate = b.replacen(line, &line.repeat(2), 1);
        for bad in [&b[..at], &inserted, &duplicate, b.trim_end()] {
            merge(bad, &b, &x);
            merge(&b, bad, &x);
            merge(&b, &x, bad);
        }
    }
}
