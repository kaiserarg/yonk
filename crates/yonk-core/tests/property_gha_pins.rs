//! Check workflow merges against independent decisions per YAML path.
use proptest::{
    prelude::*,
    test_runner::{Config, RngSeed},
};
use std::{collections::BTreeMap, path::Path};
use yonk_core::{
    merge::merge_files_report,
    structured::{self, Format},
    MergeOptions, MergeOutcome,
};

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

fn run(b: &str, o: &str, t: &str) -> MergeOutcome {
    merge_files_report(
        Path::new(".github/workflows/ci.yml"),
        b,
        o,
        t,
        &MergeOptions::default(),
    )
    .expect("workflow merge")
    .outcome
}

fn pin(id: usize, n: u8) -> String {
    let v = n % 10 + 1;
    let sha = format!("{:040x}", id * 256 + usize::from(v));
    match n / 10 {
        0 => format!("v{v}"),
        1 => format!("{sha} # v{v}.0.0"),
        _ => sha,
    }
}

type Row = [u8; 3];
fn edits(limit: u8) -> impl Strategy<Value = Row> {
    (0..limit).prop_flat_map(move |b| {
        let side = prop_oneof![4=>Just(b), 2=>0..limit];
        (Just(b), side.clone(), side).prop_map(|(b, o, t)| [b, o, t])
    })
}

// The first job and step are permanent. Other presence rows allow
// independent insertions, deletions and delete/edit conflicts.
fn workflows() -> impl Strategy<Value = [String; 3]> {
    let step = (edits(2), edits(30), edits(5), edits(5));
    let job = (
        edits(2),
        edits(4),
        edits(5),
        prop::collection::vec(step, 1..4),
    );
    (any::<bool>(), edits(4), prop::collection::vec(job, 1..4)).prop_map(|(shared, name, jobs)| {
        std::array::from_fn(|i| {
            let mut s = format!("name: w{}\non: push\njobs:\n", name[i]);
            for (j, (present, runner, env, steps)) in jobs.iter().enumerate() {
                if j > 0 && present[i] == 0 {
                    continue;
                }
                s += &format!("  j{j}:\n    runs-on: runner{}\n", runner[i]);
                if env[i] > 0 {
                    s += &format!("    env:\n      e{j}: v{}\n", env[i]);
                }
                s += "    steps:\n";
                for (k, (exists, p, a, b)) in steps.iter().enumerate() {
                    if k > 0 && exists[i] == 0 {
                        continue;
                    }
                    let id = j * 10 + k;
                    let action = if shared {
                        "actions/checkout".to_owned()
                    } else {
                        format!("o{id}/a{id}")
                    };
                    s += &format!(
                        "      - name: s{id}\n        uses: {action}@{}\n",
                        pin(id, p[i])
                    );
                    if a[i] + b[i] > 0 {
                        s += "        with:\n";
                        for (key, v) in [a[i], b[i]].into_iter().enumerate() {
                            if v > 0 {
                                s += &format!("          k{id}_{key}: 'v{v}'\n");
                            }
                        }
                    }
                }
            }
            s
        })
    })
}

type Leaves = BTreeMap<String, String>;
// Parse only our generated subset. Keep job and step presence as leaves,
// but optional map headers disappear with their last child.
fn leaves(s: &str) -> Leaves {
    let mut out = Leaves::new();
    let mut path = Vec::new();
    for line in s.lines() {
        let body = line.trim_start();
        let indent = line.len() - body.len();
        assert_eq!(indent % 2, 0);
        let depth = indent / 2;
        assert!(depth <= path.len(), "{s}");
        path.truncate(depth);
        let (key, value) = if let Some(id) = body.strip_prefix("- name: ") {
            (id, "")
        } else {
            body.split_once(':').expect("mapping entry")
        };
        path.push(key);
        let full = path.join(".");
        assert!(
            out.insert(full, value.trim().to_owned()).is_none(),
            "duplicate in {s}"
        );
    }
    out.retain(|key, _| !key.ends_with(".with") && !key.ends_with(".env"));
    out
}

fn version(line: &str) -> Option<(bool, u8)> {
    let r = line.rsplit('@').next()?;
    if let Some(v) = r.strip_prefix('v') {
        return Some((false, v.parse().ok()?));
    }
    let (_, v) = r.split_once(" # v")?;
    Some((true, v.strip_suffix(".0.0")?.parse().ok()?))
}

fn higher<'a>(b: &str, o: &'a str, t: &'a str) -> Option<&'a str> {
    let (kind, bv) = version(b)?;
    let (ok, ov) = version(o)?;
    let (tk, tv) = version(t)?;
    (kind == ok && kind == tk && ov > bv && tv > bv && ov != tv).then_some(if ov > tv {
        o
    } else {
        t
    })
}

fn expected(b: &Leaves, o: &Leaves, t: &Leaves) -> Option<Leaves> {
    let mut out = Leaves::new();
    for key in b.keys().chain(o.keys()).chain(t.keys()) {
        let (b, o, t) = (b.get(key), o.get(key), t.get(key));
        let value = if o == t || t == b {
            o
        } else if o == b {
            t
        } else if key.ends_with(".uses") {
            let winner = higher(b?, o?, t?)?;
            out.insert(key.clone(), winner.to_owned());
            continue;
        } else {
            return None;
        };
        if let Some(v) = value {
            out.insert(key.clone(), v.clone());
        }
    }
    Some(out)
}

fn check(b: &str, o: &str, t: &str, want: Option<&str>) {
    for (x, y) in [(o, t), (t, o)] {
        match run(b, x, y) {
            MergeOutcome::Clean(s) => assert_eq!(Some(s.as_str()), want, "{b}{x}{y}"),
            MergeOutcome::Conflict { .. } => assert!(want.is_none(), "{b}{x}{y}"),
        }
    }
}

fn single(r: &str) -> String {
    format!("on: push\njobs:\n  j0:\n    runs-on: linux\n    env:\n      mode: test\n    steps:\n      - name: s0\n        uses: o/a@{r}\n        with:\n          input: value\n")
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn one_side_or_both_same([b, o, t] in workflows()) {
        for x in [&o, &t] {
            check(&b, x, &b, Some(x));
            prop_assert!(
                matches!(run(&b, x, x), MergeOutcome::Clean(s) if s == *x),
                "identical sides"
            );
        }
    }

    #[test]
    fn never_loses_edits([b, o, t] in workflows()) {
        let want = expected(&leaves(&b), &leaves(&o), &leaves(&t));
        let mut clean = 0;
        for (x, y) in [(&o, &t), (&t, &o)] {
            if let MergeOutcome::Clean(s) = run(&b, x, y) {
                clean += 1;
                prop_assert_eq!(&Some(leaves(&s)), &want, "merged workflow {}", s);
            }
        }
        prop_assert_ne!(clean, 1, "asymmetric conflict");
    }

    #[test]
    fn pin_rule(ns in prop::array::uniform3(0u8..30), kind in 0u8..2, v in 0u8..8) {
        for row in [ns, [kind * 10 + v, kind * 10 + v + 1, kind * 10 + v + 2]] {
            let [b, o, t] = row.map(|n| pin(0, n));
            if b == o || b == t || o == t {
                continue;
            }

            let want = higher(&b, &o, &t).map(single);
            check(&single(&b), &single(&o), &single(&t), want.as_deref());
        }
    }

    #[test]
    fn divergent_changes(n in 0u8..250) {
        let b = single("v1");
        for value in ["linux", "test", "value"] {
            check(
                &b,
                &b.replace(value, &format!("v{n}")),
                &b.replace(value, &format!("v{}", n + 1)),
                None,
            );
        }
    }

    #[test]
    fn damaged_inputs([b, x, _] in workflows(), offset in any::<usize>(), garbage in "[a-zA-Z0-9 ]{0,24}") {
        let cut = offset % x.len();
        let start = x[..cut].rfind('\n').map_or(0, |i| i + 1);
        let insert = |line: &str| format!("{}{line}\n{}", &x[..start], &x[start..]);
        for bad in [
            x[..cut].to_owned(),
            insert(&format!("\t? &a <<: \"# {garbage}")),
            insert(x[start..].lines().next().unwrap()),
            x.trim_end().to_owned(),
            x.replace('\n', "\r\n"),
            insert("<<<<<<<"),
            insert(&"<".repeat(43)),
        ] {
            for (base, ours, theirs) in [(&bad, &b, &x), (&b, &bad, &x), (&b, &x, &bad)] {
                run(base, ours, theirs);
                structured::merge(Format::GhaPins, base, ours, theirs);
            }
        }
    }
}

#[test]
fn unordered_pins_conflict() {
    for [b, o, t] in [[2, 1, 3], [0, 11, 2], [20, 21, 22]] {
        let [b, o, t] = [b, o, t].map(|n| single(&pin(0, n)));
        check(&b, &o, &t, None);
    }
    let o = single(&pin(0, 11));
    check(&single(&pin(0, 10)), &o, &o.replace("v2.", "v3."), None);
}
