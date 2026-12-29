use proptest::{
    prelude::*,
    sample::Index,
    test_runner::{Config, RngSeed},
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;
use yonk_core::structured::{self, Format, Structured};

fn choose<T: Eq>(b: T, o: T, t: T) -> Option<T> {
    if o == b {
        Some(t)
    } else if t == b || o == t {
        Some(o)
    } else {
        None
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

const MANIFEST: &str = "package.json";
const LOCK: &str = "package-lock.json";
const SECTIONS: [&str; 4] = ["dependencies", "devDependencies", "scripts", "packages"];
const NAMES: [&str; 4] = ["a", "b", "@s/c", "@s/d"];
type Version = (u8, u8, u8);
type Key = (&'static str, &'static str);

#[derive(Clone, Debug, Default)]
struct Model {
    version: Version,
    entries: BTreeMap<Key, String>,
}

fn semver((a, b, c): Version) -> String {
    format!("{a}.{b}.{c}")
}

impl Model {
    fn render(&self, file: &str) -> String {
        let v = semver(self.version);
        let mut doc = json!({"name":"project","version":v});
        for section in SECTIONS {
            if (section == "packages") != (file == LOCK) {
                continue;
            }
            let mut map = BTreeMap::new();
            if file == LOCK {
                map.insert(String::new(), json!({"version":v}));
            }
            for (&(s, name), token) in &self.entries {
                if s != section {
                    continue;
                }
                if file == LOCK {
                    map.insert(
                        format!("node_modules/{name}"),
                        json!({
                        "version":format!("1.0.0-{token}"),
                        "resolved":format!("https://r/{name}.tgz#{token}"),
                        "integrity":format!("sha512-{token}")
                        }),
                    );
                } else {
                    // Local paths exclude both semver bump and removal-wins resolutions.
                    let value = if s == "scripts" {
                        format!("run {token}")
                    } else {
                        format!("file:./{token}")
                    };
                    map.insert(name.to_string(), Value::String(value));
                }
            }
            doc[section] = json!(map);
        }
        serde_json::to_string_pretty(&doc).unwrap() + "\n"
    }
}

fn version() -> impl Strategy<Value = Version> {
    (0u8..4, 0u8..4, 0u8..12)
}

// A write adds or replaces a key. Side and position distinguish every write.
type Edits = (Option<Version>, Vec<(usize, usize, Option<u8>)>);
fn edits() -> impl Strategy<Value = Edits> {
    (
        prop::option::of(version()),
        prop::collection::vec((0..4usize, 0..4usize, prop::option::of(any::<u8>())), 0..14),
    )
}

fn edited(base: &Model, (v, ops): Edits, side: char) -> Model {
    let mut x = base.clone();
    x.version = v.unwrap_or(base.version);
    for (i, (s, n, value)) in ops.into_iter().enumerate() {
        let key = (SECTIONS[s], NAMES[n]);
        if let Some(m) = value {
            x.entries.insert(key, format!("{side}{i}-{m}"));
        } else {
            x.entries.remove(&key);
        }
    }
    x
}

fn model() -> impl Strategy<Value = Model> {
    (version(), edits()).prop_map(|(version, ops)| {
        let mut b = edited(&Model::default(), ops, 'b');
        b.version = version;
        for s in SECTIONS {
            b.entries.insert((s, "z"), format!("pin-{s}"));
        }
        b
    })
}

fn expected(file: &str, b: &Model, o: &Model, t: &Model) -> Option<String> {
    let version = choose(b.version, o.version, t.version).or_else(|| {
        (file == LOCK || (o.version > b.version && t.version > b.version))
            .then_some(o.version.max(t.version))
    })?;
    let mut out = Model {
        version,
        entries: BTreeMap::new(),
    };
    for s in SECTIONS {
        if (s == "packages") != (file == LOCK) {
            continue;
        }
        for n in NAMES.into_iter().chain(["z"]) {
            let k = (s, n);
            if let Some(token) = choose(b.entries.get(&k), o.entries.get(&k), t.entries.get(&k))? {
                out.entries.insert(k, token.clone());
            }
        }
    }
    Some(out.render(file))
}

fn merge(file: &str, b: &str, o: &str, t: &str) -> Structured {
    structured::merge(structured::format_for(Path::new(file)).unwrap(), b, o, t)
}

#[test]
fn formats() {
    for (file, fmt) in [
        (MANIFEST, Format::Json),
        (LOCK, Format::NpmLock),
        ("npm-shrinkwrap.json", Format::NpmLock),
    ] {
        assert_eq!(structured::format_for(Path::new(file)), Some(fmt));
    }
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn trivial_merges(b in model(), ops in edits()) {
        let x = edited(&b, ops, 'o');
        for file in [MANIFEST, LOCK] {
            let (b, x) = (b.render(file), x.render(file));
            for (o, t) in [(&x, &b), (&b, &x), (&x, &x)] {
                prop_assert_eq!(merge(file, &b, o, t), Structured::Clean(x.clone()));
            }
        }
    }

    #[test]
    fn preserves_entries(b in model(), left in edits(), right in edits()) {
        let o = edited(&b, left, 'o');
        let t = edited(&b, right, 't');
        for file in [MANIFEST, LOCK] {
            let want = expected(file, &b, &o, &t);
            let (b, o, t) = (b.render(file), o.render(file), t.render(file));
            for (l, r) in [(&o, &t), (&t, &o)] {
                let result = merge(file, &b, l, r);
                match &want {
                    Some(s) => prop_assert_eq!(result, Structured::Clean(s.clone())),
                    None => prop_assert!(result.is_conflict(), "{}: {:?}", file, result),
                }
            }
        }
    }

    #[test]
    fn divergent_entry(mut b in model(), n in 0..NAMES.len()) {
        for s in SECTIONS {
            let file = if s == "packages" { LOCK } else { MANIFEST };
            let key = (s, NAMES[n]);
            b.entries.remove(&key);
            let absent = b.render(file);
            let [base, o, t] = ["base", "ours", "theirs"].map(|token| {
                b.entries.insert(key, format!("{token}-{s}"));
                b.render(file)
            });
            for (b, o, t) in [(&absent, &o, &t), (&base, &o, &t), (&base, &absent, &t)] {
                prop_assert!(merge(file, b, o, t).is_conflict());
                prop_assert!(merge(file, b, t, o).is_conflict());
            }
        }
    }

    #[test]
    fn documented_version_rules(mut b in model(), m in 1u8..100) {
        // json::merge requires two raises. merge_lock compares the two project
        // versions even below base, at both the root and packages[""].
        for file in [MANIFEST, LOCK] {
            let [low, mid, high] = [m - 1, m, m + 1].map(|major| {
                b.version = (major, 0, 0);
                b.render(file)
            });
            prop_assert_eq!(
                merge(file, &low, &mid, &high),
                Structured::Clean(high.clone())
            );
            if file == MANIFEST {
                prop_assert!(merge(file, &mid, &low, &high).is_conflict());
            } else {
                prop_assert_eq!(merge(file, &high, &low, &mid), Structured::Clean(mid));
                let mut doc: Value = serde_json::from_str(&high).unwrap();
                let [a, b, c] = [m - 1, m, m + 1].map(|major| {
                    doc["packages"]["node_modules/z"]["version"] = json!(semver((major, 0, 0)));
                    serde_json::to_string_pretty(&doc).unwrap() + "\n"
                });
                prop_assert!(merge(file, &a, &b, &c).is_conflict());
            }
        }
    }

    #[test]
    fn malformed(
        b in model(), x in model(), i in any::<Index>(),
        j in any::<Index>(),
        ch in prop::sample::select(" :\",{}[]\n\t\\é".chars().collect::<Vec<_>>()),
    ) {
        for file in [MANIFEST, LOCK] {
            let (b, x) = (b.render(file), x.render(file));
            let cut = i.index(x.len()); // The renderer's alphabet is ASCII.
            let mut inserted = x.clone();
            inserted.insert(cut, ch);
            let mut lines: Vec<_> = x.split_inclusive('\n').collect();
            let p = i.index(lines.len());
            let q = j.index(lines.len());
            lines.swap(p, q);
            let swapped = lines.concat();
            lines.swap(p, q);
            lines.insert(p, lines[p]);
            for v in [
                x[..cut].to_string(),
                inserted,
                swapped,
                lines.concat(),
                format!("{x}\n\n"),
                format!("\u{feff}{x}"),
            ] {
                merge(file, &v, &b, &x);
                merge(file, &b, &v, &x);
                merge(file, &b, &x, &v);
                if let Structured::Clean(s) = merge(file, &b, &v, &b) {
                    prop_assert_eq!(s, v);
                }
            }
        }
    }
}
