//! Compare Compose merges with independent three-way decisions per value.
use proptest::{
    prelude::*,
    test_runner::{Config, RngSeed},
};
use yonk_core::{
    line::{merge_lines_with_options, DiffAlgorithm, Labels, MergeOptions},
    structured::{merge_with, Format, Structured},
};

const ALGS: [DiffAlgorithm; 2] = [DiffAlgorithm::Myers, DiffAlgorithm::Histogram];

fn effective(b: &str, o: &str, t: &str, alg: DiffAlgorithm) -> Option<String> {
    match merge_with(Format::YamlConfig, b, o, t, alg) {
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

// The fourth column is the expected merge. Absence participates in equality
// exactly like a version, so delete/change and divergent additions clash.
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

#[derive(Debug, Clone)]
struct Service {
    present: [bool; 3],
    // Image, command, CPU limit, two ports, two environment entries,
    // two lines of a block scalar, volume and network drivers.
    slots: [Versions; 11],
    list: bool,
    folded: bool,
}

fn rows() -> impl Strategy<Value = Vec<Service>> {
    let add = any::<[bool; 2]>().prop_map(|[o, t]| [None, o.then_some(1), t.then_some(2)]);
    let slot = prop_oneof![8 => edits(), 1 => add];
    prop::collection::vec(
        (
            any::<[bool; 3]>(),
            prop::array::uniform11(slot),
            any::<bool>(),
            any::<bool>(),
        ),
        1..4,
    )
    .prop_map(|rows| {
        rows.into_iter()
            .enumerate()
            .map(|(i, (present, slots, list, folded))| Service {
                present: if i == 0 { [true; 3] } else { present },
                slots,
                list,
                folded,
            })
            .collect()
    })
}

#[derive(Default)]
struct File {
    services: Vec<String>,
    volumes: String,
    networks: String,
}

impl File {
    fn render(&self) -> String {
        let mut text = format!("# compose\nservices:\n{}", self.services.concat());
        for (key, body) in [("volumes", &self.volumes), ("networks", &self.networks)] {
            if !body.is_empty() {
                text += &format!("{key}:\n{body}");
            }
        }
        text
    }
}

fn files(rows: &[Service], order: [[bool; 3]; 2]) -> ([String; 4], bool) {
    let mut conflict = false;
    let mut files: [File; 4] = Default::default();
    for (i, row) in rows.iter().enumerate() {
        let present = columns(row.present.map(|p| p.then_some(0)), &mut conflict);
        let mut values = Vec::new();
        for (k, mut slot) in row.slots.into_iter().enumerate() {
            if k < 9 {
                for (v, p) in slot.iter_mut().zip(row.present) {
                    // Keep both scalar lines whenever the service exists.
                    if k >= 7 {
                        v.get_or_insert(0);
                    }
                    if !p {
                        *v = None;
                    }
                }
            }
            // Ports have no key. A shared addition is the same string;
            // independent new ports occupy different slots.
            if matches!(k, 3 | 4) && slot[0].is_none() {
                slot = slot.map(|v| v.map(|_| 0));
            }
            values.push(columns(slot, &mut conflict));
        }
        for (c, file) in files.iter_mut().enumerate() {
            let value = |k: usize| values[k][c];
            if let Some(v) = value(9) {
                file.volumes += &format!("  v{i}:\n    driver: vol-{i}-{v}\n");
            }
            if let Some(v) = value(10) {
                file.networks += &format!("  n{i}:\n    driver: net-{i}-{v}\n");
            }
            if present[c].is_none() {
                // Deleting a service also conflicts with adding a child to it.
                conflict |= (0..9).any(|k| value(k).is_some());
                continue;
            }
            let [services, keys, items] = [[false; 3], order[0], order[1], [false; 3]][c];
            let mut fields = Vec::new();
            if let Some(v) = value(0) {
                fields.push(format!("    image: img-{i}-{v}\n"));
            }
            if let Some(v) = value(1) {
                fields.push(format!("    command: [\"cmd-{i}-{v}\", \"arg-{i}-{v}\"]\n"));
            }
            if let Some(v) = value(2) {
                fields.push(format!("    deploy:\n      resources:\n        limits:\n          cpus: \"cpu-{i}-{v}\"\n"));
            }
            for (key, start) in [("ports", 3), ("environment", 5)] {
                let mut body = String::new();
                for j in if items { [1, 0] } else { [0, 1] } {
                    if let Some(v) = value(start + j) {
                        body += &match (start, row.list) {
                            (3, _) => format!("      - \"p-{i}-{j}-{v}\"\n"),
                            (_, true) => format!("      - E_{j}=env-{i}-{j}-{v}\n"),
                            _ => format!("      E_{j}: env-{i}-{j}-{v}\n"),
                        };
                    }
                }
                if !body.is_empty() {
                    fields.push(format!("    {key}:\n{body}"));
                }
            }
            let style = if row.folded { '>' } else { '|' };
            fields.push(format!(
                "    healthcheck: {style}\n      hc-{i}-0-{}\n      hc-{i}-1-{}\n",
                value(7).unwrap_or_default(),
                value(8).unwrap_or_default()
            ));
            if keys {
                fields.reverse();
            }
            let service = format!("  # note s{i}\n  s{i}:\n{}", fields.concat());
            if services {
                file.services.insert(0, service);
            } else {
                file.services.push(service);
            }
        }
    }
    (files.map(|f| f.render()), conflict)
}

// Independent parser for the generated subset. Retain list multiplicity,
// scalar style and scalar line order, but allow map and list reordering.
fn leaves(text: &str) -> Vec<(String, String)> {
    let mut stack = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let s = line.trim_start();
        if s.starts_with('#') || s.is_empty() {
            continue;
        }
        let indent = line.len() - s.len();
        stack.truncate(indent / 2);
        assert_eq!(stack.len() * 2, indent);
        if let Some(item) = s.strip_prefix("- ") {
            out.push((stack.join("."), item.to_owned()));
            continue;
        }
        let (key, value) = s.split_once(':').unwrap();
        stack.push(key);
        let path = stack.join(".");
        assert!(seen.insert(path.clone()), "duplicate {path}");
        let mut value = value.trim().to_owned();
        if matches!(value.as_str(), "|" | ">") {
            for _ in 0..2 {
                value.push('\n');
                value += lines
                    .next()
                    .unwrap()
                    .strip_prefix(&" ".repeat(indent + 2))
                    .unwrap();
            }
        }
        out.push((path, value));
    }
    out.sort();
    out
}

proptest! {
    #![proptest_config(config())]
    #[test]
    fn never_loses_edits(rows in rows(), order in any::<[[bool; 3]; 2]>()) {
        let ([b, o, t, want], conflict) = files(&rows, order);
        for alg in ALGS {
            for x in [&o, &t] {
                for (l, r) in [(x, &b), (&b, x), (x, x)] {
                    prop_assert_eq!(effective(&b, l, r, alg), Some(x.clone()));
                }
            }
            let forward = effective(&b, &o, &t, alg);
            let reverse = effective(&b, &t, &o, alg);
            prop_assert_eq!(forward.is_some(), reverse.is_some());
            for clean in forward.iter().chain(&reverse) {
                prop_assert!(!conflict, "{b}---\n{o}---\n{t}---\n{clean}");
                prop_assert_eq!(leaves(clean), leaves(&want));
            }
        }
    }

    // Different lines of one list or scalar can merge under YAML's line
    // rule. Here both sides replace exactly the same line.
    #[test]
    fn divergent_changes(list in any::<bool>(), folded in any::<bool>(), v in 0u8..250) {
        for k in 0..=11 {
            let mut row = Service {
                present: [k != 11, true, true],
                slots: [[Some(v); 3]; 11],
                list,
                folded,
            };
            row.slots[k % 11] = [v, v + 1, v + 2].map(Some);
            let ([b, o, t, _], _) = files(&[row], [[false; 3]; 2]);
            for alg in ALGS {
                for (l, r) in [(&o, &t), (&t, &o)] {
                    prop_assert_eq!(effective(&b, l, r, alg), None);
                }
            }
        }
    }

    #[test]
    fn damaged_inputs(
        rows in rows(), n in any::<usize>(),
        junk in prop::sample::select(vec!["\t","&a","*a","|+","\"","? ","<<: ","---","%YAML","é✓","\0"]),
    ) {
        let ([b, o, t, _], _) = files(&rows, [[false; 3]; 2]);
        let cuts: Vec<_> = b.char_indices().map(|(i, _)| i).collect();
        let cut = cuts[n % cuts.len()];
        let mut inserted = b.clone();
        inserted.insert_str(cut, junk);
        let start = b[..cut].rfind('\n').map_or(0, |i| i + 1);
        let end = cut + b[cut..].find('\n').unwrap() + 1;
        let mut duplicate = b.clone();
        duplicate.insert_str(start, &b[start..end]);
        for bad in [&b[..cut], &inserted, &duplicate, b.trim_end()] {
            for alg in ALGS {
                effective(bad, &o, &t, alg);
                effective(&b, bad, &t, alg);
                effective(&b, &o, bad, alg);
            }
        }
    }
}
