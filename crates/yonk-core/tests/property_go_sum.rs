//! Check go.sum merges against independent three-way decisions per entry.
use proptest::{
    prelude::*,
    test_runner::{Config, RngSeed},
};
use yonk_core::structured::{go_sum::merge, Structured};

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
    (0u8..4)
        .prop_flat_map(|base| {
            let side =
                prop_oneof![5 => Just(Some(base)), 1 => Just(None), 2 => (0u8..4).prop_map(Some)];
            (Just(Some(base)), side.clone(), side)
        })
        .prop_map(|(b, o, t)| [b, o, t])
}

// Absence participates in equality just like a hash.
fn columns([b, o, t]: Versions, conflict: &mut bool) -> [Option<u8>; 4] {
    let merged = if o == t || t == b {
        o
    } else if o == b {
        t
    } else {
        *conflict = true;
        None
    };
    [b, o, t, merged]
}

// Already in Go order, including prereleases and numeric minor versions.
const VERSIONS: &[&str] = &[
    "v0.0.0-20200101000000-abcdefabcdef",
    "v0.1.0-alpha",
    "v0.1.0",
    "v1.2.0",
    "v1.10.0",
    "v2.0.0+incompatible",
];

fn add() -> impl Strategy<Value = Versions> {
    let side = prop::option::of(0u8..4);
    (side.clone(), side).prop_map(|(o, t)| [None, o, t])
}

fn rows() -> impl Strategy<Value = ([String; 4], bool)> {
    let key = (0u8..30, 0..VERSIONS.len(), any::<bool>());
    prop::collection::btree_map(key, prop_oneof![edits(), add()], 0..=30).prop_map(|rows| {
        let mut files = [const { String::new() }; 4];
        let mut conflict = false;
        for (row, ((id, version, module), values)) in rows.into_iter().enumerate() {
            let suffix = if module { "/go.mod" } else { "" };
            let ver = VERSIONS[version];
            for (file, value) in files.iter_mut().zip(columns(values, &mut conflict)) {
                if let Some(val) = value {
                    file.push_str(&format!(
                        "example.com/m{id:02} {ver}{suffix} h1:e{row}v{val}=\n"
                    ));
                }
            }
        }
        (files, conflict)
    })
}

const ALIASES: &[(&str, &str)] = &[
    ("v1.0.0", "v1"),
    ("v1.2.0", "v1.2"),
    ("v2.0.0+incompatible", "v2.0.0+meta"),
];

proptest! {
    #![proptest_config(config())]

    #[test]
    fn equivalent_versions(pair in prop::sample::select(ALIASES), module in any::<bool>(), hash in 0u8..4) {
        let suffix = if module { "/go.mod" } else { "" };
        let ours = format!("m {}{suffix} h1:{hash}=\n", pair.0);
        let theirs = format!("m {}{suffix} h1:{}=\n", pair.1, hash + 1);
        for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
            prop_assert!(!matches!(merge("", o, t), Structured::Clean(_)), "base empty, ours {:?}, theirs {:?}", o, t);
        }
    }

    #[test]
    fn never_loses_edits(([b, o, t, expected], conflict) in rows()) {
        let context = format!("base {b:?}, ours {o:?}, theirs {t:?}");
        for x in [&o, &t] {
            for result in [merge(&b, x, &b), merge(&b, &b, x), merge(&b, x, x)] {
                prop_assert_eq!(result, Structured::Clean(x.clone()), "{}", context);
            }
        }
        // Both orders must agree with the same independent decision.
        for result in [merge(&b, &o, &t), merge(&b, &t, &o)] {
            prop_assert_ne!(&result, &Structured::Unsupported, "{}", context);
            prop_assert_eq!(result.is_conflict(), conflict, "{}", context);
            if let Structured::Clean(text) = result {
                prop_assert_eq!(&text, &expected, "{}", context);
                prop_assert_eq!(merge(&text, &text, &text), Structured::Clean(text), "{}", context);
            }
        }
    }

    #[test]
    fn divergent_changes(base in 0u8..4, d in 1u8..4, module in any::<bool>()) {
        let suffix = if module { "/go.mod" } else { "" };
        let line = |v| format!("example.com/m00 v1.2.0{suffix} h1:{v}=\n");
        let b = line(base);
        let o = line((base + d) % 4);
        let t = line((base + d % 3 + 1) % 4);
        for (base, other) in [(b.as_str(), t.as_str()), ("", &t), (&b, "")] {
            for (ours, theirs) in [(o.as_str(), other), (other, o.as_str())] {
                let result = merge(base, ours, theirs);
                let context = format!("base {base:?}, ours {ours:?}, theirs {theirs:?}");
                prop_assert!(result.is_conflict(), "{}", context);
                prop_assert_eq!(result.clash_key(), Some("example.com/m00@v1.2.0"), "{}", context);
            }
        }
    }

    #[test]
    fn damaged_inputs(index in any::<usize>(), cut in any::<usize>(), garbage in "[ \t\r\n/=+.\\-vé✓]{1,40}") {
        let b = "m v1.0.0 h1:A=\nm v1.0.0/go.mod h1:B=\nn v2.0.0 h1:C=\n";
        let x = b.replace("A=", "D=");
        let boundary = |s: &str, i: usize| s.char_indices().nth(i % s.chars().count()).unwrap().0;
        let mut noisy = b.to_owned();
        noisy.insert_str(boundary(b, index), &format!("\n{garbage}\n"));
        let lines: Vec<_> = b.split_inclusive('\n').collect();
        for bad in [
            b[..boundary(b, index)].to_owned(),
            noisy[..boundary(&noisy, cut)].to_owned(),
            noisy,
            format!("{}{b}", lines[0]),
            b.trim_end().to_owned(),
            b.replace('\n', "\r\n"),
            b.replacen(' ', "\t", 1),
            [lines[1], lines[0], lines[2]].concat(),
        ] {
            let unsupported = merge(&bad, &bad, &bad) == Structured::Unsupported;
            for (base, ours, theirs) in [(bad.as_str(), b, x.as_str()), (b, &bad, &x), (b, &x, &bad)] {
                let result = merge(base, ours, theirs);
                if unsupported {
                    prop_assert_eq!(result, Structured::Unsupported, "base {:?}, ours {:?}, theirs {:?}", base, ours, theirs);
                }
            }
        }
    }
}
