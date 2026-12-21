//! Check line-set merges against a per-entry three-way oracle.
use proptest::{
    prelude::*,
    test_runner::{Config, RngSeed},
};
use std::collections::BTreeMap;
use yonk_core::{
    line,
    structured::{
        self,
        bump::BumpPolicy,
        line_set::Flavor::{self, *},
        Format,
        Structured::{self, *},
    },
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

fn merge(f: Flavor, b: &str, o: &str, t: &str) -> Structured {
    structured::merge(Format::LineSet(f), b, o, t)
}

fn strict(f: Flavor, b: &str, o: &str, t: &str) -> Structured {
    structured::merge_with_policy(
        Format::LineSet(f),
        b,
        o,
        t,
        line::DiffAlgorithm::default(),
        BumpPolicy::Conflict,
    )
    .0
}

fn entry(f: Flavor, id: &str, kind: u8, v: u8) -> String {
    match (f, kind) {
        (_, 0) => format!("# c{id}\n"),
        (Ignore, 1) => "\n".into(),
        (Ignore, 2) => format!("!keep{id}\n"),
        (Ignore, 3) => format!("*.e{id}\n"),
        (Ignore, _) => format!("p{id}/\n"),
        (Requirements, 1) => format!("Pkg_{id}>=1.{v}\n"),
        (Requirements, 2) => format!("pkg.{id}==1.{v} ; python_version<\"3.12\"\n"),
        (Requirements, _) => format!("pkg-{id}==1.{v}\n"),
    }
}

// Each row holds a base entry and two independent edit choices.
// New IDs have separate namespaces, except for a shared insertion.
fn files() -> impl Strategy<Value = (Flavor, [String; 3])> {
    let add = (0u8..6, 0u8..8, 0usize..12, 0u8..4);
    (
        prop_oneof![Just(Ignore), Just(Requirements)],
        prop::collection::vec((0u8..6, 0u8..8, 0u8..8, 0u8..8), 0..10),
        [add.clone(), add],
    )
        .prop_map(|(f, rows, adds)| {
            let mut versions = [vec![], vec![], vec![]];
            for (i, (kind, v, o, t)) in rows.into_iter().enumerate() {
                for (lines, edit) in versions.iter_mut().zip([7, o, t]) {
                    if edit == 0 {
                        continue;
                    }
                    let value = if edit <= 2 { v + edit } else { v };
                    lines.push(entry(f, &i.to_string(), kind, value));
                }
            }
            for ((lines, (kind, v, pos, pool)), side) in
                versions[1..].iter_mut().zip(adds).zip(["o", "t"])
            {
                let id = if pool == 0 { "shared" } else { side };
                lines.insert(pos % (lines.len() + 1), entry(f, id, kind, v));
            }
            (f, versions.map(|lines| lines.concat()))
        })
}

type Entries = BTreeMap<String, String>;
fn entries(f: Flavor, s: &str) -> Entries {
    let mut map = Entries::new();
    for l in s.lines().filter(|l| !l.is_empty()) {
        if f == Requirements && !l.starts_with('#') {
            let split = l.find(['=', '>']).unwrap();
            let name = l[..split].to_ascii_lowercase().replace(['.', '_'], "-");
            assert!(map
                .insert(name, l[split..].split_whitespace().collect())
                .is_none());
        } else {
            map.insert(l.to_owned(), String::new());
        }
    }
    map
}

fn check_clean(f: Flavor, files: &[String; 3], result: &str) {
    let [b, o, t] = files.each_ref().map(|s| entries(f, s));
    let got = entries(f, result);
    for k in b.keys().chain(o.keys()).chain(t.keys()).chain(got.keys()) {
        let (base, ours, theirs) = (b.get(k), o.get(k), t.get(k));
        let expected = if ours == base {
            theirs
        } else {
            assert!(
                theirs == base || ours == theirs,
                "conflicting {k} in {result:?}"
            );
            ours
        };
        assert_eq!(got.get(k), expected, "{k} in {result:?}");
    }
    if f == Ignore {
        for side in &files[1..] {
            let mut lines = result.lines();
            for l in side.lines().filter(|l| !l.is_empty()) {
                assert!(lines.any(|x| x == l), "lost or reordered {l} in {result:?}");
            }
        }
    }
}

fn trivial(f: Flavor, b: &str, o: &str, t: &str, x: &str) {
    match merge(f, b, o, t) {
        // The union drops a gap containing only blank lines from theirs.
        Clean(s) if o == b && x.len() == b.len() + 1 && f == Ignore => {
            assert!(s == x || s == b);
        }
        Clean(s) => assert_eq!(s, x),
        Unsupported => {
            let r = line::merge_lines(b, o, t, &line::Labels::default());
            assert!(r.is_clean());
            assert_eq!(r.text, x);
        }
        Conflict(k) => panic!("trivial conflict {k:?}"),
    }
}

fn damage(s: &mut String, n: usize) {
    match n % 4 {
        0 => {
            s.push('é');
            s.truncate(s.char_indices().nth(n / 4 % s.chars().count()).unwrap().0);
        }
        1 => {
            s.pop();
        }
        2 => *s = s.replacen('\n', "\r\n", 1),
        _ => s.push_str(
            [
                "x \\\n",
                "\0\n",
                "\x01\n",
                "x===\n",
                "x==\n",
                "x[\n",
                "é==1\n",
                "    # via a\n",
            ][n / 4 % 8],
        ),
    }
}

proptest! {
    #![proptest_config(config())]
    #[test]
    fn malformed((f, mut texts) in files(), noise in any::<[usize; 3]>()) {
        for (s, n) in texts.iter_mut().zip(noise) {
            damage(s, n);
        }
        let [b, o, t] = &texts;
        merge(f, b, o, t);
        strict(f, b, o, t);
    }

    #[test]
    fn unchanged((f, [b, x, _]) in files()) {
        trivial(f, &b, &x, &b, &x);
        trivial(f, &b, &b, &x, &x);
    }

    #[test]
    fn single_insertion((f, [b, _, _]) in files(), v in 0u8..100) {
        let x = format!("{b}{}", entry(f, "fresh", 4, v));
        for (o, t) in [(&x, &b), (&b, &x), (&x, &x)] {
            prop_assert!(matches!(merge(f, &b, o, t), Clean(s) if s == x));
        }
    }

    #[test]
    fn identical((f, [b, x, _]) in files()) {
        trivial(f, &b, &x, &x, &x);
    }

    #[test]
    fn preserves_entries((f, texts) in files()) {
        let [b, o, t] = &texts;
        if let Clean(s) = strict(f, b, o, t) {
            check_clean(f, &texts, &s);
        }
    }

    #[test]
    fn swap((f, [b, o, t]) in files()) {
        match (strict(f, &b, &o, &t), strict(f, &b, &t, &o)) {
            (Clean(a), Clean(z)) => prop_assert_eq!(entries(f, &a), entries(f, &z)),
            (Conflict(_), Clean(_)) | (Clean(_), Conflict(_)) => prop_assert!(false, "asymmetric conflict"),
            _ => ()
        }
    }

    #[test]
    fn competing_edits(v in 1u8..100, kind in 1u8..6) {
        let o = entry(Requirements, "x", kind, v);
        let t = entry(Requirements, "x", kind, v + 1);
        for b in [String::new(), entry(Requirements, "x", kind, 0)] {
            prop_assert!(!matches!(strict(Requirements, &b, &o, &t), Clean(_)));
        }
        assert!(!matches!(strict(Ignore, "p/\n", &format!("p{v}/\n"), "!p/\n"), Clean(_)));
    }

    #[test]
    fn concurrent_constraints_with_pin_bump(v in 1u8..100) {
        // The bump sends this through the pin merger, where the two
        // constraints look like independent insertions to a line diff.
        let o = format!("x>={v}\na==2\n");
        let t = format!("a==1\nx>={}\n", v + 1);
        prop_assert!(!matches!(strict(Requirements, "a==1\n", &o, &t), Clean(_)));
    }

    #[test]
    fn duplicate_specs(v in 1u8..100) {
        let t = format!("x>={v}\n");
        let o = format!("{t}x>={}\n", v + 1);
        for (a, z) in [(&o, &t), (&t, &o)] {
            prop_assert!(!matches!(strict(Requirements, "", a, z), Clean(_)));
        }
    }
}
