//! Compare the shared bump rule with precedence derived from generated parts.
use proptest::{
    prelude::*,
    test_runner::{Config, RngSeed},
};
use yonk_core::{
    line::{merge_lines_with_options, DiffAlgorithm, Labels, MergeOptions},
    structured::{
        bump::{self, BumpPolicy, Scheme, Side},
        line_set::Flavor::Requirements,
        merge_with, with_bump_policy, Format, Structured,
    },
};

// Derived ordering puts numbers before words, prefixes before longer lists,
// and every prerelease before a release. Build metadata has no rank.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Stage {
    Pre(Vec<Result<u8, &'static str>>),
    Release,
}

#[derive(Debug, Clone)]
struct Version {
    text: String,
    op: &'static str,
    rank: ([u16; 3], Stage),
}

fn version(s: Scheme) -> impl Strategy<Value = Version> {
    let ops = match s {
        Scheme::Semver => vec!["", "=", "^", "~", ">=", ">"],
        Scheme::Tag => vec!["", "v"],
        Scheme::Pep440 => vec!["", "==", ">=", "~="],
    };
    let id = prop_oneof![
        (0u8..3).prop_map(Ok),
        prop::sample::select(vec!["alpha", "beta", "rc"]).prop_map(Err)
    ];
    (
        prop::sample::select(ops),
        prop_oneof![5 => 0u16..3, 1 => 2023u16..2027],
        0u16..3,
        0u16..3,
        1usize..=3,
        prop::collection::vec(id, 0..=2),
        prop::sample::select(vec!["", "+a", "+build"]),
    )
        .prop_map(move |(op, a, b, c, len, ids, build)| {
            let sem = s == Scheme::Semver;
            let len = if sem { 3 } else { len };
            let mut nums = [a, b, c];
            nums[len..].fill(0);
            let mut text = format!(
                "{op}{}",
                nums[..len]
                    .iter()
                    .map(u16::to_string)
                    .collect::<Vec<_>>()
                    .join(".")
            );
            let stage = if sem && !ids.is_empty() {
                text.push('-');
                text.push_str(
                    &ids.iter()
                        .map(|id| match id {
                            Ok(n) => n.to_string(),
                            Err(w) => w.to_string(),
                        })
                        .collect::<Vec<_>>()
                        .join("."),
                );
                Stage::Pre(ids)
            } else {
                Stage::Release
            };
            if sem {
                text.push_str(build)
            }
            Version {
                text,
                op,
                rank: (nums, stage),
            }
        })
}

fn winner(b: &Version, o: &Version, t: &Version) -> Option<Side> {
    if o.rank <= b.rank || t.rank <= b.rank || o.rank == t.rank {
        return None;
    }
    Some(if o.rank > t.rank {
        Side::Ours
    } else {
        Side::Theirs
    })
}

fn mixed(a: &str, b: &str) -> bool {
    let pin = |op: &str| matches!(op, "" | "=");
    let allowed = |op: &str| pin(op) || matches!(op, "^" | "~");
    allowed(a) && allowed(b) && (pin(a) || pin(b))
}

fn invalid() -> impl Strategy<Value = String> {
    prop_oneof![
        "[a-f][a-f0-9]{39}",
        prop::sample::select(vec![
            "main",
            "latest",
            "workspace:*",
            "1.x",
            "^1.0.0 || ^2.0.0",
            "<2.0",
            "",
            "18446744073709551616.0.0",
            "1.0.",
            "1.0.é"
        ])
        .prop_map(String::from)
    ]
}

fn damage(mut value: String, index: usize, cut: bool) -> String {
    let i = value
        .char_indices()
        .nth(index % (value.chars().count() + 1))
        .map_or(value.len(), |(i, _)| i);
    if cut {
        value.truncate(i)
    } else {
        value.insert(i, 'é')
    }
    value
}

fn arbitrary_value() -> impl Strategy<Value = String> {
    let valid = prop_oneof![
        version(Scheme::Semver).boxed(),
        version(Scheme::Pep440).boxed(),
        version(Scheme::Tag).boxed()
    ]
    .prop_map(|v| v.text)
    .boxed();
    prop_oneof![
        valid.clone(),
        (valid, any::<usize>(), any::<bool>()).prop_map(|(v, i, c)| damage(v, i, c)),
        invalid(),
        "[0-9.v^~<>=!+*a-z é-]{0,16}"
    ]
}

type Picker = fn(&str, &str, &str) -> Option<Side>;
const PICKS: [Picker; 4] = [
    |b, o, t| bump::pick_higher(b, o, t, Scheme::Semver),
    |b, o, t| bump::pick_higher(b, o, t, Scheme::Tag),
    |b, o, t| bump::pick_higher(b, o, t, Scheme::Pep440),
    bump::pick_higher_npm_range,
];

fn resolve<'a>(b: &str, o: &'a str, t: &'a str, pick: Picker) -> Option<&'a str> {
    if o == t || t == b {
        return Some(o);
    }
    if o == b {
        return Some(t);
    }
    pick(b, o, t).map(|side| match side {
        Side::Ours => o,
        Side::Theirs => t,
    })
}
fn effective(b: &str, o: &str, t: &str, alg: DiffAlgorithm) -> Option<String> {
    match merge_with(Format::LineSet(Requirements), b, o, t, alg) {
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

fn pins() -> impl Strategy<Value = [String; 3]> {
    prop::array::uniform3(prop_oneof![
        Just(String::new()),
        (0..3, 0..3).prop_map(|(a, b)| format!("=={a}.{b}"))
    ])
}
fn render(pins: &[String; 3]) -> String {
    ["a", "b", "c"]
        .into_iter()
        .zip(pins)
        .filter(|(_, v)| !v.is_empty())
        .map(|(name, v)| format!("{name}{v}\n"))
        .collect()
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
    fn precedence(
        sem in prop::array::uniform3(version(Scheme::Semver)),
        tag in prop::array::uniform3(version(Scheme::Tag)),
        pep in prop::array::uniform3(version(Scheme::Pep440)),
    ) {
        for (scheme, [b, o, t]) in [
            (Scheme::Semver, sem),
            (Scheme::Tag, tag),
            (Scheme::Pep440, pep),
        ] {
            let expected = winner(&b, &o, &t);
            let same = o.op == t.op;
            prop_assert_eq!(
                bump::pick_higher(&b.text, &o.text, &t.text, scheme),
                expected.filter(|_| same)
            );
            if scheme == Scheme::Semver {
                let bare = |v: &Version| v.text[v.op.len()..].to_owned();
                let (base, ours, theirs) = (bare(&b), bare(&o), bare(&t));
                prop_assert_eq!(bump::pick_higher(&base, &ours, &theirs, scheme), expected);
                // Same operators use the ordinary rule first, even for open ranges.
                let compatible = same || (!matches!(b.op, ">" | ">=") && mixed(o.op, t.op));
                prop_assert_eq!(
                    bump::pick_higher_npm_range(&b.text, &o.text, &t.text),
                    expected.filter(|_| compatible)
                );
                prop_assert_eq!(
                    bump::npm_range_raised(&b.text, &o.text),
                    o.rank > b.rank && (b.op == o.op || mixed(b.op, o.op))
                );
            }
        }
    }

    #[test]
    fn rejects_non_versions(bad in invalid()) {
        for pick in PICKS {
            prop_assert_eq!(pick(&bad, "1.0.0", "2.0.0"), None);
            prop_assert_eq!(pick("0.0.0", &bad, "2.0.0"), None);
            prop_assert_eq!(pick("0.0.0", "1.0.0", &bad), None);
        }
        prop_assert!(!bump::npm_range_raised("0.0.0", &bad));
        prop_assert!(!bump::npm_range_raised(&bad, "2.0.0"));
    }

    #[test]
    fn symmetric(
        b in arbitrary_value(),
        o in arbitrary_value(),
        t in arbitrary_value(),
    ) {
        let _ = bump::npm_range_raised(&b, &o);
        for pick in PICKS {
            for (x, y) in [(&o, &b), (&b, &o), (&o, &o)] {
                prop_assert_eq!(pick(&b, x, y), None);
                prop_assert_eq!(resolve(&b, x, y, pick), Some(o.as_str()));
            }
            let result = resolve(&b, &o, &t, pick);
            prop_assert_eq!(result, resolve(&b, &t, &o, pick));
            prop_assert!(result.is_none_or(|v| v == o || v == t));
            prop_assert_eq!(
                with_bump_policy(BumpPolicy::Conflict, || pick(&b, &o, &t)).0,
                None
            );
        }
    }

    #[test]
    fn requirements(
        base in pins(),
        ours in pins(),
        theirs in pins(),
        i in any::<usize>(),
        cut in any::<bool>(),
    ) {
        let (b, o, t) = (render(&base), render(&ours), render(&theirs));
        let damaged = damage(o.clone(), i, cut);
        for alg in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
            for (x, y) in [(&o, &b), (&b, &o), (&o, &o)] {
                prop_assert_eq!(effective(&b, x, y, alg), Some(o.clone()));
            }
            prop_assert_eq!(
                effective(&b, &damaged, &t, alg).is_some(),
                effective(&b, &t, &damaged, alg).is_some()
            );
            let result = effective(&b, &o, &t, alg);
            prop_assert_eq!(result.is_some(), effective(&b, &t, &o, alg).is_some());
            if let Some(text) = result {
                let mut expected = [String::new(), String::new(), String::new()];
                for j in 0..3 {
                    let v = resolve(&base[j], &ours[j], &theirs[j], PICKS[2]);
                    prop_assert!(v.is_some(), "unexpected clean merge: {:?}", text);
                    expected[j] = v.unwrap().to_owned();
                }
                let mut lines: Vec<_> = text.lines().filter(|l| !l.is_empty()).collect();
                lines.sort();
                let expected = render(&expected);
                prop_assert_eq!(lines, expected.lines().collect::<Vec<_>>());
            }
        }
    }
}
